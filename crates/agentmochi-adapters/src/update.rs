//! GitHub's public feed is a hint. Only the embedded project key authenticates a release.
use agentmochi_core::scheduler::{Clock, SystemClock};
use agentmochi_core::update::{
    Artifact, CURRENT, Issue, MANIFEST_LIMIT, Release, Result, Signed, cancelled,
    query_release_tag, valid_retry_deadline, version,
};
use reqwest::{
    Url,
    blocking::{Client, Response},
    redirect::Policy,
};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

const FEED: &str = "https://api.github.com/repos/chukui2005/AgentMochi/releases/latest";
const LATEST_MANIFEST: &str =
    "https://github.com/chukui2005/AgentMochi/releases/latest/download/stable.json";
const ASSETS: &str = "https://github.com/chukui2005/AgentMochi/releases/download";
const MAX_FEED: u64 = 1_048_576;

fn location(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && match url.domain() {
            Some("api.github.com") => url.as_str() == FEED,
            Some("github.com") => url.as_str().starts_with(&format!("{ASSETS}/v")),
            Some(
                "release-assets.githubusercontent.com"
                | "objects.githubusercontent.com"
                | "github-releases.githubusercontent.com",
            ) => true,
            _ => false,
        }
}
fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .user_agent("AgentMochi-Update")
        .build()
        .map_err(|_| Issue::Network)
}
struct Reply<T> {
    status: u16,
    size: Option<u64>,
    target: Option<String>,
    body: T,
}

// GitHub also uses 403 for ordinary permission failures. A reset header
// alone is present even when there is quota left.
fn access_error(status: u16, headers: &reqwest::header::HeaderMap, now: i64) -> Option<Issue> {
    if status == 401 {
        return Some(Issue::Forbidden);
    }
    if !matches!(status, 403 | 429) {
        return None;
    }
    let number = |key: &str| {
        let text = headers.get(key)?.to_str().ok()?;
        text.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse::<i64>().ok())?
    };
    let exhausted = number("x-ratelimit-remaining") == Some(0);
    let delay = number("retry-after");
    let valid = |&at: &i64| valid_retry_deadline(at, now);
    let at = delay
        .and_then(|n| now.checked_add(n))
        .filter(valid)
        .or_else(|| {
            number("x-ratelimit-reset")
                .filter(|_| exhausted)
                .filter(valid)
        });
    if status == 403 && !exhausted && at.is_none() {
        return Some(Issue::Forbidden);
    }
    Some(Issue::RateLimited(at))
}

fn request<T>(
    location_str: &str,
    limit: u64,
    timeout: u64,
    cancel: &AtomicBool,
    mut send: impl FnMut(&Url, Duration) -> Result<Reply<T>>,
) -> Result<Reply<T>> {
    let mut url = Url::parse(location_str).map_err(|_| Issue::Location)?;
    let start = std::time::Instant::now();
    for _ in 0..4 {
        cancelled(cancel)?;
        if !location(&url)
            || url.fragment().is_some()
            || (matches!(url.domain(), Some("github.com" | "api.github.com"))
                && url.as_str() != location_str)
        {
            return Err(Issue::Location);
        }
        let left = Duration::from_secs(timeout)
            .checked_sub(start.elapsed())
            .filter(|d| !d.is_zero())
            .ok_or(Issue::Network)?;
        let r = send(&url, left);
        cancelled(cancel)?;
        let r = r?;
        match r.status {
            200 => {
                if r.size.is_some_and(|n| n > limit) {
                    return Err(Issue::Package);
                }
                return Ok(r);
            }
            301 | 302 | 303 | 307 | 308 => {
                if location_str == FEED {
                    return Err(Issue::Location);
                }
                let target = r.target.ok_or(Issue::Location)?;
                url = url.join(&target).map_err(|_| Issue::Location)?;
            }
            404 => return Err(Issue::NotFound),
            _ => return Err(Issue::Network),
        }
    }
    Err(Issue::Location)
}

