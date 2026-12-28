//! 多账号标识分配与输入校验。
//!
//! 账号 ID 在本地单调递增且永不复用；删除账号后再次添加会得到新 ID，避免把旧凭据、
//! 历史或缓存绑定到新账号。这里只保存已分配的最大 ID，不保存密钥或别名。

use crate::config::atomic_write;
use crate::model::Provider;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const ACCOUNT_IDS_FILE_NAME: &str = "account_ids.json";
pub const ACCOUNT_IDS_SCHEMA_VERSION: u32 = 1;
pub const MAX_ACCOUNT_ID: u64 = i64::MAX as u64;
pub const MAX_ALIAS_CHARS: usize = 64;
/// A generous upper bound for individual API keys. Reject invalid header
/// bytes before replacing a working credential, including through the CLI.
pub const MAX_API_KEY_BYTES: usize = 16 * 1024;
pub fn valid_api_key(key: &[u8]) -> bool {
    (1..=MAX_API_KEY_BYTES).contains(&key.len()) && key.iter().all(u8::is_ascii_graphic)
}
pub const MAX_ACCOUNTS: usize = 128;
const MAX_ACCOUNT_IDS_BYTES: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("无法访问本地账号标识文件")]
    Io(#[from] io::Error),
    #[error("账号标识文件损坏，未覆盖")]
    Corrupt,
    #[error("账号标识已用尽")]
    Exhausted,
    #[error("账号别名无效：需要 1–64 个非控制字符")]
    Alias,
    #[error("未知服务名；运行 agentmochi providers 查看可用名称")]
    UnknownProvider,
    #[error("找不到该账号")]
    NotFound,
    #[error("配置写入失败，未更改账号")]
    Config,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountIdsFile {
    schema_version: u32,
    last_issued: u64,
}

/// 分配新的账号 ID。先检查现有配置中的最大 ID，再与持久计数器取较大值。
pub struct AccountIdStore {
    root: PathBuf,
}

impl AccountIdStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(ACCOUNT_IDS_FILE_NAME)
    }

    fn lock(&self) -> io::Result<fs::File> {
        fs::create_dir_all(&self.root)?;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("account_ids.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn load_last(&self) -> Result<u64, AccountError> {
        let file = match fs::File::open(self.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(AccountError::Io(error)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_ACCOUNT_IDS_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_ACCOUNT_IDS_BYTES {
            return Err(AccountError::Corrupt);
        }
        let stored: AccountIdsFile =
            serde_json::from_slice(&bytes).map_err(|_| AccountError::Corrupt)?;
        if stored.schema_version != ACCOUNT_IDS_SCHEMA_VERSION
            || stored.last_issued > MAX_ACCOUNT_ID
        {
            return Err(AccountError::Corrupt);
        }
        Ok(stored.last_issued)
    }

    /// 分配下一个 ID。`existing` 为当前配置里全部账号 ID。
    pub fn allocate(&self, existing: impl IntoIterator<Item = u64>) -> Result<u64, AccountError> {
        let _lock = self.lock()?;
        let last = self.load_last()?;
        let max_existing = existing.into_iter().max().unwrap_or(0);
        let base = last.max(max_existing);
        if base >= MAX_ACCOUNT_ID {
            return Err(AccountError::Exhausted);
        }
        let next = base + 1;
        let stored = AccountIdsFile {
            schema_version: ACCOUNT_IDS_SCHEMA_VERSION,
            last_issued: next,
        };
        let bytes = serde_json::to_vec_pretty(&stored).map_err(|_| AccountError::Corrupt)?;
        atomic_write(&self.path(), &bytes)?;
        Ok(next)
    }

    /// 记录当前配置中已经存在的最大 ID，避免外部手工编辑配置后重新分配。
    pub fn observe_existing(
        &self,
        existing: impl IntoIterator<Item = u64>,
    ) -> Result<(), AccountError> {
        let _lock = self.lock()?;
        let last = self.load_last()?;
        let max_existing = existing.into_iter().max().unwrap_or(0);
        if max_existing <= last {
            return Ok(());
        }
        let stored = AccountIdsFile {
            schema_version: ACCOUNT_IDS_SCHEMA_VERSION,
            last_issued: max_existing,
        };
        let bytes = serde_json::to_vec_pretty(&stored).map_err(|_| AccountError::Corrupt)?;
        atomic_write(&self.path(), &bytes)?;
        Ok(())
    }
}

pub fn validate_alias(alias: &str) -> bool {
    let trimmed = alias.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_ALIAS_CHARS
        && !alias.chars().any(char::is_control)
        && trimmed == alias
}

pub fn parse_provider(raw: &str) -> Option<Provider> {
    [
        Provider::ClaudeCode,
        Provider::Codex,
        Provider::Cursor,
        Provider::GithubCopilot,
        Provider::Deepseek,
        Provider::Kimi,
        Provider::Glm,
        Provider::Siliconflow,
        Provider::Openrouter,
    ]
    .into_iter()
    .find(|provider| provider_key(*provider) == raw.trim())
}

pub fn provider_key(provider: Provider) -> &'static str {
    match provider {
        Provider::ClaudeCode => "claude_code",
        Provider::Codex => "codex",
        Provider::Cursor => "cursor",
        Provider::GithubCopilot => "github_copilot",
        Provider::Deepseek => "deepseek",
        Provider::Kimi => "kimi",
        Provider::Glm => "glm",
        Provider::Siliconflow => "siliconflow",
        Provider::Openrouter => "openrouter",
    }
}

/// 供测试与文档展示的固定本地路径清理辅助。
pub fn remove_file_if_exists(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_monotonic_and_never_reused_after_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AccountIdStore::new(tmp.path());
        let first = store.allocate([7, 2]).unwrap();
        assert_eq!(first, 8);
        // 删除全部账号后计数器仍保留。
        let second = store.allocate([]).unwrap();
        assert_eq!(second, 9);
        assert_eq!(store.allocate([100]).unwrap(), 101);
        assert_eq!(store.allocate([]).unwrap(), 102);
    }

    #[test]
    fn corrupt_id_file_is_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AccountIdStore::new(tmp.path());
        fs::write(
            store.path(),
            b"{\"schema_version\":1,\"last_issued\":\"bad\"}",
        )
        .unwrap();
        assert!(matches!(store.allocate([]), Err(AccountError::Corrupt)));
        assert_eq!(
            fs::read_to_string(store.path()).unwrap(),
            "{\"schema_version\":1,\"last_issued\":\"bad\"}"
        );
    }

    #[test]
    fn aliases_and_provider_names_are_strict() {
        assert!(validate_alias("个人"));
        assert!(validate_alias("Work 1"));
        assert!(!validate_alias(""));
        assert!(!validate_alias("  padded"));
        assert!(!validate_alias("bad\nname"));
        assert!(!validate_alias(&"长".repeat(MAX_ALIAS_CHARS + 1)));
        assert_eq!(
            parse_provider("github_copilot"),
            Some(Provider::GithubCopilot)
        );
        assert_eq!(parse_provider("deepseek"), Some(Provider::Deepseek));
        assert_eq!(parse_provider("DeepSeek"), None);
    }
}
