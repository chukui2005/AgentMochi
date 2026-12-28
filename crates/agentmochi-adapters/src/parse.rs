//! 响应解析。只输出已知币种与安全值，金额保持十进制精度。

use crate::{endpoint::Scope, error::BalanceError};
use agentmochi_core::model::Provider;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

type Result<T> = std::result::Result<T, BalanceError>;

/// 只接受已知币种，上游给出的其他字符串不进入输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Currency {
    #[serde(rename = "CNY")]
    Cny,
    #[serde(rename = "USD")]
    Usd,
}

impl Currency {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.eq_ignore_ascii_case("CNY") {
            Some(Self::Cny)
        } else if raw.eq_ignore_ascii_case("USD") {
            Some(Self::Usd)
        } else {
            None
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Cny => "CNY",
            Self::Usd => "USD",
        }
    }
}

/// 余额类指标。缺值保持 None，不补零。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalanceAmount {
    pub currency: Currency,
    /// 服务给出的可用总额。
    pub available: Option<Decimal>,
    /// DeepSeek 赠金，已包含在总额内，不重复相加。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub granted: Option<Decimal>,
    /// DeepSeek 充值金，已包含在总额内，不重复相加。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topped_up: Option<Decimal>,
    /// DeepSeek 的 is_available，单独保留。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usable: Option<bool>,
    /// Kimi 现金余额，可为负。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cash: Option<Decimal>,
    /// Kimi 代金券余额。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voucher: Option<Decimal>,
}

/// Key 上限状态。只有服务明确返回 null 才算未设上限，字段缺失视为未知。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyLimitState {
    Unlimited,
    Limited,
    Unknown,
}

/// OpenRouter Key 限额。未设上限不等于余额无限，缺值也不等于未设上限。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyLimitInfo {
    pub currency: Currency,
    pub limit_state: KeyLimitState,
    pub limit: Option<Decimal>,
    pub remaining: Option<Decimal>,
    pub used: Option<Decimal>,
    /// 只接受已知周期关键字或严格的 UTC 时间戳。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
}

/// OpenRouter 账户额度。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditsInfo {
    pub currency: Currency,
    pub total: Option<Decimal>,
    pub used: Option<Decimal>,
    /// total − used，可为负；任一缺失或溢出时为 None。
    pub remaining: Option<Decimal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BalanceMetric {
    Balance(BalanceAmount),
    KeyLimit(KeyLimitInfo),
    Credits(CreditsInfo),
}

/// 一次查询的结果。范围随指标一起返回，避免把 Key 限额写成账户余额。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceReport {
    pub scope: Scope,
    pub metrics: Vec<BalanceMetric>,
}

/// 按服务与范围解析正文。范围不匹配时不猜测。
pub fn parse(provider: Provider, scope: Scope, body: &str) -> Result<BalanceReport> {
    let root: Value = serde_json::from_str(body).map_err(|_| BalanceError::MalformedResponse)?;
    match (provider, scope) {
        (Provider::Deepseek, Scope::Account) => parse_deepseek(&root),
        (Provider::Kimi, Scope::Account) => parse_kimi(&root),
        (Provider::Openrouter, Scope::Key) => parse_openrouter_key(&root),
        (Provider::Openrouter, Scope::Account) => parse_openrouter_credits(&root),
        _ => Err(BalanceError::Unsupported),
    }
}

/// 即使 HTTP 200 同时带有占位读数，也不能用失败响应覆盖上次成功值。
/// 仅 OpenRouter 的 error.code 按 HTTP 状态分类，不猜测其他服务的业务码或消息。
pub(crate) fn check_api_error(root: &Value, provider: Provider) -> Result<()> {
    if let Some(error) = root.get("error")
        && !matches!(error, Value::Null | Value::Bool(false))
    {
        return Err(
            match (provider, error.get("code").and_then(Value::as_u64)) {
                (Provider::Openrouter, Some(401)) => BalanceError::Unauthorized,
                (Provider::Openrouter, Some(403)) => BalanceError::Forbidden,
                (Provider::Openrouter, Some(429)) => BalanceError::RateLimited {
                    retry_after_seconds: None,
                },
                _ => BalanceError::BusinessFailure { code: None },
            },
        );
    }
    if matches!(root.get("success"), Some(Value::Bool(false)))
        || matches!(root.get("status"), Some(Value::Bool(false)))
    {
        return Err(BalanceError::BusinessFailure { code: None });
    }
    Ok(())
}

