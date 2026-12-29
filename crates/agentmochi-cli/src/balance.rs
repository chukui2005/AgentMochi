//! 单账号余额命令：先验证启用与范围，确认后才解密凭据并发起一次请求。

use agentmochi_adapters::{
    BalanceError, BalanceMetric, BalanceReport, Scope, Transport,
    endpoint::{BalanceTarget, endpoint, provider_label, scope_label},
    fetch_balance,
};
use agentmochi_core::{
    config::{ConfigError, ConfigStore},
    credentials::{AuthorizedCredential, CredentialError},
    model::{Account, Provider},
};
use serde::Serialize;
use std::{error::Error, fmt, path::Path};

/// 命令错误。只包含固定类别与本机安全文本，不携带上游响应。
#[derive(Debug)]
pub enum BalanceCommandError {
    Config(ConfigError),
    AccountNotFound,
    Disabled,
    UnsupportedProvider,
    AccountFlagUnsupported,
    Credential(CredentialError),
    Query(BalanceError),
    Output,
}

impl fmt::Display for BalanceCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::AccountNotFound => write!(f, "找不到该账号"),
            Self::Disabled => write!(f, "账号未启用，未读取凭据，未发起请求"),
            Self::UnsupportedProvider => {
                write!(f, "该服务暂不支持余额查询，未读取凭据，未发起请求")
            }
            Self::AccountFlagUnsupported => {
                write!(
                    f,
                    "该服务只有账户余额，不需要 --account；未读取凭据，未发起请求"
                )
            }
            Self::Credential(error) => write!(f, "{error}"),
            Self::Query(error) => write!(f, "余额查询失败：{error}"),
            Self::Output => write!(f, "无法生成输出"),
        }
    }
}

impl Error for BalanceCommandError {}

/// 命令行输出。只包含已知币种、已知字段与本机账号标签。
#[derive(Debug, Serialize)]
pub struct BalanceOutput {
    pub schema_version: u32,
    pub provider: Provider,
    pub account_id: u64,
    pub alias: String,
    pub scope: Scope,
    pub status: &'static str,
    pub metrics: Vec<BalanceMetric>,
}

impl BalanceOutput {
    pub fn new(account: &Account, report: BalanceReport) -> Self {
        Self {
            schema_version: 1,
            provider: account.provider,
            account_id: account.id,
            alias: account.alias.clone(),
            scope: report.scope,
            status: "ok",
            metrics: report.metrics,
        }
    }

    pub fn to_json(&self) -> Result<String, BalanceCommandError> {
        serde_json::to_string_pretty(self).map_err(|_| BalanceCommandError::Output)
    }
}

/// OpenRouter 默认只查 Key；显式 `--account` 才查账户额度。
pub fn resolve_scope(
    provider: Provider,
    account_scope: bool,
) -> Result<Scope, BalanceCommandError> {
    let default = Scope::default_for(provider).ok_or(BalanceCommandError::UnsupportedProvider)?;
    if !account_scope {
        return Ok(default);
    }
    // --account 只改变 OpenRouter 的默认范围，其余服务本来就只有账户余额。
    match default {
        Scope::Key => Ok(Scope::Account),
        Scope::Account => Err(BalanceCommandError::AccountFlagUnsupported),
    }
}

/// 发起请求前向用户明示服务与目标。
pub fn target_notice(target: &BalanceTarget) -> String {
    target_summary(target).0
}

pub(crate) fn target_summary(target: &BalanceTarget) -> (String, Option<&'static str>) {
    let service = provider_label(target.provider).unwrap_or("未知服务");
    let scope = scope_label(target.scope);
    let url = endpoint(target).ok();
    let notice = match url {
        Some(url) => format!("将查询 {service} 的{scope}，固定地址 {url}"),
        None => format!("将查询 {service} 的{scope}"),
    };
    (notice, url)
}

/// 执行一次余额查询。禁用、取消或不支持的服务都不读取凭据，也不发起请求。
pub fn run_balance(
    root: &Path,
    store: &ConfigStore,
    account_id: u64,
    account_scope: bool,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
) -> Result<BalanceOutput, BalanceCommandError> {
    let config = store.load().map_err(BalanceCommandError::Config)?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.id == account_id)
        .ok_or(BalanceCommandError::AccountNotFound)?;
    if !account.enabled {
        return Err(BalanceCommandError::Disabled);
    }
    let scope = resolve_scope(account.provider, account_scope)?;
    let target = BalanceTarget::new(account.provider, scope);
    // 先确认地址来自固定清单，再提示服务与目标。
    endpoint(&target).map_err(BalanceCommandError::Query)?;
    eprintln!("{}", target_notice(&target));
    // 未确认时 AuthorizedCredential 不会打开凭据文件。
    let credential = AuthorizedCredential::request(root, account, confirm)
        .map_err(BalanceCommandError::Credential)?;
    let report = credential
        .with_secret(|secret| fetch_balance(transport, &target, secret))
        .map_err(BalanceCommandError::Credential)?
        .map_err(BalanceCommandError::Query)?;
    Ok(BalanceOutput::new(account, report))
}
