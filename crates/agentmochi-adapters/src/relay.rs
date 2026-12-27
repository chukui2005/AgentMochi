//! Separate, user-confirmed HTTPS GET implementation. No built-in credential
//! can enter this path. All automatic probes remain at the confirmed origin.
use crate::transport::{MAX_BODY_BYTES, read_limited};
use agentmochi_core::{
    accounts::validate_alias,
    relay::{Kind, Problem, Reading, Site},
    usage::{Count, SiteUsage},
};
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderName, HeaderValue},
};
use rust_decimal::Decimal;
use serde_json::Value;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, Problem>;

const NEW: &str = "/api/usage/token/";
const SUB: &str = "/v1/usage";
const ONE: &str = "/dashboard/billing/subscription";
const USED: &str = "/dashboard/billing/usage";

fn selector(path: &str) -> Result<Vec<&str>> {
    let path = path.strip_prefix("$.").unwrap_or(path);
    let keys: Vec<_> = path.split('.').collect();
    if path.len() > 256
        || keys.len() > 12
        || keys.iter().any(|k| {
            k.is_empty()
                || !k
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
    {
        return Err(Problem::Path);
    }
    Ok(keys)
}
fn header(site: &Site) -> Result<HeaderName> {
    if site.kind != Kind::Custom
        || site.header.eq_ignore_ascii_case("Bearer")
        || site.header.eq_ignore_ascii_case("Authorization")
    {
        return Ok(AUTHORIZATION);
    }
    let name = site.header.to_ascii_lowercase();
    if !(3..=48).contains(&name.len())
        || !name.starts_with("x-")
        || name.starts_with("x-forwarded")
        || matches!(
            name.as_str(),
            "x-http-method-override"
                | "x-method-override"
                | "x-original-url"
                | "x-rewrite-url"
                | "x-real-ip"
        )
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Problem::Header);
    }
    HeaderName::from_bytes(name.as_bytes()).map_err(|_| Problem::Header)
}
/// Validate before any credential use or HTTP access. Restrict the address
/// to a visible ASCII host and a plain path. No parameters or embedded auth.
pub fn validate(site: &Site) -> Result<Url> {
    if !validate_alias(&site.alias) {
        return Err(Problem::Name);
    }
    let raw = site.endpoint.as_str();
    if !raw.starts_with("https://")
        || raw.len() > 512
        || raw
            .bytes()
            .any(|b| !b.is_ascii_graphic() || b"\\@?#%".contains(&b))
        || raw[8..].starts_with('/')
        || raw.split('/').any(|p| p == ".." || p == ".")
    {
        return Err(Problem::Address);
    }
    let url = Url::parse(raw).map_err(|_| Problem::Address)?;
    let domain = url.domain().ok_or(Problem::Address)?;
    if !domain.contains('.')
        || domain.ends_with('.')
        || domain.ends_with(".localhost")
        || domain.ends_with(".local")
        || domain.split('.').any(|l| {
            l.is_empty()
                || l.starts_with('-')
                || l.ends_with('-')
                || !l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port() == Some(0)
        || (site.kind != Kind::Custom && url.path() != "/")
    {
        return Err(Problem::Address);
    }
    if site.kind == Kind::Custom {
        header(site)?;
        selector(&site.selector)?;
        if !valid_unit(&site.unit) {
            return Err(Problem::Unit);
        }
    }
    Ok(url)
}

fn valid_unit(unit: &str) -> bool {
    (1..=12).contains(&unit.len()) && unit.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'%')
}
pub fn valid_reading(site: &Site, r: &Reading) -> bool {
    site.kind == r.kind
        && r.kind != Kind::Auto
        && r.unlimited == r.value.is_none()
        && (r.kind == Kind::NewApi || !r.unlimited)
        && match r.kind {
            Kind::Custom => r.unit == site.unit && valid_unit(&r.unit),
            Kind::Sub2Api => r.unit == "USD",
            Kind::NewApi => r.unit == "quota",
            Kind::OneApi => r.unit == "units",
            Kind::Auto => false,
        }
}
fn number(v: &Value) -> Result<Decimal> {
    let raw = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_owned(),
        _ => return Err(Problem::Type),
    };
    if raw.len() > 40
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || b".-".contains(&b))
    {
        return Err(Problem::Type);
    }
    Decimal::from_str_exact(&raw).map_err(|_| Problem::Type)
}
fn custom(site: &Site, value: &Value) -> Result<Reading> {
    let mut selected = value;
    for key in selector(&site.selector)? {
        selected = match selected {
            Value::Object(map) => map.get(key),
            Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
            _ => return Err(Problem::Type),
        }
        .ok_or(Problem::Path)?;
    }
    let value = number(selected)?;
    if site.unit == "%" && !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&value) {
        return Err(Problem::Type);
    }
    Ok(Reading {
        kind: Kind::Custom,
        value: Some(value),
        unit: site.unit.clone(),
        unlimited: false,
    })
}