fn parse_deepseek(root: &Value) -> Result<BalanceReport> {
    let object = root.as_object().ok_or(BalanceError::MalformedResponse)?;
    check_api_error(root, Provider::Deepseek)?;
    let usable = object.get("is_available").and_then(Value::as_bool);
    let infos = object
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or(BalanceError::MalformedResponse)?;
    let mut metrics = Vec::new();
    let mut dropped_currency = false;
    for info in infos {
        // 单项损坏时仍可显示已知的正余额，但不能推断整个账号耗尽。
        let Some(info) = info.as_object() else {
            dropped_currency = true;
            continue;
        };
        let Some(currency) = info
            .get("currency")
            .and_then(Value::as_str)
            .and_then(Currency::parse)
        else {
            dropped_currency = true;
            continue;
        };
        let available = amount(info.get("total_balance"));
        let granted = amount(info.get("granted_balance"));
        let topped_up = amount(info.get("topped_up_balance"));
        if available.is_none() && granted.is_none() && topped_up.is_none() {
            // 空指标不能写入缓存，也不能据剩余的零值断言账号耗尽。
            dropped_currency = true;
            continue;
        }
        metrics.push(BalanceMetric::Balance(BalanceAmount {
            currency,
            available,
            granted,
            topped_up,
            usable,
            cash: None,
            voucher: None,
        }));
    }
    // 分项已计入总额，不能相加推算，也不能只凭分项报告查询成功。
    if !metrics.iter().any(|m| {
        matches!(m, BalanceMetric::Balance(b)
        if b.available.is_some_and(|v| !dropped_currency || v > Decimal::ZERO))
    }) {
        return Err(BalanceError::NoUsableData);
    }
    Ok(BalanceReport {
        scope: Scope::Account,
        metrics,
    })
}

fn parse_kimi(root: &Value) -> Result<BalanceReport> {
    let object = root.as_object().ok_or(BalanceError::MalformedResponse)?;
    if let Some(code) = kimi_business_failure(object) {
        return Err(BalanceError::BusinessFailure { code });
    }
    check_api_error(root, Provider::Kimi)?;
    let data = object
        .get("data")
        .and_then(Value::as_object)
        .ok_or(BalanceError::NoUsableData)?;
    // 现金和代金券只是分项，不能替代可用额或据此判定耗尽。
    let available = amount(data.get("available_balance")).ok_or(BalanceError::NoUsableData)?;
    let metric = BalanceMetric::Balance(BalanceAmount {
        currency: Currency::Cny,
        available: Some(available),
        granted: None,
        topped_up: None,
        usable: None,
        cash: amount(data.get("cash_balance")),
        voucher: amount(data.get("voucher_balance")),
    });
    Ok(BalanceReport {
        scope: Scope::Account,
        metrics: vec![metric],
    })
}

/// Kimi 业务码分类。只有明确的 0 才算成功。
enum BusinessCode {
    Missing,
    Zero,
    NonZero(i64),
    Unreadable,
}

fn business_code(object: &Map<String, Value>) -> BusinessCode {
    match object.get("code") {
        None => BusinessCode::Missing,
        Some(Value::Number(number)) => match number.as_i64() {
            Some(0) => BusinessCode::Zero,
            Some(value) => BusinessCode::NonZero(value),
            None => BusinessCode::Unreadable,
        },
        Some(Value::String(text)) => match text.trim().parse::<i64>() {
            Ok(0) => BusinessCode::Zero,
            Ok(value) => BusinessCode::NonZero(value),
            Err(_) => BusinessCode::Unreadable,
        },
        Some(_) => BusinessCode::Unreadable,
    }
}

