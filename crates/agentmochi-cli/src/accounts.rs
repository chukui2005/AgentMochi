//! 账号添加、标签、启停、默认摘要账号与删除。
//!
//! 所有操作只修改麻薯的本地配置和缓存，不读写第三方工具配置、登录状态或计费账号。
//! 删除先确认范围，再清理该账号的凭据、历史、授权、调度与缓存；账号 ID 永不复用。

use agentmochi_core::{
    accounts::{AccountError, AccountIdStore, MAX_ACCOUNTS, parse_provider, validate_alias},
    config::{Config, ConfigError, ConfigStore},
    model::{Account, Provider},
    settings::SettingsStore,
};
use serde::Serialize;
use std::path::Path;

use crate::{
    cache::{self, provider_segment},
    claude, coordination, monitor,
    settings::history_store,
};

#[derive(Debug)]
pub enum AccountCommandError {
    Usage(&'static str),
    Config(ConfigError),
    Account(AccountError),
    NotFound,
    Disabled,
    WrongProvider,
    Io,
    Cancelled,
    ConfigChanged,
}

impl std::fmt::Display for AccountCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message) => write!(f, "{message}"),
            Self::Config(error) => write!(f, "{error}"),
            Self::Account(error) => write!(f, "{error}"),
            Self::NotFound => write!(f, "找不到该账号"),
            Self::Disabled => write!(f, "账号未启用，不能设为默认摘要账号"),
            Self::WrongProvider => write!(f, "该账号不属于指定服务"),
            Self::Io => write!(f, "无法访问本地账号数据"),
            Self::Cancelled => write!(f, "已取消，未修改任何数据"),
            Self::ConfigChanged => write!(f, "配置在确认期间发生变化，未执行操作"),
        }
    }
}

impl std::error::Error for AccountCommandError {}