trait Get {
    fn get(&self, url: Url, key: &[u8], site: &Site) -> Result<(u16, String)>;
}
struct Web {
    client: reqwest::blocking::Client,
    deadline: Instant,
}
impl Get for Web {
    fn get(&self, url: Url, key: &[u8], site: &Site) -> Result<(u16, String)> {
        let mut bytes = Zeroizing::new(Vec::new());
        if site.kind != Kind::Custom || site.header.eq_ignore_ascii_case("Bearer") {
            bytes.extend_from_slice(b"Bearer ")
        }
        bytes.extend_from_slice(key);
        let mut value = HeaderValue::from_bytes(&bytes).map_err(|_| Problem::Key)?;
        value.set_sensitive(true);
        let budget = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or(Problem::Network)?;
        let reply = self
            .client
            .get(url)
            .header(header(site)?, value)
            .header("Accept", "application/json")
            .timeout(budget)
            .send()
            .map_err(|_| Problem::Network)?;
        let status = reply.status().as_u16();
        if status != 200 {
            return Ok((status, String::new()));
        }
        Ok((
            status,
            read_limited(reply, MAX_BODY_BYTES).map_err(|_| Problem::BadResponse)?,
        ))
    }
}

fn getter<'a>(
    site: &'a Site,
    key: &'a [u8],
    client: &'a impl Get,
) -> Result<impl Fn(&str) -> Result<Value> + 'a> {
    let origin = validate(site)?;
    if key.is_empty() || key.len() > 2048 || !key.iter().all(u8::is_ascii_graphic) {
        return Err(Problem::Key);
    }
    let get = move |path: &str| -> Result<Value> {
        let mut target = origin.clone();
        if !path.is_empty() {
            target.set_path(path)
        }
        if target.origin() != origin.origin() {
            return Err(Problem::Address);
        }
        let (status, body) = client.get(target, key, site)?;
        match status {
            200 => {}
            300..=399 => return Err(Problem::Redirect),
            401 | 403 => return Err(Problem::Auth),
            404 | 405 => return Err(Problem::Unsupported),
            429 => return Err(Problem::Limit),
            _ => return Err(Problem::BadResponse),
        }
        let body = Zeroizing::new(body);
        if body.len() > MAX_BODY_BYTES {
            return Err(Problem::BadResponse);
        }
        let v: Value = serde_json::from_str(&body).map_err(|_| {
            if site.kind == Kind::Auto {
                Problem::Unsupported
            } else {
                Problem::BadResponse
            }
        })?;
        if v.get("error").is_some_and(|e| !e.is_null())
            || v["success"] == false
            || v["code"] == false
        {
            return Err(Problem::BadResponse);
        }
        Ok(v)
    };
    Ok(get)
}

