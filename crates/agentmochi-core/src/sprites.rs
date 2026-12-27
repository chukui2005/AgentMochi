//! Immutable asset identities shipped with the client. The network never supplies
//! a file name, provider binding, revision, expected size or verification key.
use crate::model::Provider;
use serde::{Deserialize, Serialize};

pub mod store;

pub const REVISION: &str = "v0.0.21";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Pack {
    Claude,
    ChatGpt,
    DeepSeek,
    Kimi,
    Grok,
    Gemini,
    Doubao,
    Qwen,
}

pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub provider: Option<Provider>,
    pub bytes: u64,
    pub sha256: &'static str,
}

impl Pack {
    pub const ALL: [Self; 8] = [
        Self::Claude,
        Self::ChatGpt,
        Self::DeepSeek,
        Self::Kimi,
        Self::Grok,
        Self::Gemini,
        Self::Doubao,
        Self::Qwen,
    ];

    pub const fn info(self) -> &'static Entry {
        match self {
            Self::Claude => &Entry {
                id: "claude_code",
                name: "Claude",
                provider: Some(Provider::ClaudeCode),
                bytes: 20_954_903,
                sha256: "79bdc473a30f6649aeb2dad46adbd98ad506b94be64378c1d2b0ad47318032b0",
            },
            Self::ChatGpt => &Entry {
                id: "codex",
                name: "ChatGPT",
                provider: Some(Provider::Codex),
                bytes: 23_357_213,
                sha256: "5035bde14d7041e5fe1244e7f67b08f424475b69b52edd90b416da13e8d9cbb4",
            },
            Self::DeepSeek => &Entry {
                id: "deepseek",
                name: "DeepSeek",
                provider: Some(Provider::Deepseek),
                bytes: 22_256_376,
                sha256: "d65c5a31e7b895ff19481e996abf8ffcf4ba4d7fdd6a4eb1d7b93cb29f62aa7e",
            },
            Self::Kimi => &Entry {
                id: "kimi",
                name: "Kimi",
                provider: Some(Provider::Kimi),
                bytes: 22_173_000,
                sha256: "c6c74d3adb1ca62db1177812e46bca493288818435a1ebf96c49757b95d22160",
            },
            Self::Grok => &Entry {
                id: "grok",
                name: "Grok",
                provider: Some(Provider::Cursor),
                bytes: 22_089_700,
                sha256: "7ec28c44d99b1e91fde6c4ccfc36b6358e828aaaa18cd1383156d22d3a06d16a",
            },
            Self::Gemini => &Entry {
                id: "gemini",
                name: "Gemini",
                provider: None,
                bytes: 18_323_507,
                sha256: "51f178da31c121e2456c6f329edc831c526b4b8f4358bb0244edc4b1f08374df",
            },
            Self::Doubao => &Entry {
                id: "doubao",
                name: "Doubao",
                provider: None,
                bytes: 18_459_347,
                sha256: "a4c37fbf8edac2f176cae82f828e734d123fce6cdca8eaadca0e309eed54f8a7",
            },
            Self::Qwen => &Entry {
                id: "qwen",
                name: "Qwen",
                provider: None,
                bytes: 20_729_126,
                sha256: "bc3747f3ebe3e479783cbf29c6c4ce44a2de9eda59a886f3ee8da1bf1510ecb1",
            },
        }
    }

    pub fn filename(self) -> String {
        format!("{}.pack", self.info().id)
    }

    pub fn for_provider(provider: Provider) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.info().provider == Some(provider))
    }

    pub fn name(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Qwen, false) => "千问",
            (Self::Doubao, false) => "豆包",
            _ => self.info().name,
        }
    }
}

/// Minimal, transient settings IPC. No identifiers, amounts or credentials.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub configured: bool,
    pub until: i64,
    pub monitored_until: i64,
    pub multiple: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Links(pub [Link; 8]);

impl Links {
    pub fn active(&self, p: Pack, now: i64) -> bool {
        let link = self.0[p as usize];
        link.configured
            && now < link.until
            && matches!(
                p,
                Pack::Claude | Pack::ChatGpt | Pack::DeepSeek | Pack::Kimi
            )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("Transfer failed")]
    Network,
    #[error("Unavailable package")]
    NotFound,
    #[error("Rejected location")]
    Location,
    #[error("Invalid package")]
    Invalid,
    #[error("Cannot access local files")]
    Storage,
    #[error("Insufficient disk space")]
    Space(u64),
    #[error("Storage busy")]
    Busy,
    #[error("Cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Problem>;

#[derive(Default)]
pub struct Transfer {
    pub cancel: std::sync::atomic::AtomicBool,
    pub received: std::sync::atomic::AtomicU64,
}

impl Transfer {
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            Err(Problem::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn storage(e: std::io::Error) -> Problem {
    match e.kind() {
        std::io::ErrorKind::StorageFull => Problem::Space(0),
        std::io::ErrorKind::WouldBlock => Problem::Busy,
        _ => Problem::Storage,
    }
}

impl Entry {
    /// Stream into a private temporary file (or a sink for existing files).
    pub fn copy_verified(
        &self,
        input: impl std::io::Read,
        mut out: impl std::io::Write,
        progress: &Transfer,
    ) -> Result<()> {
        use ring::digest;
        use std::io::Read;
        let mut input = input.take(self.bytes + 1);
        let mut hash = digest::Context::new(&digest::SHA256);
        let mut total = 0;
        let mut buf = [0; 32 * 1024];
        loop {
            progress.check()?;
            let chunk = input.read(&mut buf);
            progress.check()?;
            let len = chunk.map_err(|_| Problem::Network)?;
            if len == 0 {
                break;
            }
            total += len as u64;
            if total > self.bytes {
                return Err(Problem::Invalid);
            }
            hash.update(&buf[..len]);
            out.write_all(&buf[..len]).map_err(storage)?;
            progress
                .received
                .store(total, std::sync::atomic::Ordering::Relaxed);
        }
        let expected = crate::update::decode(self.sha256).map_err(|_| Problem::Invalid)?;
        if total != self.bytes || hash.finish().as_ref() != expected {
            return Err(Problem::Invalid);
        }
        progress.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn fixed_catalog_has_unique_safe_identities_and_five_bindings() {
        let mut files = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for p in Pack::ALL {
            let info = p.info();
            assert!(files.insert(p.filename()));
            assert!(info.id.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'));
            assert!(hashes.insert(info.sha256));
            assert_eq!(info.sha256.len(), 64);
            assert!(info.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
            assert!((1..=32 * 1024 * 1024).contains(&info.bytes));
        }
        assert_eq!(
            Pack::ALL.iter().map(|p| p.info().bytes).sum::<u64>(),
            168_343_172
        );
        assert_eq!(
            Provider::ALL.map(Pack::for_provider),
            [
                Some(Pack::Claude),
                Some(Pack::ChatGpt),
                Some(Pack::Grok),
                None,
                Some(Pack::DeepSeek),
                Some(Pack::Kimi),
                None,
                None,
                None
            ]
        );
        for p in [Pack::Gemini, Pack::Doubao, Pack::Qwen] {
            assert_eq!(p.info().provider, None);
        }
        assert!(serde_json::from_str::<Pack>(r#""../other""#).is_err());
    }
}
