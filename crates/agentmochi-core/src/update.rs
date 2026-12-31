//! Only signed metadata can authorize a particular version, size and hash.
//! This module never connects to the network or starts an executable.
use ring::{digest, signature};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
mod state;
pub use state::{
    Download, Info, Job, Policy, automatic_due, check, download_lock, initialize_managed, load,
    query_release_tag, selected, set_automatic,
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const MANIFEST_LIMIT: u64 = 4096;
const PIN: &str = include_str!("../../../packaging/update-key.pub");

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum Issue {
    #[error("Update service unavailable")]
    Network,
    #[error("GitHub rate limit reached. Try again later.")]
    RateLimited(Option<i64>),
    #[error("GitHub API rate limit reached. Release fallback unavailable.")]
    FallbackUnavailable(Option<i64>),
    #[error("GitHub denied access")]
    Forbidden,
    #[error("Could not open download folder")]
    Folder,
    #[error("Installer not ready. The current app is still running.")]
    Installer,
    #[error("No signed release found")]
    NotFound,
    #[error("Untrusted update location")]
    Location,
    #[error("Invalid update signature")]
    Signature,
    #[error("Invalid manifest or release version")]
    Manifest,
    #[error("Older update rejected")]
    Downgrade,
    #[error("Package failed size or digest verification")]
    Package,
    #[error("Update file inaccessible")]
    Storage,
    #[error("Update already in progress")]
    Busy,
    #[error("Update cancelled")]
    Cancelled,
}
fn latest_retry_deadline(now: i64) -> i64 {
    now.saturating_add(crate::scheduler::MAX_RATE_LIMIT_SECONDS)
}

/// Only a positive, bounded server delay may defer an update request.
pub fn valid_retry_deadline(at: i64, now: i64) -> bool {
    at > now && at <= latest_retry_deadline(now)
}

impl Issue {
    pub fn retry_at(self, now: i64) -> Option<i64> {
        match self {
            Self::RateLimited(at) | Self::FallbackUnavailable(at) => {
                at.filter(|&t| t <= latest_retry_deadline(now))
            }
            _ => None,
        }
    }

    pub fn wait_until(self, now: i64) -> Option<i64> {
        self.retry_at(now).filter(|&at| at > now)
    }

    pub fn label(self, en: bool) -> &'static str {
        let (zh, eng) = match self {
            Self::Network => ("无法连接 GitHub，稍后再试。", "Could not reach GitHub."),
            Self::RateLimited(_) => (
                "GitHub 已限流，请稍后重试。",
                "GitHub rate limit reached. Try again later.",
            ),
            Self::FallbackUnavailable(_) => (
                "GitHub 已限流，备用通道暂不可用。请稍后重试。",
                "GitHub is rate limiting requests. The backup check failed. Try again later.",
            ),
            Self::Forbidden => (
                "GitHub 拒绝访问，请检查网络权限。",
                "GitHub denied access. Check network permissions.",
            ),
            Self::Folder => (
                "无法打开下载目录，请重试。",
                "Cannot open the download folder. Try again.",
            ),
            Self::Installer => (
                "安装器未就绪，当前版本仍在运行。",
                "Installer not ready. The current app is still running.",
            ),
            Self::NotFound => ("未找到可验证的版本。", "No signed release found."),
            Self::Location => ("下载来源不受信任，已停止。", "Untrusted download location."),
            Self::Signature => ("更新签名无效，已停止。", "Invalid update signature."),
            Self::Manifest => ("更新清单无效。", "Invalid update manifest."),
            Self::Downgrade => (
                "检测到过旧的更新清单，已停止。",
                "Outdated manifest rejected.",
            ),
            Self::Package => (
                "文件大小或校验值不匹配，已停止。",
                "File size or digest mismatch.",
            ),
            Self::Storage => (
                "无法读写本机更新文件。",
                "Cannot access local update files.",
            ),
            Self::Busy => ("已有检查正在进行。", "An update check is already running."),
            Self::Cancelled => (
                "已取消，现有版本保持不变。",
                "Cancelled. Current version unchanged.",
            ),
        };
        if en { eng } else { zh }
    }
}
pub type Result<T> = std::result::Result<T, Issue>;