fn probe(site: &Site, key: &[u8], client: &impl Get) -> Result<Reading> {
    let get = getter(site, key, client)?;
    let read = |kind| -> Result<Reading> {
        let (value, unit, unlimited) = match kind {
            Kind::NewApi => {
                let v = get(NEW)?;
                let d = &v["data"];
                if d["object"] != "token_usage" {
                    return Err(Problem::Unsupported);
                }
                let unlimited = d["unlimited_quota"].as_bool().ok_or(Problem::BadResponse)?;
                (
                    if unlimited {
                        None
                    } else {
                        Some(number(&d["total_available"])?)
                    },
                    "quota",
                    unlimited,
                )
            }
            Kind::Sub2Api => {
                let v = get(SUB)?;
                if !matches!(v["mode"].as_str(), Some("quota_limited" | "unrestricted")) {
                    return Err(Problem::Unsupported);
                }
                if v["isValid"] == false {
                    return Err(Problem::Auth);
                }
                if v["unit"] != "USD" {
                    return Err(Problem::BadResponse);
                }
                (Some(number(&v["remaining"])?), "USD", false)
            }
            Kind::OneApi => {
                let v = get(ONE)?;
                if v["object"] != "billing_subscription" {
                    return Err(Problem::Unsupported);
                }
                let total = number(&v["hard_limit_usd"])?;
                // Upstream also uses this value as an unlimited sentinel.
                if total == Decimal::from(100_000_000u32) {
                    return Err(Problem::BadResponse);
                }
                let u = get(USED)?;
                if u["object"] != "list" {
                    return Err(Problem::BadResponse);
                }
                let used = number(&u["total_usage"])?
                    .checked_div(Decimal::from(100))
                    .ok_or(Problem::Type)?;
                (
                    Some(total.checked_sub(used).ok_or(Problem::Type)?),
                    "units",
                    false,
                )
            }
            Kind::Custom => return custom(site, &get("")?),
            Kind::Auto => return Err(Problem::Unsupported),
        };
        Ok(Reading {
            kind,
            value,
            unit: unit.into(),
            unlimited,
        })
    };
    if site.kind != Kind::Auto {
        return read(site.kind);
    }
    for kind in [Kind::NewApi, Kind::Sub2Api, Kind::OneApi] {
        match read(kind) {
            Err(Problem::Unsupported) => continue,
            other => return other,
        }
    }
    Err(Problem::Unsupported)
}

