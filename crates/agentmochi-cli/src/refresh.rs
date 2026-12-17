//! `refresh` 命令：默认刷新全部启用账号，或只刷新指定账号。
//!
//! 四家 Key 服务（DeepSeek、Kimi、OpenRouter、智谱 GLM）统一处理：交互确认后
//! 获取按账号隔离的锁，在同一把锁内复查配置、解密凭据、发起一次固定地址请求
//! 并原子写回快照。查询失败会保存安全失败状态与旧成功时间/指标；取消不写。
//! Claude 只重读本地样本；Codex 需要显式绝对路径并按原确认单次读取，不落盘。

use agentmochi_adapters::{
    BalanceError, Scope, Transport,
    endpoint::{BalanceTarget, GLM_QUOTA_URL, endpoint},
    fetch_balance, fetch_glm_quota,
};
use agentmochi_core::{
    config::{Config, ConfigError, ConfigStore},
    credentials::{AuthorizedCredential, CredentialError},
    model::{Account, Provider},
};
use std::path::Path;

use crate::{
    balance::target_notice,
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome, provider_segment},
    claude::read_claude_quota,
    codex::{CodexConnectionFactory, run_codex_quota},
    quota::QuotaError,
    report::{
        AccountReport, CommandError, Report, SafeMetric, balance_metrics, codex_credits_metrics,
        glm_metrics, quota_metrics,
    },
};

pub const EMPTY_HINT: &str = "未找到账号配置；运行 agentmochi providers 查看支持范围与接入方式";
pub const NO_ENABLED_HINT: &str =
    "没有启用的账号；运行 agentmochi providers 查看支持范围与接入方式";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshExit {
    Success,
    AllFailed,
    Partial,
}

impl RefreshExit {
    pub fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::AllFailed => 1,
            Self::Partial => 2,
        }
    }
}

#[derive(Debug)]
pub struct RefreshOutcome {
    pub report: Report,
    pub exit: RefreshExit,
}