pub fn version(text: &str) -> Result<[u32; 3]> {
    let mut parts = text.split('.');
    let mut value = [0; 3];
    for n in &mut value {
        let part = parts.next().ok_or(Issue::Manifest)?;
        if part.is_empty()
            || part.len() > 6
            || !part.bytes().all(|c| c.is_ascii_digit())
            || part.len() > 1 && part.starts_with('0')
        {
            return Err(Issue::Manifest);
        }
        *n = part.parse().map_err(|_| Issue::Manifest)?;
    }
    if parts.next().is_some() {
        return Err(Issue::Manifest);
    }
    Ok(value)
}
pub(crate) fn decode(text: &str) -> Result<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Issue::Manifest);
    }
    let mut hash = [0; 32];
    for (pos, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * pos..2 * pos + 2], 16).map_err(|_| Issue::Manifest)?;
    }
    Ok(hash)
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum Artifact {
    Installer,
    Portable,
}
impl Artifact {
    pub const BOTH: [Self; 2] = [Self::Installer, Self::Portable];
    pub fn name(self, v: &str) -> Result<String> {
        version(v)?;
        let suffix = match self {
            Self::Installer => "-setup.exe",
            Self::Portable => ".zip",
        };
        Ok(format!("AgentMochi-v{v}-windows-x64{suffix}"))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    size: u64,
    sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    version: String,
    channel: String,
    platform: String,
    installer: Item,
    portable: Item,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    payload: String,
    signature: Vec<u8>,
}
impl Signed {
    pub fn new(raw: Vec<u8>, sig: Vec<u8>) -> Result<Self> {
        if raw.is_empty() || raw.len() as u64 > MANIFEST_LIMIT || sig.len() != 64 {
            return Err(Issue::Signature);
        }
        Ok(Self {
            payload: String::from_utf8(raw).map_err(|_| Issue::Manifest)?,
            signature: sig,
        })
    }
    fn authenticated_with(&self, public: &[u8]) -> Result<Manifest> {
        if self.payload.len() as u64 > MANIFEST_LIMIT {
            return Err(Issue::Manifest);
        }
        signature::UnparsedPublicKey::new(&signature::ED25519, public)
            .verify(self.payload.as_bytes(), &self.signature)
            .map_err(|_| Issue::Signature)?;
        let data: Manifest = serde_json::from_str(&self.payload).map_err(|_| Issue::Manifest)?;
        version(&data.version)?;
        if data.schema != 1 || data.platform != "windows-x64" {
            return Err(Issue::Manifest);
        }
        for item in [&data.installer, &data.portable] {
            decode(&item.sha256)?;
            if !(100_000..=64_000_000).contains(&item.size) {
                return Err(Issue::Manifest);
            }
        }
        Ok(data)
    }
    fn verified_with(&self, public: &[u8]) -> Result<Release> {
        Release::from_manifest(self.authenticated_with(public)?)
    }
    fn cached_with(&self, public: &[u8]) -> Result<Option<Release>> {
        let data = self.authenticated_with(public)?;
        // A Beta can have just downloaded this very build. Its valid compatibility
        // signature must neither grant a stable download nor disable future checks.
        if data.channel == "development" {
            return Ok(None);
        }
        Release::from_manifest(data).map(Some)
    }
    pub fn verified(&self) -> Result<Release> {
        self.verified_with(&decode(PIN.trim())?)
    }
}
/// Only produced by signature verification. Asset names are derived locally.
#[derive(Debug)]
pub struct Release(Manifest);
impl Release {
    fn from_manifest(data: Manifest) -> Result<Self> {
        let channel = if version(&data.version)? < [0, 1, 0] {
            "development"
        } else {
            "stable"
        };
        if data.channel != channel {
            return Err(Issue::Manifest);
        }
        Ok(Self(data))
    }
    pub fn version(&self) -> &str {
        &self.0.version
    }
    pub fn accepts(&self, requested: &str, floor: &str) -> Result<()> {
        if self.version() != requested {
            return Err(Issue::Manifest);
        }
        if version(requested)? < version(floor)? {
            return Err(Issue::Downgrade);
        }
        Ok(())
    }
    fn item(&self, kind: Artifact) -> &Item {
        match kind {
            Artifact::Installer => &self.0.installer,
            Artifact::Portable => &self.0.portable,
        }
    }
    pub fn size(&self, kind: Artifact) -> u64 {
        self.item(kind).size
    }
    pub fn name(&self, kind: Artifact) -> Result<String> {
        kind.name(self.version())
    }
    fn transfer(
        &self,
        kind: Artifact,
        mut input: impl Read,
        mut output: impl Write,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let item = self.item(kind);
        let mut hash = digest::Context::new(&digest::SHA256);
        let mut buffer = [0; 32 * 1024];
        let mut count = 0u64;
        loop {
            cancelled(cancel)?;
            let n = input.read(&mut buffer).map_err(|_| Issue::Network)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > item.size {
                return Err(Issue::Package);
            }
            hash.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(|_| Issue::Storage)?;
        }
        if count != item.size || hash.finish().as_ref() != decode(&item.sha256)? {
            return Err(Issue::Package);
        }
        cancelled(cancel)
    }
    pub fn verify_file(&self, kind: Artifact, file: &Path, cancel: &AtomicBool) -> Result<()> {
        let info = file.symlink_metadata().map_err(|_| Issue::Storage)?;
        if !info.is_file() || info.len() != self.size(kind) {
            return Err(Issue::Package);
        }
        let input = fs::File::open(file).map_err(|_| Issue::Storage)?;
        self.transfer(kind, input, io::sink(), cancel)
    }
    /// Restore only a newer installer derived from this verified manifest.
    /// A cached path, a previous UI flag or a ZIP is never evidence of readiness.
    pub fn cached_installer(&self, dir: &Path, cancel: &AtomicBool) -> Result<Option<Download>> {
        cancelled(cancel)?;
        if version(self.version())? <= version(CURRENT)? {
            return Ok(None);
        }
        let kind = Artifact::Installer;
        let path = dir.join(self.name(kind)?);
        if !path.try_exists().map_err(|_| Issue::Storage)? {
            return Ok(None);
        }
        self.verify_file(kind, &path, cancel)?;
        Ok(Some(Download { path, kind }))
    }
    pub fn stage(
        &self,
        dir: &Path,
        kind: Artifact,
        input: impl Read,
        cancel: &AtomicBool,
    ) -> Result<PathBuf> {
        cancelled(cancel)?;
        fs::create_dir_all(dir).map_err(|_| Issue::Storage)?;
        let path = dir.join(self.name(kind)?);
        if path.try_exists().map_err(|_| Issue::Storage)? {
            self.verify_file(kind, &path, cancel)?;
            return Ok(path);
        }
        let mut tmp = tempfile::Builder::new()
            .prefix("mochi-")
            .suffix(".part")
            .tempfile_in(dir)
            .map_err(|_| Issue::Storage)?;
        self.transfer(kind, input, tmp.as_file_mut(), cancel)?;
        tmp.as_file_mut().sync_all().map_err(|_| Issue::Storage)?;
        cancelled(cancel)?;
        tmp.persist_noclobber(&path).map_err(|_| Issue::Storage)?;
        Ok(path)
    }
}
pub fn cancelled(flag: &AtomicBool) -> Result<()> {
    if flag.load(Ordering::Acquire) {
        Err(Issue::Cancelled)
    } else {
        Ok(())
    }
}
fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| Issue::Storage)?;
    if bytes.len() as u64 > limit {
        return Err(Issue::Manifest);
    }
    Ok(bytes)
}
/// Explicit offline verification. No download or execution.
pub fn verify_directory(dir: &Path) -> Result<String> {
    let has_stable = |file: &str| dir.join(file).try_exists().map_err(|_| Issue::Storage);
    let stable = has_stable("stable.json")? || has_stable("stable.sig")?;
    let stem = if stable { "stable" } else { "update" };
    let package = Signed::new(
        read_small(&dir.join(format!("{stem}.json")), MANIFEST_LIMIT)?,
        read_small(&dir.join(format!("{stem}.sig")), 64)?,
    )?
    .verified()?;
    if stable != (package.0.channel == "stable") {
        return Err(Issue::Manifest);
    }
    for kind in Artifact::BOTH {
        package.verify_file(
            kind,
            &dir.join(package.name(kind)?),
            &AtomicBool::new(false),
        )?;
    }
    Ok(package.version().to_owned())
}
#[cfg(test)]
mod tests;