fn fetch(c: &Client, url: &Url, timeout: Duration) -> Result<Reply<Response>> {
    let body = c
        .get(url.clone())
        .timeout(timeout)
        .send()
        .map_err(|_| Issue::Network)?;
    let status = body.status().as_u16();
    if let Some(issue) = access_error(status, body.headers(), SystemClock.now_unix()) {
        return Err(issue);
    }
    Ok(Reply {
        status,
        size: body.content_length(),
        target: body
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|h| h.to_str().ok())
            .map(String::from),
        body,
    })
}

fn get(
    c: &Client,
    location_str: &str,
    limit: u64,
    timeout: u64,
    cancel: &AtomicBool,
) -> Result<Response> {
    Ok(request(location_str, limit, timeout, cancel, |url, left| {
        fetch(c, url, left)
    })?
    .body)
}

use agentmochi_core::sprites::{self, Pack, Problem};

fn sprite_with<T>(
    pack: Pack,
    cancel: &AtomicBool,
    send: impl FnMut(&Url, Duration) -> Result<Reply<T>>,
) -> sprites::Result<T> {
    let url = format!("{ASSETS}/{}/{}", sprites::REVISION, pack.filename());
    let reply =
        request(&url, pack.info().bytes, 120, cancel, send).map_err(|issue| match issue {
            Issue::Cancelled => Problem::Cancelled,
            Issue::NotFound => Problem::NotFound,
            Issue::Location => Problem::Location,
            Issue::Package => Problem::Invalid,
            _ => Problem::Network,
        })?;
    if reply.size.is_some_and(|n| n != pack.info().bytes) {
        return Err(Problem::Invalid);
    }
    Ok(reply.body)
}

// The blocking update client cannot interrupt a stalled read. Drive the same
// HTTPS/redirect policy on the settings worker, with cancellation while
// awaiting headers or a chunk. No network worker survives the response.
// reqwest arms timers in send() itself, before the first poll. Build
// the future inside block_on even when the caller is a plain OS thread.
fn interruptible<T, F>(
    rt: &tokio::runtime::Runtime,
    cancel: &AtomicBool,
    start: impl FnOnce() -> F,
) -> Result<T>
where
    F: std::future::Future<Output = std::result::Result<T, reqwest::Error>>,
{
    rt.block_on(async {
        cancelled(cancel)?;
        let mut op = std::pin::pin!(start());
        loop {
            cancelled(cancel)?;
            if let Ok(out) = tokio::time::timeout(Duration::from_millis(80), &mut op).await {
                cancelled(cancel)?;
                return out.map_err(|_| Issue::Network);
            }
        }
    })
}

struct SpriteBody<'a> {
    chunk: bytes::Bytes,
    response: reqwest::Response,
    runtime: tokio::runtime::Runtime,
    cancel: &'a AtomicBool,
}
impl Read for SpriteBody<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.chunk.is_empty() {
            let next = interruptible(&self.runtime, self.cancel, || self.response.chunk())
                .map_err(std::io::Error::other)?;
            let Some(chunk) = next else {
                return Ok(0);
            };
            self.chunk = chunk;
        }
        let n = out.len().min(self.chunk.len());
        out[..n].copy_from_slice(&self.chunk.split_to(n));
        Ok(n)
    }
}

/// Called only by a settings installation job. A separate, unauthenticated
/// client never receives a service credential, account, or arbitrary URL.
pub fn sprite(pack: Pack, cancel: &AtomicBool) -> sprites::Result<impl Read + '_> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Problem::Network)?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(20))
        .user_agent("AgentMochi-Update")
        .build()
        .map_err(|_| Problem::Network)?;
    let response = sprite_with(pack, cancel, |url, left| {
        let body = interruptible(&runtime, cancel, || {
            client.get(url.clone()).timeout(left).send()
        })?;
        Ok(Reply {
            status: body.status().as_u16(),
            size: body.content_length(),
            target: body
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|h| h.to_str().ok())
                .map(String::from),
            body,
        })
    })?;
    Ok(SpriteBody {
        runtime,
        response,
        chunk: bytes::Bytes::new(),
        cancel,
    })
}