fn web() -> Result<Web> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .https_only(true)
        .build()
        .map_err(|_| Problem::Network)?;
    Ok(Web {
        client,
        deadline: Instant::now() + Duration::from_secs(15),
    })
}
/// Call only after confirming the full site and allowed paths in the UI.
pub fn query(site: &Site, key: &[u8]) -> Result<Reading> {
    validate(site)?;
    probe(site, key, &web()?)
}
fn site_usage(site: &Site, key: &[u8], client: &impl Get) -> Result<SiteUsage> {
    if !matches!(site.kind, Kind::Sub2Api | Kind::Auto) {
        return Err(Problem::Unsupported);
    }
    let data = getter(site, key, client)?(SUB)?;
    if !matches!(
        data["mode"].as_str(),
        Some("quota_limited" | "unrestricted")
    ) {
        return Err(Problem::Unsupported);
    }
    if data["isValid"] == false {
        return Err(Problem::Auth);
    }
    let part = |name: &str| -> Result<Option<Count>> {
        let value = &data["usage"][name];
        if value.is_null() {
            return Ok(None);
        }
        let total_tokens = value["total_tokens"].as_u64().ok_or(Problem::BadResponse)?;
        let optional = |key: &str| -> Result<Option<u64>> {
            if value[key].is_null() {
                Ok(None)
            } else {
                value[key].as_u64().map(Some).ok_or(Problem::BadResponse)
            }
        };
        let result = Count {
            total_tokens,
            input_tokens: optional("input_tokens")?,
            output_tokens: optional("output_tokens")?,
        };
        if result.valid() {
            Ok(Some(result))
        } else {
            Err(Problem::BadResponse)
        }
    };
    let usage = SiteUsage {
        today: part("today")?,
        total: part("total")?,
    };
    if usage.today.is_none() && usage.total.is_none() {
        return Err(Problem::Unsupported);
    }
    Ok(usage)
}
/// User explicitly selected an existing Sub2API site. One GET, no discovery.
pub fn query_usage(site: &Site, key: &[u8]) -> Result<SiteUsage> {
    validate(site)?;
    site_usage(site, key, &web()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    struct Fixture {
        calls: RefCell<Vec<String>>,
        responses: Vec<(&'static str, u16, &'static str)>,
    }
    impl Get for Fixture {
        fn get(&self, url: Url, key: &[u8], _: &Site) -> Result<(u16, String)> {
            assert_eq!(
                url.origin().ascii_serialization(),
                "https://relay.example.org:8443"
            );
            assert_eq!(key, b"site-only");
            self.calls.borrow_mut().push(url.path().into());
            let (code, body) = self
                .responses
                .iter()
                .find(|r| r.0 == url.path())
                .map(|r| (r.1, r.2))
                .unwrap_or((404, ""));
            Ok((code, body.into()))
        }
    }
    fn site(kind: Kind) -> Site {
        Site {
            alias: "Lab".into(),
            kind,
            endpoint: "https://relay.example.org:8443".into(),
            ..Site::default()
        }
    }
    fn fixture(rows: Vec<(&'static str, u16, &'static str)>) -> Fixture {
        Fixture {
            calls: RefCell::new(vec![]),
            responses: rows,
        }
    }
    #[test]
    fn token_statistics_use_only_reported_counts_from_one_request() {
        let f = fixture(vec![(
            SUB,
            200,
            r#"{"mode":"unrestricted","remaining":6.9,"usage":{"today":{"total_tokens":1420,"input_tokens":200,"output_tokens":20,"cache_read_tokens":1200},"total":{"total_tokens":2000}}}"#,
        )]);
        let result = site_usage(&site(Kind::Auto), b"site-only", &f).unwrap();
        assert_eq!(result.today.unwrap().total_tokens, 1420);
        assert_eq!(result.total.unwrap().input_tokens, None);
        assert_eq!(f.calls.borrow().as_slice(), [SUB]);
        assert_eq!(
            site_usage(&site(Kind::NewApi), b"site-only", &f),
            Err(Problem::Unsupported)
        );
        assert_eq!(f.calls.borrow().len(), 1);
    }
    #[test]
    fn tokens_reject_missing_counts_invalid_values_and_redirects() {
        for (status, body, error) in [
            (
                200,
                r#"{"mode":"quota_limited","remaining":2000}"#,
                Problem::Unsupported,
            ),
            (
                200,
                r#"{"mode":"unrestricted","usage":{"today":{"total_tokens":-1}}}"#,
                Problem::BadResponse,
            ),
            (
                200,
                r#"{"mode":"unrestricted","usage":{"today":{"total_tokens":25,"input_tokens":24,"output_tokens":4}}}"#,
                Problem::BadResponse,
            ),
            (
                200,
                r#"{"mode":"unrestricted","usage":{"today":{"total_tokens":2.5}}}"#,
                Problem::BadResponse,
            ),
            (301, "{}", Problem::Redirect),
            (401, "{}", Problem::Auth),
        ] {
            let f = fixture(vec![(SUB, status, body)]);
            assert_eq!(
                site_usage(&site(Kind::Sub2Api), b"site-only", &f),
                Err(error)
            );
            assert_eq!(f.calls.borrow().len(), 1);
        }
    }

    #[test]
    fn new_api_uses_token_scope_without_inventing_a_currency() {
        let f = fixture(vec![(
            NEW,
            200,
            r#"{"code":true,"data":{"object":"token_usage","total_available":32000,"unlimited_quota":false,"user_quota":{"total_available":120000}}}"#,
        )]);
        let r = probe(&site(Kind::Auto), b"site-only", &f).unwrap();
        assert_eq!(r.kind, Kind::NewApi);
        assert_eq!(r.unit, "quota");
        assert_eq!(r.value, Some(32000.into()));
        assert_eq!(*f.calls.borrow(), [NEW]);
        let f = fixture(vec![(
            NEW,
            200,
            r#"{"data":{"object":"token_usage","total_available":0,"unlimited_quota":true}}"#,
        )]);
        let r = probe(&site(Kind::NewApi), b"site-only", &f).unwrap();
        assert!(r.unlimited && r.value.is_none());
    }
    #[test]
    fn sub2_api_handles_both_wallet_and_limited_modes() {
        for text in [
            r#"{"mode":"quota_limited","remaining":12.3456,"unit":"USD"}"#,
            r#"{"mode":"unrestricted","remaining":"12.3456","balance":12.3456,"unit":"USD"}"#,
        ] {
            let f = fixture(vec![(NEW, 200, "<html>fallback</html>"), (SUB, 200, text)]);
            let r = probe(&site(Kind::Auto), b"site-only", &f).unwrap();
            assert_eq!(r.kind, Kind::Sub2Api);
            assert_eq!(r.display(true), "12.3456 USD");
            assert_eq!(*f.calls.borrow(), [NEW, SUB]);
        }
    }
    #[test]
    fn one_api_deducts_hundredths_and_rejects_missing_usage() {
        let f = fixture(vec![
            (
                ONE,
                200,
                r#"{"object":"billing_subscription","hard_limit_usd":20}"#,
            ),
            (USED, 200, r#"{"object":"list","total_usage":321}"#),
        ]);
        let r = probe(&site(Kind::Auto), b"site-only", &f).unwrap();
        assert_eq!(r.kind, Kind::OneApi);
        assert_eq!(r.display(true), "16.79 units");
        assert_eq!(*f.calls.borrow(), [NEW, SUB, ONE, USED]);
        let f = fixture(vec![(
            ONE,
            200,
            r#"{"object":"billing_subscription","hard_limit_usd":20}"#,
        )]);
        assert!(probe(&site(Kind::OneApi), b"site-only", &f).is_err());
    }
    #[test]
    fn unsupported_shapes_have_no_fabricated_zero() {
        for kind in [Kind::Auto, Kind::NewApi, Kind::Sub2Api, Kind::OneApi] {
            let f = fixture(vec![(NEW, 200, "{}"), (SUB, 200, "{}"), (ONE, 200, "{}")]);
            assert_eq!(
                probe(&site(kind), b"site-only", &f),
                Err(Problem::Unsupported)
            )
        }
    }
    #[test]
    fn endpoint_and_header_controls_run_before_transport() {
        let f = fixture(vec![]);
        for endpoint in [
            "http://relay.example.org",
            "https://user@foo.example",
            "https://foo.example/x?key=secret",
            "https://127.0.0.1",
            "https://localhost",
            "https://x.local",
            "https://foo.example//evil",
            "https://foo.example#bad",
            "https://foo.example/../escape",
        ] {
            let mut s = site(Kind::Auto);
            s.endpoint = endpoint.into();
            assert_eq!(probe(&s, b"site-only", &f), Err(Problem::Address));
        }
        for name in [
            "Host",
            "Cookie",
            "Content-Length",
            "X-Forwarded-For",
            "X-Key\r\nHost",
            "X-HTTP-Method-Override",
        ] {
            let mut s = site(Kind::Custom);
            s.header = name.into();
            assert_eq!(probe(&s, b"site-only", &f), Err(Problem::Header))
        }
        assert_eq!(probe(&site(Kind::Auto), b"key\n", &f), Err(Problem::Key));
        assert!(f.calls.borrow().is_empty());
    }
    #[test]
    fn redirects_auth_and_limits_stop_detection() {
        for (code, expected) in [
            (301, Problem::Redirect),
            (307, Problem::Redirect),
            (401, Problem::Auth),
            (403, Problem::Auth),
            (429, Problem::Limit),
        ] {
            let f = fixture(vec![(NEW, code, "https://other.example.org")]);
            assert_eq!(probe(&site(Kind::Auto), b"site-only", &f), Err(expected));
            assert_eq!(*f.calls.borrow(), [NEW]);
        }
    }
    #[test]
    fn custom_selects_only_bounded_numbers() {
        let mut s = site(Kind::Custom);
        s.endpoint.push_str("/me");
        s.header = "X-Api-Key".into();
        let f = fixture(vec![(
            "/me",
            200,
            r#"{"items":[{"amount":"0.0000123456789","empty":null,"bool":true}]}"#,
        )]);
        assert_eq!(header(&s).unwrap().as_str(), "x-api-key");
        s.selector = "$.items.0.amount".into();
        let r = probe(&s, b"site-only", &f).unwrap();
        assert_eq!(r.display(true), "0.0000123456789 USD");
        for selector in ["items", "items.0", "items.0.bool", "items.0.empty"] {
            s.selector = selector.into();
            assert_eq!(probe(&s, b"site-only", &f), Err(Problem::Type));
        }
        for selector in ["items.1.amount", "items.*", "items..amount", "eval()"] {
            s.selector = selector.into();
            assert_eq!(probe(&s, b"site-only", &f), Err(Problem::Path))
        }
    }
}