/// 返回 Some 表示业务失败，内部为可安全显示的非零业务码。
fn kimi_business_failure(object: &Map<String, Value>) -> Option<Option<i64>> {
    // 非零业务码与不可识别的业务码都算失败；0 或缺失不算失败。
    let (code_failed, safe_code) = match business_code(object) {
        BusinessCode::NonZero(value) => (true, Some(value)),
        BusinessCode::Unreadable => (true, None),
        BusinessCode::Zero | BusinessCode::Missing => (false, None),
    };
    // 允许旧响应省略 status；存在时只有布尔 true 表示成功。
    let status_failed = !matches!(object.get("status"), None | Some(Value::Bool(true)));
    if !status_failed && !code_failed {
        return None;
    }
    Some(safe_code)
}

fn openrouter_data(root: &Value) -> Result<&Map<String, Value>> {
    check_api_error(root, Provider::Openrouter)?;
    root.get("data")
        .and_then(Value::as_object)
        .ok_or(BalanceError::MalformedResponse)
}

fn parse_openrouter_key(root: &Value) -> Result<BalanceReport> {
    let data = openrouter_data(root)?;
    let limit_value = data.get("limit");
    let limit = amount(limit_value);
    // null 才是未设上限；字段缺失或值不可解析时保持未知。
    let limit_state = match limit_value {
        None => KeyLimitState::Unknown,
        Some(Value::Null) => KeyLimitState::Unlimited,
        Some(_) if limit.is_some() => KeyLimitState::Limited,
        Some(_) => KeyLimitState::Unknown,
    };
    // 未设 Key 上限时没有剩余额，不能让占位零值触发耗尽提醒。
    let remaining = match limit_state {
        KeyLimitState::Unlimited => None,
        _ => amount(data.get("limit_remaining")),
    };
    let used = amount(data.get("usage"));
    let reset = data
        .get("limit_reset")
        .and_then(Value::as_str)
        .and_then(safe_reset);
    if limit.is_none() && remaining.is_none() && used.is_none() {
        return Err(BalanceError::NoUsableData);
    }
    let metric = BalanceMetric::KeyLimit(KeyLimitInfo {
        currency: Currency::Usd,
        limit_state,
        limit,
        remaining,
        used,
        reset,
    });
    Ok(BalanceReport {
        scope: Scope::Key,
        metrics: vec![metric],
    })
}

fn parse_openrouter_credits(root: &Value) -> Result<BalanceReport> {
    let data = openrouter_data(root)?;
    let total = amount(data.get("total_credits"));
    let used = amount(data.get("total_usage"));
    // 只做一次 checked 相减，任一缺失或溢出都保持 None。
    let remaining = total
        .zip(used)
        .and_then(|(total, used)| total.checked_sub(used));
    if total.is_none() && used.is_none() {
        return Err(BalanceError::NoUsableData);
    }
    let metric = BalanceMetric::Credits(CreditsInfo {
        currency: Currency::Usd,
        total,
        used,
        remaining,
    });
    Ok(BalanceReport {
        scope: Scope::Account,
        metrics: vec![metric],
    })
}

/// 金额按十进制文本读取，超出十进制精度时视为缺值而不是舍入。
fn amount(value: Option<&Value>) -> Option<Decimal> {
    let text = match value? {
        Value::String(text) => text.trim(),
        Value::Number(number) => number.as_str(),
        _ => return None,
    };
    // 科学计数法单独解析，普通文本按精确十进制读取。
    if text.contains(['e', 'E']) {
        Decimal::from_scientific(text).ok()
    } else {
        Decimal::from_str_exact(text).ok()
    }
}