fn small<R: Read>(
    url: &str,
    max: u64,
    cancel: &AtomicBool,
    send: impl FnMut(&Url, Duration) -> Result<Reply<R>>,
) -> Result<Vec<u8>> {
    let mut r = request(url, max, 15, cancel, send)?.body.take(max + 1);
    let mut data = Vec::new();
    let read = r.read_to_end(&mut data);
    cancelled(cancel)?;
    read.map_err(|_| Issue::Network)?;
    if data.len() as u64 > max {
        return Err(Issue::Manifest);
    }
    Ok(data)
}
fn latest(feed: &[u8]) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Latest {
        tag_name: String,
        draft: bool,
        prerelease: bool,
    }
    let hint: Latest = serde_json::from_slice(feed).map_err(|_| Issue::Manifest)?;
    if hint.draft || hint.prerelease {
        return Err(Issue::NotFound);
    }
    let tag = hint.tag_name.strip_prefix('v').ok_or(Issue::Manifest)?;
    version(tag)?;
    Ok(tag.to_owned())
}
pub fn discover(root: &Path, cancel: &AtomicBool) -> Result<(String, Signed)> {
    cancelled(cancel)?;
    let c = client()?;
    let send = |url: &Url, left| fetch(&c, url, left);
    let feed = query_release_tag(
        root,
        || SystemClock.now_unix(),
        || latest(&small(FEED, MAX_FEED, cancel, send)?),
    );
    resolve(feed, cancel, send)
}

// Inspect exactly one redirect from the fixed permalink. Never follow a supplied
// URL here or allow "latest" for ordinary package and sprite downloads.
fn permalink_tag<T>(
    cancel: &AtomicBool,
    send: impl FnOnce(&Url, Duration) -> Result<Reply<T>>,
) -> Result<String> {
    cancelled(cancel)?;
    let url = Url::parse(LATEST_MANIFEST).map_err(|_| Issue::Location)?;
    let reply = send(&url, Duration::from_secs(15));
    cancelled(cancel)?;
    let reply = reply?;
    match reply.status {
        301 | 302 | 303 | 307 | 308 => {}
        404 => return Err(Issue::NotFound),
        200..=399 => return Err(Issue::Location),
        _ => return Err(Issue::Network),
    }
    let tag = reply
        .target
        .as_deref()
        .and_then(|url| url.strip_prefix(ASSETS))
        .and_then(|path| path.strip_prefix("/v"))
        .and_then(|tail| tail.strip_suffix("/stable.json"))
        .ok_or(Issue::Location)?;
    Ok(tag.to_owned())
}

fn resolve<R: Read>(
    feed: Result<String>,
    cancel: &AtomicBool,
    mut send: impl FnMut(&Url, Duration) -> Result<Reply<R>>,
) -> Result<(String, Signed)> {
    cancelled(cancel)?;
    match feed {
        Ok(tag) => signed_pair(tag, cancel, send),
        Err(Issue::RateLimited(first)) => permalink_tag(cancel, &mut send)
            .and_then(|tag| signed_pair(tag, cancel, send))
            .map_err(|err| match err {
                Issue::Network | Issue::NotFound => Issue::FallbackUnavailable(first),
                // Only the release service blocks this path. The API's own
                // deadline remains in its separate hint across restarts.
                Issue::RateLimited(other) => Issue::RateLimited(other.or(first)),
                _ => err,
            }),
        Err(err) => Err(err),
    }
}

fn signed_pair<R: Read>(
    tag: String,
    cancel: &AtomicBool,
    mut send: impl FnMut(&Url, Duration) -> Result<Reply<R>>,
) -> Result<(String, Signed)> {
    if version(&tag)? < version(CURRENT)? {
        return Err(Issue::Downgrade);
    }
    let base = format!("{ASSETS}/v{tag}");
    let payload = small(
        &format!("{base}/stable.json"),
        MANIFEST_LIMIT,
        cancel,
        &mut send,
    )?;
    let signature = small(&format!("{base}/stable.sig"), 64, cancel, send)?;
    Ok((tag, Signed::new(payload, signature)?))
}
pub fn download(
    release: &Release,
    kind: Artifact,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    release.accepts(release.version(), CURRENT)?;
    let name = release.name(kind)?;
    let file = dir.join(&name);
    if file.try_exists().map_err(|_| Issue::Storage)? {
        release.verify_file(kind, &file, cancel)?;
        return Ok(file);
    }
    let link = format!("{ASSETS}/v{}/{name}", release.version());
    let response = get(&client()?, &link, release.size(kind), 120, cancel)?;
    if response
        .content_length()
        .is_some_and(|n| n != release.size(kind))
    {
        return Err(Issue::Package);
    }
    release.stage(dir, kind, response, cancel)
}