impl From<ConfigError> for AccountCommandError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<AccountError> for AccountCommandError {
    fn from(error: AccountError) -> Self {
        Self::Account(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeleteReport {
    pub account_id: u64,
    pub provider: Provider,
    pub history_deleted: usize,
    pub credential_removed: bool,
    pub monitor_revoked: bool,
    pub default_view_cleared: bool,
}

fn load_or_init_config(store: &ConfigStore) -> Result<Config, AccountCommandError> {
    match store.load() {
        Ok(config) => Ok(config),
        Err(ConfigError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            store.init()?;
            Ok(store.load()?)
        }
        Err(error) => Err(error.into()),
    }
}

fn ensure_account(config: &Config, id: u64) -> Result<Account, AccountCommandError> {
    config
        .accounts
        .iter()
        .find(|account| account.id == id)
        .cloned()
        .ok_or(AccountCommandError::NotFound)
}

pub fn add(
    root: &Path,
    store: &ConfigStore,
    provider: Provider,
    alias: &str,
    enabled: bool,
) -> Result<Account, AccountCommandError> {
    prepare_account(root, store, provider, alias, enabled).and_then(|account| {
        store.update(|config| config.accounts.push(account.clone()))?;
        Ok(account)
    })
}

fn prepare_account(
    root: &Path,
    store: &ConfigStore,
    provider: Provider,
    alias: &str,
    enabled: bool,
) -> Result<Account, AccountCommandError> {
    if !validate_alias(alias) {
        return Err(AccountCommandError::Account(AccountError::Alias));
    }
    let config = load_or_init_config(store)?;
    if config.accounts.len() >= MAX_ACCOUNTS {
        return Err(AccountCommandError::Usage("账号数量已达上限"));
    }
    let id = AccountIdStore::new(root).allocate(config.accounts.iter().map(|a| a.id))?;
    let account = Account {
        id,
        provider,
        alias: alias.to_owned(),
        enabled,
    };
    Ok(account)
}

// Publish the enabled row only after DPAPI succeeds. The ID is never reused.
pub(crate) fn add_from_panel(
    root: &Path,
    provider: Provider,
    alias: &str,
    mut key: zeroize::Zeroizing<String>,
) -> Result<Account, AccountCommandError> {
    let needs_key = crate::query::key_plan(provider).is_some();
    if (needs_key && !agentmochi_core::accounts::valid_api_key(key.as_bytes()))
        || (!needs_key && !key.is_empty())
    {
        return Err(AccountCommandError::Usage("密钥输入无效"));
    }
    let store = ConfigStore::new(root);
    let account = prepare_account(root, &store, provider, alias, true)?;
    if needs_key {
        let cred =
            agentmochi_core::credentials::AuthorizedCredential::request(root, &account, |_| true)
                .map_err(|_| AccountCommandError::Io)?;
        cred.save(|| Ok(std::mem::take(&mut *key)))
            .map_err(|_| AccountCommandError::Io)?;
    }
    if let Err(e) = store.update(|c| c.accounts.push(account.clone())) {
        if needs_key {
            let _ = std::fs::remove_file(
                root.join("credentials")
                    .join(format!("{}.dpapi", account.id)),
            );
        }
        return Err(e.into());
    }
    Ok(account)
}

pub fn rename(store: &ConfigStore, id: u64, alias: &str) -> Result<Account, AccountCommandError> {
    if !validate_alias(alias) {
        return Err(AccountCommandError::Account(AccountError::Alias));
    }
    let config = store.load()?;
    let account = ensure_account(&config, id)?;
    let mut updated = account.clone();
    updated.alias = alias.to_owned();
    store.update(|config| {
        if let Some(slot) = config.accounts.iter_mut().find(|a| a.id == id) {
            *slot = updated.clone();
        }
    })?;
    Ok(updated)
}

/// 启用只恢复本地配置；不会自动恢复后台监控授权。禁用会撤销后台监控授权。
pub fn set_enabled(
    root: &Path,
    store: &ConfigStore,
    id: u64,
    enabled: bool,
) -> Result<String, AccountCommandError> {
    let config = store.load()?;
    let account = ensure_account(&config, id)?;
    if enabled {
        store.update(|config| {
            if let Some(slot) = config.accounts.iter_mut().find(|a| a.id == id) {
                slot.enabled = true;
            }
        })?;
        return Ok(format!(
            "账号 #{}（{}）已启用；后台采集仍需显式运行 monitor enable {} 授权",
            id, account.alias, id
        ));
    }
    // 先更新配置，让任何在途请求在提交前发现配置变化并丢弃结果。
    store.update(|config| {
        if let Some(slot) = config.accounts.iter_mut().find(|a| a.id == id) {
            slot.enabled = false;
        }
    })?;
    let revoked = monitor::disable(root, store, id).is_ok();
    coordination::remove_marker(root, account.provider, id);
    let keep_log = store
        .load()
        .map(|config| {
            config
                .accounts
                .iter()
                .any(|candidate| candidate.enabled && candidate.provider == account.provider)
        })
        .unwrap_or(false);
    crate::activity::clear_account(root, account.provider, id, keep_log);
    Ok(format!(
        "账号 #{}（{}）已禁用，{}；后续不会发起新请求或提醒",
        id,
        account.alias,
        if revoked {
            "后台监控授权已撤销"
        } else {
            "未启用后台监控"
        }
    ))
}

/// 切换查看账号：只改变麻薯的摘要与默认查看对象。
pub fn set_default(
    root: &Path,
    store: &ConfigStore,
    provider: Provider,
    account_id: u64,
) -> Result<String, AccountCommandError> {
    let config = store.load()?;
    let account = ensure_account(&config, account_id)?;
    if account.provider != provider {
        return Err(AccountCommandError::WrongProvider);
    }
    if !account.enabled {
        return Err(AccountCommandError::Disabled);
    }
    SettingsStore::new(root)
        .update(|settings| {
            settings.set_default_account(provider, account_id);
        })
        .map_err(|_| AccountCommandError::Io)?;
    Ok(format!(
        "已切换查看账号为 #{}（{}）：仅改变麻薯的摘要与默认查看对象，不改变第三方登录、配置或计费账号。",
        account_id, account.alias
    ))
}

pub fn delete_prompt(account: &Account) -> String {
    format!(
        "删除账号 #{}（{}，{}）将清除麻薯保存的对应本地配置、DPAPI 凭据、历史与诊断、后台监控授权、调度、协调标记、额度缓存、Claude 样本及默认摘要绑定。其他账号和第三方工具登录、配置、计费账号不受影响。账号 ID 不会复用。",
        account.id,
        account.alias,
        provider_segment(account.provider)
    )
}

pub fn delete(
    root: &Path,
    store: &ConfigStore,
    id: u64,
    confirm: &dyn Fn(&Account, &str) -> bool,
    now_unix: i64,
) -> Result<DeleteReport, AccountCommandError> {
    let config = store.load()?;
    let account = ensure_account(&config, id)?;
    let prompt = delete_prompt(&account);
    if !confirm(&account, &prompt) {
        return Err(AccountCommandError::Cancelled);
    }
    if store.load()? != config {
        return Err(AccountCommandError::ConfigChanged);
    }
    if account.provider == Provider::Codex {
        coordination::preserve_codex_limit_before_delete(root, id, now_unix)
            .map_err(|_| AccountCommandError::Io)?;
    }
    let monitor_revoked = match monitor::disable(root, store, id) {
        Ok(message) => message.contains("已撤销"),
        Err(monitor::MonitorError::CorruptAuth) => return Err(AccountCommandError::Io),
        Err(_) => false,
    };
    // 持有监控锁，避免在途查询在删除过程中提交。
    let _guard = coordination::lock_monitor(root).map_err(|_| AccountCommandError::Io)?;
    if store.load()? != config {
        return Err(AccountCommandError::ConfigChanged);
    }
    let history_deleted = history_store(root)
        .clear_account(account.provider, id)
        .map_err(|_| AccountCommandError::Io)?;
    cache::remove_account_cache(root, account.provider, id).map_err(|_| AccountCommandError::Io)?;
    claude::remove_claude_sample(root, id).map_err(|_| AccountCommandError::Io)?;
    coordination::remove_marker(root, account.provider, id);
    coordination::remove_schedule(root, account.provider, id);
    agentmochi_core::subscriptions::forget(root, id).map_err(|_| AccountCommandError::Io)?;
    let credential = root.join("credentials").join(format!("{id}.dpapi"));
    let credential_removed = match std::fs::remove_file(&credential) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err(AccountCommandError::Io),
    };
    agentmochi_core::alerts::AlertStore::new(root)
        .remove_account(account.provider, id)
        .map_err(|_| AccountCommandError::Io)?;
    store.update(|config| config.accounts.retain(|a| a.id != id))?;
    let keep_log = store
        .load()
        .map(|config| {
            config
                .accounts
                .iter()
                .any(|candidate| candidate.enabled && candidate.provider == account.provider)
        })
        .unwrap_or(false);
    crate::activity::clear_account(root, account.provider, id, keep_log);
    let settings_store = SettingsStore::new(root);
    let default_view_cleared = match settings_store.load() {
        Ok(mut settings) if settings.default_account(account.provider) == Some(id) => {
            settings.remove_default_account(account.provider, id);
            settings_store
                .save(&settings)
                .map_err(|_| AccountCommandError::Io)?;
            true
        }
        _ => false,
    };
    Ok(DeleteReport {
        account_id: id,
        provider: account.provider,
        history_deleted,
        credential_removed,
        monitor_revoked,
        default_view_cleared,
    })
}

pub fn clear_history_prompt(account: &Account) -> String {
    format!(
        "清空账号 #{}（{}，{}）的全部历史样本与诊断记录？账号本身、凭据、后台授权、缓存和第三方配置不受影响。",
        account.id,
        account.alias,
        provider_segment(account.provider)
    )
}

pub fn clear_history(
    root: &Path,
    store: &ConfigStore,
    id: u64,
    confirm: &dyn Fn(&Account, &str) -> bool,
) -> Result<usize, AccountCommandError> {
    let config = store.load()?;
    let account = ensure_account(&config, id)?;
    let prompt = clear_history_prompt(&account);
    if !confirm(&account, &prompt) {
        return Err(AccountCommandError::Cancelled);
    }
    if store.load()? != config {
        return Err(AccountCommandError::ConfigChanged);
    }
    history_store(root)
        .clear_account(account.provider, id)
        .map_err(|_| AccountCommandError::Io)
}

pub fn list_text(store: &ConfigStore, root: &Path) -> Result<String, AccountCommandError> {
    let config = store.load()?;
    let defaults = SettingsStore::new(root).load_or_default();
    if config.accounts.is_empty() {
        return Ok("没有账号".to_owned());
    }
    let mut accounts: Vec<&Account> = config.accounts.iter().collect();
    accounts.sort_by_key(|account| account.id);
    let lines = accounts
        .into_iter()
        .map(|account| {
            let default = defaults.default_account(account.provider) == Some(account.id);
            format!(
                "#{} provider={} alias={} enabled={}{}",
                account.id,
                provider_segment(account.provider),
                account.alias,
                if account.enabled { "yes" } else { "no" },
                if default { " default_summary=yes" } else { "" }
            )
        })
        .collect::<Vec<_>>();
    Ok(lines.join("\n"))
}

pub fn parse_account_provider(raw: &str) -> Result<Provider, AccountCommandError> {
    parse_provider(raw).ok_or(AccountCommandError::Usage(
        "未知服务名；运行 agentmochi providers 查看可用名称",
    ))
}

#[cfg(test)]
mod onboarding_tests {
    use super::*;
    #[test]
    fn panel_never_enables_monitoring_or_stores_plaintext() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let key = "synthetic-example-only";
        for p in Provider::ALL {
            let needs = crate::query::key_plan(p).is_some();
            let input = if needs { key } else { "" };
            assert!(
                add_from_panel(
                    root,
                    p,
                    "invalid",
                    if needs { "" } else { key }.to_string().into()
                )
                .is_err()
            );
            let a = add_from_panel(
                root,
                p,
                agentmochi_core::accounts::provider_key(p),
                input.to_string().into(),
            )
            .unwrap();
            assert!(a.enabled);
            assert!(!coordination::auth_path(root).exists());
            let path = root.join("credentials").join(format!("{}.dpapi", a.id));
            assert_eq!(path.exists(), needs);
            if needs {
                let cred =
                    agentmochi_core::credentials::AuthorizedCredential::request(root, &a, |_| true)
                        .unwrap();
                cred.with_secret(|v| assert_eq!(v, key.as_bytes())).unwrap();
            }
        }
        assert!(
            !std::fs::read_to_string(root.join("config.json"))
                .unwrap()
                .contains(key)
        );
        assert_eq!(ConfigStore::new(root).load().unwrap().accounts.len(), 9);
    }
    #[test]
    fn credential_failure_does_not_publish_incomplete_row() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("credentials"), "blocked").unwrap();
        assert!(
            add_from_panel(
                root,
                Provider::Deepseek,
                "test",
                String::from("example").into()
            )
            .is_err()
        );
        assert!(ConfigStore::new(root).load().unwrap().accounts.is_empty());
    }
}
