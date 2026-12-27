//! GitHub's public feed is a hint. Only the embedded project key authenticates a release.
use agentmochi_core::update::{
    Artifact, CURRENT, Issue, MANIFEST_LIMIT, Release, Result, Signed, cancelled, version,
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

const FEED: &str = "https://github.com/chukui2005/AgentMochi/releases.atom";
const TAG: &str = "https://github.com/chukui2005/AgentMochi/releases/tag/v";
const ASSETS: &str = "https://github.com/chukui2005/AgentMochi/releases/download";
const MAX_FEED: u64 = 1_048_576;

fn location(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && match url.domain() {
            Some("github.com") => {
                url.as_str() == FEED || url.as_str().starts_with(&format!("{ASSETS}/v"))
            }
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
fn get(
    c: &Client,
    location_str: &str,
    limit: u64,
    timeout: u64,
    cancel: &AtomicBool,
) -> Result<Response> {
    let mut url = Url::parse(location_str).map_err(|_| Issue::Location)?;
    let start = std::time::Instant::now();
    for _ in 0..4 {
        cancelled(cancel)?;
        if !location(&url) {
            return Err(Issue::Location);
        }
        let left = Duration::from_secs(timeout)
            .checked_sub(start.elapsed())
            .ok_or(Issue::Network)?;
        let r = c
            .get(url.clone())
            .timeout(left)
            .send()
            .map_err(|_| Issue::Network)?;
        match r.status().as_u16() {
            200 => {
                if r.content_length().is_some_and(|n| n > limit) {
                    return Err(Issue::Package);
                }
                return Ok(r);
            }
            301 | 302 | 303 | 307 | 308 if location_str != FEED => {
                let target = r
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .ok_or(Issue::Location)?;
                url = url.join(target).map_err(|_| Issue::Location)?;
            }
            404 => return Err(Issue::NotFound),
            _ => return Err(Issue::Network),
        }
    }
    Err(Issue::Location)
}
fn small(c: &Client, url: &str, max: u64, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut r = get(c, url, max, 15, cancel)?.take(max + 1);
    let mut data = Vec::new();
    r.read_to_end(&mut data).map_err(|_| Issue::Network)?;
    if data.len() as u64 > max {
        return Err(Issue::Manifest);
    }
    cancelled(cancel)?;
    Ok(data)
}
fn latest(feed: &str) -> Result<String> {
    feed.split("<link ")
        .skip(1)
        .filter_map(|link| {
            let start = link.split_once('>')?.0;
            let url = start.split_once("href=\"")?.1.split('"').next()?;
            let text = url.strip_prefix(TAG)?;
            Some((version(text).ok()?, text))
        })
        .max_by_key(|item| item.0)
        .map(|(_, s)| s.to_owned())
        .ok_or(Issue::NotFound)
}
pub fn discover(cancel: &AtomicBool) -> Result<(String, Signed)> {
    let c = client()?;
    let data = small(&c, FEED, MAX_FEED, cancel)?;
    let tag = latest(std::str::from_utf8(&data).map_err(|_| Issue::Manifest)?)?;
    if version(&tag)? < version(CURRENT)? {
        return Err(Issue::Downgrade);
    }
    let base = format!("{ASSETS}/v{tag}");
    let payload = small(&c, &format!("{base}/update.json"), MANIFEST_LIMIT, cancel)?;
    let signature = small(&c, &format!("{base}/update.sig"), 64, cancel)?;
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
mod tests {
    use super::*;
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
    fn feed_is_numeric_and_cannot_supply_asset_urls() {
        let feed = format!(
            r#"<entry><link rel="alternate" href="{TAG}0.0.9"/><link href="{TAG}0.0.23"/><link href="{TAG}9.0.0/other"/><link href="{TAG}0.0.999-rc"/><link href="https://example.org/9.0.0"/></entry>"#
        );
        assert_eq!(latest(&feed).unwrap(), "0.0.23");
        assert_eq!(latest("<link href=\"untrusted\"/>"), Err(Issue::NotFound));
    }
}