#[cfg(test)]
mod fallback_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_limits_are_distinct_from_permission_and_transport_errors() {
        use reqwest::header::HeaderMap;
        let mut headers = HeaderMap::new();
        let now = 1_800_000_000;
        assert_eq!(
            access_error(429, &headers, now),
            Some(Issue::RateLimited(None))
        );
        headers.insert("x-ratelimit-reset", "1800000041".parse().unwrap());
        assert_eq!(access_error(403, &headers, now), Some(Issue::Forbidden));
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert_eq!(
            access_error(403, &headers, now),
            Some(Issue::RateLimited(Some(now + 41)))
        );
        headers.insert("retry-after", "67".parse().unwrap());
        assert_eq!(access_error(401, &headers, now), Some(Issue::Forbidden));
        assert_eq!(
            access_error(429, &headers, now),
            Some(Issue::RateLimited(Some(now + 67)))
        );
        headers.remove("x-ratelimit-remaining");
        assert_eq!(
            access_error(403, &headers, now),
            Some(Issue::RateLimited(Some(now + 67)))
        );
        for bad in ["-6", "9999999999999999999999999", "n/a", "0", "86401"] {
            headers.insert("retry-after", bad.parse().unwrap());
            assert_eq!(access_error(403, &headers, now), Some(Issue::Forbidden));
            assert_eq!(
                access_error(429, &headers, now),
                Some(Issue::RateLimited(None))
            );
        }
        assert_eq!(access_error(200, &headers, now), None);
        assert_eq!(access_error(502, &headers, now), None);
    }

    fn empty(status: u16, target: Option<&str>, size: Option<u64>) -> Result<Reply<()>> {
        Ok(Reply {
            status,
            target: target.map(String::from),
            size,
            body: (),
        })
    }
    #[test]
    fn sprite_uses_exact_pinned_asset_no_login_or_user_data() {
        let cancel = AtomicBool::new(false);
        for p in Pack::ALL {
            let mut count = 0;
            sprite_with(p, &cancel, |url, duration| {
                assert!(duration <= Duration::from_secs(120));
                count += 1;
                if count == 1 {
                    assert_eq!(url.as_str(), format!("{ASSETS}/v0.0.21/{}", p.filename()));
                    assert!(url.query().is_none() && url.username().is_empty());
                    empty(
                        302,
                        Some("https://release-assets.githubusercontent.com/asset?ticket=example"),
                        None,
                    )
                } else {
                    empty(200, None, Some(p.info().bytes))
                }
            })
            .unwrap();
            assert_eq!(count, 2);
        }
    }

    #[test]
    fn timed_sprite_request_can_be_created_without_polling_the_network() {
        // Construct the same timed future as the settings worker. Cancelling
        // before its first poll guarantees that no socket is opened.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        let request = client
            .get("https://example.invalid/sprite.pack")
            .timeout(Duration::from_secs(120));
        let cancel = AtomicBool::new(false);
        let result = interruptible(&runtime, &cancel, || {
            let future = request.send();
            cancel.store(true, std::sync::atomic::Ordering::Release);
            future
        });
        assert!(matches!(result, Err(Issue::Cancelled)));
    }

    #[test]
    fn cancelled_sprite_job_skips_request_construction() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let cancel = AtomicBool::new(true);
        let result = interruptible::<(), _>(&runtime, &cancel, || -> std::future::Ready<_> {
            panic!("a cancelled job must not start an HTTP operation")
        });
        assert_eq!(result, Err(Issue::Cancelled));
    }

    #[test]
    fn cancellation_interrupts_pending_headers_or_chunks_without_network() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        runtime.spawn(async move {
            tokio::time::sleep(Duration::from_millis(8)).await;
            stop.store(true, std::sync::atomic::Ordering::Release);
        });
        let result = interruptible::<(), _>(&runtime, &cancel, || async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Ok(())
        });
        assert_eq!(result, Err(Issue::Cancelled));
    }
    #[test]
    fn sprite_rejects_bad_redirects_status_size_timeout_and_cancel() {
        let p = Pack::Grok;
        let cancel = AtomicBool::new(false);
        for target in [
            "http://github.com/asset",
            "https://other.example/file",
            "https://user@objects.githubusercontent.com/a",
            "https://github.com/chukui2005/AgentMochi/releases/download/v1.0.0/other",
            "//objects.githubusercontent.com:8443/file",
            "file:///C:/image",
        ] {
            let mut hits = 0;
            assert_eq!(
                sprite_with(p, &cancel, |_, _| {
                    hits += 1;
                    empty(302, Some(target), None)
                }),
                Err(Problem::Location)
            );
            assert_eq!(hits, 1);
        }
        let mut hits = 0;
        assert_eq!(
            sprite_with(p, &cancel, |_, _| {
                hits += 1;
                empty(
                    307,
                    Some("https://objects.githubusercontent.com/loop"),
                    None,
                )
            }),
            Err(Problem::Location)
        );
        assert_eq!(hits, 4);
        for n in [p.info().bytes - 1, p.info().bytes + 1] {
            assert_eq!(
                sprite_with(p, &cancel, |_, _| empty(200, None, Some(n))),
                Err(Problem::Invalid)
            );
        }
        assert_eq!(
            sprite_with(p, &cancel, |_, _| empty(404, None, None)),
            Err(Problem::NotFound)
        );
        assert_eq!(
            sprite_with(p, &cancel, |_, _| empty(503, None, None)),
            Err(Problem::Network)
        );
        assert!(matches!(
            request::<()>(FEED, 10, 0, &cancel, |_, _| panic!()),
            Err(Issue::Network)
        ));
        assert_eq!(
            sprite_with::<()>(p, &AtomicBool::new(true), |_, _| panic!()),
            Err(Problem::Cancelled)
        );
    }
    #[test]
    fn only_github_release_locations_and_tls_are_accepted() {
        for url in [
            "https://example.org/file",
            "http://github.com/chukui2005/AgentMochi/releases.atom",
            "https://objects.githubusercontent.com.example.org/file",
            "https://injected@release-assets.githubusercontent.com/file",
            "https://github.com/elsewhere/releases.atom",
            "https://github.com:8443/chukui2005/AgentMochi/releases.atom",
            "file:///C:/Temp/release",
        ] {
            assert!(!location(&Url::parse(url).unwrap()));
        }
        for url in [
            FEED,
            "https://release-assets.githubusercontent.com/path?ticket=example",
            "https://github.com/chukui2005/AgentMochi/releases/download/v0.0.20/update.json",
        ] {
            assert!(location(&Url::parse(url).unwrap()))
        }
    }
    #[test]
    fn latest_release_must_be_public_stable_and_cannot_supply_asset_urls() {
        let feed = br#"{"tag_name":"v0.1.0","prerelease":false,"draft":false,"assets_url":"https://example.org"}"#;
        assert_eq!(latest(feed).unwrap(), "0.1.0");
        for bad in [
            r#"{"tag_name":"v9.0.1","draft":true,"prerelease":false}"#,
            r#"{"tag_name":"v0.2.0","draft":false,"prerelease":true}"#,
            r#"{"tag_name":"v1.0.0-rc","draft":false,"prerelease":false}"#,
            r#"{"tag_name":"v1.0.0/other","draft":false,"prerelease":false}"#,
            r#"{"tag_name":"v1.0.0"}"#,
        ] {
            assert!(latest(bad.as_bytes()).is_err());
        }
        assert!(!location(&Url::parse(&format!("{FEED}?other")).unwrap()));
        assert!(matches!(
            request(FEED, 100, 1, &AtomicBool::new(false), |_, _| empty(
                302,
                Some("https://release-assets.githubusercontent.com/other"),
                None
            )),
            Err(Issue::Location)
        ));
    }
}