/// 缺少配置文件视为空列表；其他读取/校验错误向上返回。
pub fn load_config(store: &ConfigStore) -> Result<Option<Config>, CommandError> {
    match store.load() {
        Ok(config) => Ok(Some(config)),
        Err(ConfigError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CommandError::Config(error)),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_refresh(
    root: &Path,
    store: &ConfigStore,
    target: Option<u64>,
    codex_exe: Option<&str>,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    confirm_codex: &dyn Fn(&Account, &Path) -> bool,
    codex_factory: &dyn CodexConnectionFactory,
    now: &dyn Fn() -> i64,
) -> Result<RefreshOutcome, CommandError> {
    let Some(config) = load_config(store)? else {
        eprintln!("{EMPTY_HINT}");
        return Ok(empty_outcome());
    };
    let targets = match target {
        Some(id) => {
            let account = config
                .accounts
                .iter()
                .find(|account| account.id == id)
                .ok_or(CommandError::AccountNotFound)?;
            if codex_exe.is_some() && account.provider != Provider::Codex {
                return Err(CommandError::Usage(
                    "该账号不是 Codex，不接受 --codex-exe；用法：agentmochi refresh [<账号 ID>] [--codex-exe <绝对 codex.exe 路径>]",
                ));
            }
            vec![account.clone()]
        }
        None => {
            let enabled: Vec<Account> = config
                .accounts
                .iter()
                .filter(|account| account.enabled)
                .cloned()
                .collect();
            if enabled.is_empty() {
                eprintln!("{NO_ENABLED_HINT}");
                return Ok(empty_outcome());
            }
            enabled
        }
    };
    let mut reports = Vec::with_capacity(targets.len());
    let mut failed = 0usize;
    for account in &targets {
        let (report, is_failure) = refresh_account(
            root,
            store,
            &config,
            account,
            codex_exe,
            transport,
            confirm,
            confirm_codex,
            codex_factory,
            now,
        );
        if is_failure {
            failed += 1;
        }
        reports.push(report);
    }
    let exit = if failed == 0 {
        RefreshExit::Success
    } else if failed == reports.len() {
        RefreshExit::AllFailed
    } else {
        RefreshExit::Partial
    };
    Ok(RefreshOutcome {
        report: Report::new(reports),
        exit,
    })
}

fn empty_outcome() -> RefreshOutcome {
    RefreshOutcome {
        report: Report::new(Vec::new()),
        exit: RefreshExit::Success,
    }
}

fn entry(
    account: &Account,
    status: &'static str,
    stale: bool,
    last_success_unix: Option<i64>,
    metrics: Vec<SafeMetric>,
) -> AccountReport {
    AccountReport::new(account, status, stale, last_success_unix, metrics)
}

#[allow(clippy::too_many_arguments)]
fn refresh_account(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    codex_exe: Option<&str>,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    confirm_codex: &dyn Fn(&Account, &Path) -> bool,
    codex_factory: &dyn CodexConnectionFactory,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    if !account.enabled {
        eprintln!("账号 #{} 未启用，已跳过且未读取凭据", account.id);
        return (entry(account, "disabled", false, None, Vec::new()), true);
    }
    match account.provider {
        Provider::ClaudeCode => refresh_claude(root, store, account, now),
        Provider::Codex => {
            refresh_codex(store, account, codex_exe, confirm_codex, codex_factory, now)
        }
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter | Provider::Glm => {
            refresh_key_service(root, store, config, account, transport, confirm, now)
        }
        Provider::Cursor | Provider::GithubCopilot | Provider::Siliconflow => {
            eprintln!(
                "账号 #{} 的服务 {} 暂不支持刷新",
                account.id,
                provider_segment(account.provider)
            );
            (entry(account, "unsupported", false, None, Vec::new()), true)
        }
    }
}

fn refresh_claude(
    root: &Path,
    store: &ConfigStore,
    account: &Account,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    match read_claude_quota(root, store, account.id, now()) {
        Ok(output) => {
            let metrics = quota_metrics(&output.details);
            (
                entry(
                    account,
                    output.status,
                    output.stale,
                    output.observed_at_unix,
                    metrics,
                ),
                false,
            )
        }
        Err(error) => {
            eprintln!("账号 #{} Claude 额度读取失败：{error}", account.id);
            (entry(account, "error", false, None, Vec::new()), true)
        }
    }
}

fn refresh_codex(
    store: &ConfigStore,
    account: &Account,
    codex_exe: Option<&str>,
    confirm: &dyn Fn(&Account, &Path) -> bool,
    factory: &dyn CodexConnectionFactory,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    let Some(path) = codex_exe else {
        eprintln!(
            "账号 #{} 是 Codex；刷新需要 --codex-exe <绝对 codex.exe 路径>",
            account.id
        );
        return (entry(account, "error", false, None, Vec::new()), true);
    };
    match run_codex_quota(store, account.id, path, factory, confirm, now) {
        Ok(output) => {
            let mut metrics = quota_metrics(&output.details);
            metrics.extend(codex_credits_metrics(&output.credits));
            let failed = output.status != "ok";
            (
                entry(
                    account,
                    output.status,
                    output.stale,
                    output.observed_at_unix,
                    metrics,
                ),
                failed,
            )
        }
        Err(QuotaError::Cancelled) => {
            eprintln!("账号 #{} 已取消 Codex 刷新，未启动 app-server", account.id);
            (entry(account, "cancelled", false, None, Vec::new()), true)
        }
        Err(error) => {
            eprintln!("账号 #{} Codex 刷新失败：{error}", account.id);
            (entry(account, "error", false, None, Vec::new()), true)
        }
    }
}

enum KeyQuery {
    Balance(BalanceTarget),
    Glm,
}

struct KeyPlan {
    notice: String,
    query: KeyQuery,
}

impl KeyQuery {
    fn fetch(
        &self,
        transport: &dyn Transport,
        secret: &[u8],
    ) -> Result<Vec<SafeMetric>, BalanceError> {
        match self {
            Self::Balance(target) => fetch_balance(transport, target, secret)
                .map(|report| balance_metrics(report.metrics)),
            Self::Glm => {
                fetch_glm_quota(transport, secret).map(|report| glm_metrics(report.limits))
            }
        }
    }
}

fn key_plan(provider: Provider) -> Option<KeyPlan> {
    match provider {
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter => {
            let scope = Scope::default_for(provider)?;
            let target = BalanceTarget::new(provider, scope);
            endpoint(&target).ok()?;
            Some(KeyPlan {
                notice: target_notice(&target),
                query: KeyQuery::Balance(target),
            })
        }
        Provider::Glm => Some(KeyPlan {
            notice: format!("将查询 智谱 GLM 的 Coding Plan 额度，固定地址 {GLM_QUOTA_URL}"),
            query: KeyQuery::Glm,
        }),
        _ => None,
    }
}

fn refresh_key_service(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    transport: &dyn Transport,
    confirm: &dyn Fn(&Account) -> bool,
    now: &dyn Fn() -> i64,
) -> (AccountReport, bool) {
    let Some(plan) = key_plan(account.provider) else {
        eprintln!("账号 #{} 的服务暂不支持刷新", account.id);
        return (entry(account, "unsupported", false, None, Vec::new()), true);
    };
    eprintln!("{}", plan.notice);
    // 确认前不打开凭据文件；取消不获取锁、不写快照。
    let credential = match AuthorizedCredential::request(root, account, |a| confirm(a)) {
        Ok(credential) => credential,
        Err(CredentialError::Cancelled) => {
            eprintln!("账号 #{} 已取消，未读取凭据，未发起请求", account.id);
            return failure_outcome(root, account, "cancelled");
        }
        Err(error) => {
            eprintln!("账号 #{} 无法授权本机凭据：{error}", account.id);
            return failure_outcome(root, account, "error");
        }
    };
    // 确认后按账号串行化，直到请求完成并写回快照。
    let _lock = match cache::lock_account(root, account.provider, account.id) {
        Ok(lock) => lock,
        Err(_) => {
            eprintln!("账号 #{} 无法获取本地快照锁", account.id);
            return failure_outcome(root, account, "error");
        }
    };
    if !config_unchanged(store, config) {
        eprintln!(
            "账号 #{} 配置已变化，未读取凭据、未发起请求且未写入快照",
            account.id
        );
        return failure_outcome(root, account, "error");
    }
    let existing = cache::read_snapshot(root, account.provider, account.id);
    let outcome = credential.with_secret(|secret| plan.query.fetch(transport, secret));
    let (failure_status, new_metrics) = match outcome {
        Err(error) => {
            eprintln!("账号 #{} 本机凭据不可用：{error}", account.id);
            (Some("error"), None)
        }
        Ok(Err(error)) => {
            eprintln!("账号 #{} 查询失败：{error}", account.id);
            (Some(query_failure_status(&error)), None)
        }
        Ok(Ok(metrics)) => (None, Some(metrics)),
    };
    let now_unix = now();
    if let Some(metrics) = new_metrics {
        let snapshot = Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(now_unix),
            last_attempt_unix: now_unix,
            metrics: metrics.clone(),
        };
        match cache::write_snapshot_locked(
            store,
            root,
            config,
            account.provider,
            account.id,
            snapshot,
        ) {
            Ok(WriteOutcome::Written) => {
                (entry(account, "ok", false, Some(now_unix), metrics), false)
            }
            Ok(WriteOutcome::ConfigChanged) => {
                eprintln!(
                    "账号 #{} 配置在刷新期间发生变化，已丢弃迟到结果且未写入快照",
                    account.id
                );
                failure_outcome(root, account, "error")
            }
            Err(_) => {
                eprintln!("账号 #{} 无法写入本地快照", account.id);
                failure_outcome(root, account, "error")
            }
        }
    } else {
        let status = failure_status.unwrap_or("error");
        let old_success = existing
            .as_ref()
            .and_then(|snapshot| snapshot.last_success_unix);
        let old_metrics = existing
            .as_ref()
            .map(|snapshot| snapshot.metrics.clone())
            .unwrap_or_default();
        let snapshot = Snapshot {
            status: if status == "needs_auth" {
                SnapshotStatus::NeedsAuth
            } else {
                SnapshotStatus::Error
            },
            last_success_unix: old_success,
            last_attempt_unix: now_unix,
            metrics: old_metrics.clone(),
        };
        // 失败也保存安全状态，让 status 持续显示失败与 stale，直到恢复。
        match cache::write_snapshot_locked(
            store,
            root,
            config,
            account.provider,
            account.id,
            snapshot,
        ) {
            Ok(WriteOutcome::Written) => {}
            Ok(WriteOutcome::ConfigChanged) => {
                eprintln!(
                    "账号 #{} 配置在刷新期间发生变化，未记录失败状态",
                    account.id
                );
            }
            Err(_) => eprintln!("账号 #{} 无法写入失败状态快照", account.id),
        }
        (entry(account, status, true, old_success, old_metrics), true)
    }
}

fn config_unchanged(store: &ConfigStore, expected: &Config) -> bool {
    matches!(store.load(), Ok(current) if current == *expected)
}

fn query_failure_status(error: &BalanceError) -> &'static str {
    match error {
        BalanceError::Unauthorized => "needs_auth",
        _ => "error",
    }
}

/// 失败或取消时保留旧成功值与时间并标 stale；没有旧值时只返回失败状态。
fn failure_outcome(root: &Path, account: &Account, status: &'static str) -> (AccountReport, bool) {
    match cache::read_snapshot(root, account.provider, account.id) {
        Some(snapshot) => (
            entry(
                account,
                status,
                true,
                snapshot.last_success_unix,
                snapshot.metrics,
            ),
            true,
        ),
        None => (entry(account, status, true, None, Vec::new()), true),
    }
}