/// 只接受已知周期关键字或严格的 UTC 时间戳，其余文本丢弃。
pub fn safe_reset(raw: &str) -> Option<String> {
    let value = raw.trim();
    let known = ["daily", "weekly", "monthly"];
    if known
        .iter()
        .any(|keyword| value.eq_ignore_ascii_case(keyword))
    {
        return Some(value.to_ascii_lowercase());
    }
    if is_safe_timestamp(value) {
        return Some(value.to_owned());
    }
    None
}

fn is_safe_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    let digits = |index: usize| bytes[index].is_ascii_digit();
    (0..4).all(digits)
        && bytes[4] == b'-'
        && (5..7).all(digits)
        && bytes[7] == b'-'
        && (8..10).all(digits)
        && bytes[10] == b'T'
        && (11..13).all(digits)
        && bytes[13] == b':'
        && (14..16).all(digits)
        && bytes[16] == b':'
        && (17..19).all(digits)
        && bytes[19] == b'Z'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> Decimal {
        Decimal::from_str_exact(text).unwrap()
    }

    fn balance(report: &BalanceReport) -> &BalanceAmount {
        match &report.metrics[0] {
            BalanceMetric::Balance(amount) => amount,
            other => panic!("unexpected metric: {other:?}"),
        }
    }

    #[test]
    fn deepseek_granted_is_not_added_to_total_again() {
        let body = r#"{
            "is_available": true,
            "balance_infos": [
                {"currency": "CNY", "total_balance": "110.00",
                 "granted_balance": "10.00", "topped_up_balance": "100.00"}
            ]
        }"#;
        let report = parse(Provider::Deepseek, Scope::Account, body).unwrap();
        assert_eq!(report.scope, Scope::Account);
        let amount = balance(&report);
        assert_eq!(amount.currency, Currency::Cny);
        assert_eq!(amount.available, Some(decimal("110")));
        assert_eq!(amount.granted, Some(decimal("10")));
        assert_eq!(amount.topped_up, Some(decimal("100")));
        assert_eq!(amount.usable, Some(true));
        assert_eq!(amount.cash, None);
    }

    #[test]
    fn deepseek_broken_entry_keeps_other_currencies() {
        let body = r#"{
            "is_available": false,
            "balance_infos": [
                {"currency": "CNY", "total_balance": "0.0000000000000000000000000001"},
                {"currency": "EUR", "total_balance": "5"},
                "broken",
                {"currency": "USD", "total_balance": "not-a-number", "granted_balance": "1.5"}
            ]
        }"#;
        let report = parse(Provider::Deepseek, Scope::Account, body).unwrap();
        assert_eq!(report.metrics.len(), 2);
        let BalanceMetric::Balance(cny) = &report.metrics[0] else {
            panic!("expected balance metric");
        };
        assert_eq!(cny.currency, Currency::Cny);
        assert_eq!(
            cny.available,
            Some(decimal("0.0000000000000000000000000001"))
        );
        assert_eq!(cny.usable, Some(false));
        let BalanceMetric::Balance(usd) = &report.metrics[1] else {
            panic!("expected balance metric");
        };
        assert_eq!(usd.currency, Currency::Usd);
        // 总额缺失时不补零，也不由赠金推算。
        assert_eq!(usd.available, None);
        assert_eq!(usd.granted, Some(decimal("1.5")));
    }

    #[test]
    fn deepseek_unknown_rows_never_turn_one_empty_currency_into_depletion() {
        for partial in [
            serde_json::json!(null),
            serde_json::json!({"total_balance":"42"}),
            serde_json::json!({"currency":"EUR","total_balance":"42"}),
        ] {
            let body = serde_json::json!({"balance_infos":[
                {"currency":"CNY","total_balance":"0"},partial
            ]});
            assert_eq!(
                parse(Provider::Deepseek, Scope::Account, &body.to_string()),
                Err(BalanceError::NoUsableData)
            );
        }
    }

    #[test]
    fn deepseek_requires_a_total_and_does_not_infer_depletion_from_partial_data() {
        let body = r#"{"balance_infos":[
            {"currency":"CNY","granted_balance":"3.00","topped_up_balance":"7.00"},
            {"currency":"USD","total_balance":"invalid"}
        ]}"#;
        assert_eq!(
            parse(Provider::Deepseek, Scope::Account, body),
            Err(BalanceError::NoUsableData)
        );
        let body = r#"{"balance_infos":[
            {"currency":"CNY","total_balance":"invalid"},
            {"currency":"USD","total_balance":"0"}
        ]}"#;
        assert_eq!(
            parse(Provider::Deepseek, Scope::Account, body),
            Err(BalanceError::NoUsableData)
        );
        let positive = body.replace(r#""0""#, r#""20""#);
        let report = parse(Provider::Deepseek, Scope::Account, &positive).unwrap();
        assert_eq!(report.metrics.len(), 1);
        assert_eq!(balance(&report).available, Some(decimal("20")));
    }

    #[test]
    fn deepseek_missing_or_empty_payload_is_an_error() {
        assert_eq!(
            parse(
                Provider::Deepseek,
                Scope::Account,
                r#"{"is_available":true}"#
            ),
            Err(BalanceError::MalformedResponse)
        );
        assert_eq!(
            parse(
                Provider::Deepseek,
                Scope::Account,
                r#"{"balance_infos":[]}"#
            ),
            Err(BalanceError::NoUsableData)
        );
        assert_eq!(
            parse(Provider::Deepseek, Scope::Account, "<html>"),
            Err(BalanceError::MalformedResponse)
        );
        assert_eq!(
            parse(Provider::Deepseek, Scope::Key, r#"{"balance_infos":[]}"#),
            Err(BalanceError::Unsupported)
        );
    }

    #[test]
    fn kimi_negative_cash_keeps_available_amount() {
        let body = r#"{"code":0,"status":true,"data":
            {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;
        let report = parse(Provider::Kimi, Scope::Account, body).unwrap();
        let amount = balance(&report);
        assert_eq!(amount.currency, Currency::Cny);
        assert_eq!(amount.available, Some(decimal("10")));
        assert_eq!(amount.cash, Some(decimal("-2")));
        assert_eq!(amount.voucher, Some(decimal("10")));
    }

    #[test]
    fn kimi_requires_a_valid_total_and_an_unambiguous_status() {
        for body in [
            r#"{"data":{"cash_balance":0}}"#,
            r#"{"data":{"available_balance":"bad","voucher_balance":15}}"#,
        ] {
            assert_eq!(
                parse(Provider::Kimi, Scope::Account, body),
                Err(BalanceError::NoUsableData)
            );
        }
        let failed = r#"{"status":"false","data":{"available_balance":0}}"#;
        assert_eq!(
            parse(Provider::Kimi, Scope::Account, failed),
            Err(BalanceError::BusinessFailure { code: None })
        );
        let zero = r#"{"status":true,"error":null,"data":{"available_balance":0}}"#;
        let report = parse(Provider::Kimi, Scope::Account, zero).unwrap();
        assert_eq!(balance(&report).available, Some(Decimal::ZERO));
    }

    #[test]
    fn explicit_failure_is_distinct_from_deepseek_unavailable() {
        let unavailable = r#"{"is_available":false,"balance_infos":[
            {"currency":"CNY","total_balance":"0"}]}"#;
        let report = parse(Provider::Deepseek, Scope::Account, unavailable).unwrap();
        assert_eq!(balance(&report).usable, Some(false));
        for flag in [r#""success":false"#, r#""status":false"#] {
            let failed = unavailable.replacen('{', &format!("{{{flag},"), 1);
            assert_eq!(
                parse(Provider::Deepseek, Scope::Account, &failed),
                Err(BalanceError::BusinessFailure { code: None })
            );
        }
    }

    #[test]
    fn kimi_business_failure_and_empty_data() {
        let failed = r#"{"code":40001,"status":false,"data":{"available_balance":10}}"#;
        assert_eq!(
            parse(Provider::Kimi, Scope::Account, failed),
            Err(BalanceError::BusinessFailure { code: Some(40001) })
        );
        let text_code = r#"{"code":"0x1","status":true,"data":{"available_balance":1}}"#;
        assert_eq!(
            parse(Provider::Kimi, Scope::Account, text_code),
            Err(BalanceError::BusinessFailure { code: None })
        );
        // status=false 即使业务码为 0 或缺失也算失败，但不会把 0 当成错误码。
        let zero_code = r#"{"code":0,"status":false,"data":{"available_balance":10}}"#;
        assert_eq!(
            parse(Provider::Kimi, Scope::Account, zero_code),
            Err(BalanceError::BusinessFailure { code: None })
        );
        let no_code = r#"{"status":false,"data":{"available_balance":10}}"#;
        assert_eq!(
            parse(Provider::Kimi, Scope::Account, no_code),
            Err(BalanceError::BusinessFailure { code: None })
        );
        let string_zero = r#"{"code":"0","data":{"available_balance":"1.25"}}"#;
        assert_eq!(
            balance(&parse(Provider::Kimi, Scope::Account, string_zero).unwrap()).available,
            Some(decimal("1.25"))
        );
        assert_eq!(
            parse(
                Provider::Kimi,
                Scope::Account,
                r#"{"code":0,"status":true}"#
            ),
            Err(BalanceError::NoUsableData)
        );
        assert_eq!(
            parse(
                Provider::Kimi,
                Scope::Account,
                r#"{"code":0,"data":{"available_balance":null}}"#
            ),
            Err(BalanceError::NoUsableData)
        );
    }

    #[test]
    fn openrouter_key_without_limit_still_reports_usage() {
        let body = r#"{"data":{"label":"sk-...","limit":null,
            "limit_remaining":null,"limit_reset":null,"usage":12.345678901234567890123456}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, body).unwrap();
        assert_eq!(report.scope, Scope::Key);
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.currency, Currency::Usd);
        assert_eq!(info.limit_state, KeyLimitState::Unlimited);
        assert_eq!(info.limit, None);
        assert_eq!(info.remaining, None);
        assert_eq!(info.used, Some(decimal("12.345678901234567890123456")));
        assert_eq!(info.reset, None);
    }

    #[test]
    fn openrouter_unlimited_key_discards_placeholder_remaining() {
        let body = r#"{"data":{"limit":null,"limit_remaining":0,"usage":5}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, body).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.limit_state, KeyLimitState::Unlimited);
        assert_eq!(info.remaining, None);
        assert_eq!(info.used, Some(decimal("5")));
        assert_eq!(
            parse(
                Provider::Openrouter,
                Scope::Key,
                r#"{"data":{"limit":null,"limit_remaining":0}}"#
            ),
            Err(BalanceError::NoUsableData)
        );
    }

    #[test]
    fn openrouter_key_missing_limit_is_unknown_not_unlimited() {
        let body = r#"{"data":{"usage":1}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, body).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.limit_state, KeyLimitState::Unknown);
        assert_eq!(info.limit, None);
        assert_eq!(info.used, Some(decimal("1")));

        let unreadable = r#"{"data":{"limit":"","usage":1}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, unreadable).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.limit_state, KeyLimitState::Unknown);
        assert_eq!(info.limit, None);
    }

    #[test]
    fn scientific_notation_amounts_are_parsed_exactly() {
        let body = r#"{"data":{"limit":1e2,"limit_remaining":1.5E-1,"usage":"2e-2"}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, body).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.limit_state, KeyLimitState::Limited);
        assert_eq!(info.limit, Some(decimal("100")));
        assert_eq!(info.remaining, Some(decimal("0.15")));
        assert_eq!(info.used, Some(decimal("0.02")));
        // 科学计数法同样不允许溢出后静默取整。
        let huge = r#"{"data":{"usage":1e40}}"#;
        assert_eq!(
            parse(Provider::Openrouter, Scope::Key, huge),
            Err(BalanceError::NoUsableData)
        );
    }

    #[test]
    fn openrouter_key_keeps_limit_and_filters_reset_text() {
        let limited = r#"{"data":{"limit":10,"limit_remaining":4.2,
            "limit_reset":"monthly","usage":"5.8"}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, limited).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.limit_state, KeyLimitState::Limited);
        assert_eq!(info.limit, Some(decimal("10")));
        assert_eq!(info.remaining, Some(decimal("4.2")));
        assert_eq!(info.used, Some(decimal("5.8")));
        assert_eq!(info.reset.as_deref(), Some("monthly"));

        let unsafe_reset = r#"{"data":{"limit":1,"limit_reset":"see https://evil.example"}}"#;
        let report = parse(Provider::Openrouter, Scope::Key, unsafe_reset).unwrap();
        let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
            panic!("expected key limit");
        };
        assert_eq!(info.reset, None);
        assert_eq!(
            parse(Provider::Openrouter, Scope::Key, r#"{"data":{}}"#),
            Err(BalanceError::NoUsableData)
        );
    }

    #[test]
    fn openrouter_credits_keep_negative_remaining_and_drop_overflow() {
        let negative = r#"{"data":{"total_credits":75,"total_usage":80}}"#;
        let report = parse(Provider::Openrouter, Scope::Account, negative).unwrap();
        assert_eq!(report.scope, Scope::Account);
        let BalanceMetric::Credits(info) = &report.metrics[0] else {
            panic!("expected credits");
        };
        assert_eq!(info.remaining, Some(decimal("-5")));

        let missing = r#"{"data":{"total_credits":75}}"#;
        let missing = parse(Provider::Openrouter, Scope::Account, missing).unwrap();
        let BalanceMetric::Credits(info) = &missing.metrics[0] else {
            panic!("expected credits");
        };
        assert_eq!(info.total, Some(decimal("75")));
        assert_eq!(info.used, None);
        assert_eq!(info.remaining, None);

        let overflow = r#"{"data":{"total_credits":79228162514264337593543950335,
            "total_usage":-1}}"#;
        let overflow = parse(Provider::Openrouter, Scope::Account, overflow).unwrap();
        let BalanceMetric::Credits(info) = &overflow.metrics[0] else {
            panic!("expected credits");
        };
        assert_eq!(info.remaining, None);
    }

    #[test]
    fn decimal_precision_is_exact() {
        let body = r#"{"data":{"total_credits":"0.3","total_usage":"0.1"}}"#;
        let report = parse(Provider::Openrouter, Scope::Account, body).unwrap();
        let BalanceMetric::Credits(info) = &report.metrics[0] else {
            panic!("expected credits");
        };
        assert_eq!(info.remaining, Some(decimal("0.2")));
        assert_eq!(info.remaining.unwrap().to_string(), "0.2");
        assert_eq!(
            decimal("0.1").checked_add(decimal("0.2")),
            Some(decimal("0.3"))
        );
        // 确定溢出的输入：最大值再加一。
        assert_eq!(Decimal::MAX.checked_add(Decimal::ONE), None);
    }

    #[test]
    fn metrics_serialize_with_known_currency_codes() {
        let body = r#"{"balance_infos":[{"currency":"USD","total_balance":"4.20"}]}"#;
        let report = parse(Provider::Deepseek, Scope::Account, body).unwrap();
        let json = serde_json::to_string(&report.metrics).unwrap();
        assert_eq!(
            json,
            r#"[{"kind":"balance","currency":"USD","available":"4.20"}]"#
        );
        assert_eq!(Currency::Cny.code(), "CNY");
        assert_eq!(Currency::parse(" usd "), Some(Currency::Usd));
        assert_eq!(Currency::parse("BTC"), None);
    }
}
