//! GitHub Copilot 官方 SDK `account.getQuota` 单次刷新。
//!
//! 仅在用户于交互终端确认当前别名、登录归属与 `copilot-runtime.exe` 绝对路径后，
//! 由官方 `copilot-sdk` 启动本机运行时并查询 `account.getQuota`；本工具不读取或
//! 保存 GitHub 凭据、客户端路径或上游正文。成功快照写入按账号隔离的本地缓存，
//! 供 `status --json`、摘要和明细读取。

use agentmochi_adapters::{CopilotQuotaReport, parse_copilot_quota};
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::{Account, Provider},
    scheduler::AttemptOutcome,
};
use serde_json::{Map, Value};
use std::{
    error::Error,
    fmt, fs,
    path::{Component, Path, PathBuf, Prefix},
    time::Duration,
};

use crate::{
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome},
    coordination,
    query::jitter_for,
    records,
    report::{AccountReport, copilot_metrics},
};

pub const COPILOT_TOTAL_TIMEOUT_SECONDS: u64 = 15;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopilotError {
    InvalidPath,
    RelativePath,
    NotRuntimeExe,
    NotFile,
    Cancelled,
    AuthRequired,
    RateLimited { retry_after_seconds: Option<u64> },
    TimedOut,
    Unavailable,
    InvalidResponse,
}

impl fmt::Display for CopilotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "Copilot Runtime 路径无效"),
            Self::RelativePath => {
                write!(f, "Copilot Runtime 必须是绝对路径，禁止相对路径")
            }
            Self::NotRuntimeExe => {
                write!(f, "Copilot Runtime 文件名必须是 copilot-runtime.exe")
            }
            Self::NotFile => write!(f, "Copilot Runtime 不存在或不是文件"),
            Self::Cancelled => write!(f, "已取消，未启动 Copilot Runtime"),
            Self::AuthRequired => {
                write!(
                    f,
                    "GitHub Copilot 当前登录未通过授权，请先在 Copilot CLI 登录"
                )
            }
            Self::RateLimited { .. } => {
                write!(f, "GitHub Copilot 请求被限流，请稍后重试")
            }
            Self::TimedOut => write!(f, "GitHub Copilot SDK 查询超时"),
            Self::Unavailable => {
                write!(f, "无法启动或连接本机 GitHub Copilot Runtime")
            }
            Self::InvalidResponse => {
                write!(f, "GitHub Copilot SDK 未返回可用的额度数据")
            }
        }
    }
}

impl Error for CopilotError {}

/// 仅接受绝对盘符路径、文件名为 copilot-runtime.exe 且真实存在的文件。
pub fn validate_runtime_path(raw: &str) -> Result<PathBuf, CopilotError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CopilotError::InvalidPath);
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(CopilotError::RelativePath);
    }
    let has_drive = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !has_drive
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(CopilotError::InvalidPath);
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(CopilotError::InvalidPath);
    };
    if !name.eq_ignore_ascii_case("copilot-runtime.exe") {
        return Err(CopilotError::NotRuntimeExe);
    }
    let metadata = fs::metadata(&path).map_err(|_| CopilotError::NotFile)?;
    if !metadata.is_file() {
        return Err(CopilotError::NotFile);
    }
    Ok(path)
}

/// 确认前说明：固定 SDK 方法、运行时要求、账号归属与隐私边界。
pub fn notice(account: &Account, runtime: &Path) -> String {
    format!(
        "将通过官方 GitHub Copilot SDK 的 account.getQuota 查询额度（仅本次，不保存路径）：\n  账号 #{} ({})\n  运行时 {}\nSDK 使用本机 GitHub Copilot CLI/Runtime 当前登录的账号；本工具不读取或保存 GitHub 凭据、会话正文或原始响应。\n请确认当前 GitHub Copilot 登录对应上述别名，且该 runtime.exe 来自可信官方发布。",
        account.id,
        account.alias,
        runtime.display()
    )
}

pub trait CopilotRuntimeFactory {
    fn fetch_quota(
        &self,
        runtime: &Path,
        timeout: Duration,
    ) -> Result<CopilotQuotaReport, CopilotError>;
}

/// 生产实现：使用官方 copilot-sdk 加载用户显式提供的本地运行时。
pub struct SdkCopilotRuntime;

impl CopilotRuntimeFactory for SdkCopilotRuntime {
    fn fetch_quota(
        &self,
        runtime: &Path,
        timeout: Duration,
    ) -> Result<CopilotQuotaReport, CopilotError> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|_| CopilotError::Unavailable)?;
        rt.block_on(async {
            match tokio::time::timeout(timeout, sdk_query(runtime)).await {
                Ok(result) => result,
                Err(_) => Err(CopilotError::TimedOut),
            }
        })
    }
}

fn map_sdk_error(error: &copilot_sdk::Error) -> CopilotError {
    if let Some(code) = error.rpc_code()
        && (code == 429 || code == -429)
    {
        return CopilotError::RateLimited {
            retry_after_seconds: None,
        };
    }
    CopilotError::Unavailable
}

async fn sdk_query(runtime: &Path) -> Result<CopilotQuotaReport, CopilotError> {
    use copilot_sdk::{
        CliProgram, Client, ClientMode, ClientOptions, RuntimeConnection, SpawnedProcessOptions,
    };
    let options = ClientOptions::new(ClientMode::CodingAgent)
        .with_runtime(RuntimeConnection::for_spawned_stdio(
            SpawnedProcessOptions::new().with_program(CliProgram::Path(runtime.to_path_buf())),
        ))
        .with_observability(|group| group.with_disable_client_telemetry(true));
    let client = match Client::start(options).await {
        Ok(client) => client,
        Err(error) => return Err(map_sdk_error(&error)),
    };
    let auth = match client.get_auth_status().await {
        Ok(auth) => auth,
        Err(error) => {
            let mapped = map_sdk_error(&error);
            let _ = client.stop().await;
            return Err(mapped);
        }
    };
    if !auth.is_authenticated {
        let _ = client.stop().await;
        return Err(CopilotError::AuthRequired);
    }
    // 使用官方 SDK 公开的 RPC 方法读取原始 JSON，以区分字段缺失与显式零。
    let raw = match client
        .call("account.getQuota", Some(Value::Object(Map::new())))
        .await
    {
        Ok(value) => value,
        Err(error) => {
            let mapped = map_sdk_error(&error);
            let _ = client.stop().await;
            return Err(mapped);
        }
    };
    let _ = client.stop().await;
    parse_copilot_quota(&raw).map_err(|_| CopilotError::InvalidResponse)
}

/// 失败时保留旧成功快照、时间与指标，并标记 stale。
fn failure_result(root: &Path, account: &Account, status: &str) -> AccountReport {
    match cache::read_snapshot(root, account.provider, account.id) {
        Some(snapshot) => AccountReport::new(
            account,
            static_status(status),
            true,
            snapshot.last_success_unix,
            snapshot.metrics,
        ),
        None => AccountReport::new(account, static_status(status), true, None, Vec::new()),
    }
}

fn static_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "needs_auth" => "needs_auth",
        "cancelled" => "cancelled",
        "unsupported" => "unsupported",
        _ => "error",
    }
}

fn classify_failure(error: &CopilotError) -> (&'static str, AttemptOutcome) {
    match error {
        CopilotError::AuthRequired => ("needs_auth", AttemptOutcome::AuthFailure),
        CopilotError::RateLimited {
            retry_after_seconds,
        } => (
            "error",
            AttemptOutcome::RateLimited {
                retry_after_seconds: *retry_after_seconds,
            },
        ),
        CopilotError::TimedOut => ("error", AttemptOutcome::NetworkFailure),
        _ => ("error", AttemptOutcome::OtherFailure),
    }
}

fn record_schedule(
    root: &Path,
    config: &Config,
    account: &Account,
    now: i64,
    outcome: AttemptOutcome,
) {
    let mut schedule = coordination::load_schedule(root, account.provider, account.id)
        .unwrap_or_else(|| {
            agentmochi_core::scheduler::AccountSchedule::new(0, config.refresh_seconds, now)
        });
    schedule.set_refresh_seconds(config.refresh_seconds);
    schedule.record(now, outcome, jitter_for(account.id, now));
    let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
}

/// 单账号 Copilot 刷新。返回与 `refresh` 同结构的账号项与失败标记。
#[allow(clippy::too_many_arguments)]
pub fn refresh_account(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    runtime_raw: &str,
    factory: &dyn CopilotRuntimeFactory,
    confirm: &dyn Fn(&Account, &Path) -> bool,
    now: &dyn Fn() -> i64,
    _arrived_ns: u64,
) -> (AccountReport, bool) {
    if !account.enabled
        || config
            .accounts
            .iter()
            .find(|candidate| candidate.id == account.id)
            != Some(account)
    {
        return (
            AccountReport::new(account, "disabled", false, None, Vec::new()),
            true,
        );
    }
    if account.provider != Provider::GithubCopilot {
        return (
            AccountReport::new(account, "error", false, None, Vec::new()),
            true,
        );
    }
    let runtime = match validate_runtime_path(runtime_raw) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("账号 #{} Copilot Runtime 路径无效：{error}", account.id);
            return (failure_result(root, account, "error"), true);
        }
    };
    if !confirm(account, &runtime) {
        eprintln!("账号 #{} 已取消 Copilot 查询，未启动 runtime", account.id);
        return (
            AccountReport::new(account, "cancelled", false, None, Vec::new()),
            true,
        );
    }
    let config_unchanged =
        |store: &ConfigStore| matches!(store.load(), Ok(current) if current == *config);
    if !config_unchanged(store) {
        eprintln!(
            "账号 #{} 配置在确认期间变化，未启动 Copilot runtime 且未写入数据",
            account.id
        );
        return (failure_result(root, account, "error"), true);
    }
    let _lock = match cache::lock_account(root, account.provider, account.id) {
        Ok(lock) => lock,
        Err(_) => {
            eprintln!("账号 #{} 无法获取本地快照锁", account.id);
            return (failure_result(root, account, "error"), true);
        }
    };
    if !config_unchanged(store) {
        eprintln!("账号 #{} 配置已变化，未启动 Copilot runtime", account.id);
        return (failure_result(root, account, "error"), true);
    }
    let now_before = now();
    if let Some(wait) = coordination::load_schedule(root, account.provider, account.id)
        .and_then(|schedule| schedule.manual_rate_limit_wait(now_before))
    {
        eprintln!(
            "账号 #{} 限流等待中（还需 {wait} 秒），未启动 Copilot runtime",
            account.id
        );
        return (failure_result(root, account, "error"), true);
    }
    let outcome = factory.fetch_quota(&runtime, Duration::from_secs(COPILOT_TOTAL_TIMEOUT_SECONDS));
    let completed = now();
    if !config_unchanged(store) {
        eprintln!(
            "账号 #{} 配置在查询期间变化，已丢弃迟到结果且未写入快照",
            account.id
        );
        return (failure_result(root, account, "error"), true);
    }
    match outcome {
        Ok(report) => {
            let metrics = copilot_metrics(report.snapshots);
            if metrics.is_empty() || !cache::metrics_valid(account.provider, &metrics) {
                eprintln!("账号 #{} Copilot SDK 响应无可用额度数据", account.id);
                return commit_failure(
                    root,
                    store,
                    config,
                    account,
                    completed,
                    CopilotError::InvalidResponse,
                );
            }
            let snapshot = Snapshot {
                status: SnapshotStatus::Ok,
                last_success_unix: Some(completed),
                last_attempt_unix: completed,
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
                    record_schedule(root, config, account, completed, AttemptOutcome::Success);
                    let _ = records::record_success(
                        root,
                        account.provider,
                        account.id,
                        completed,
                        completed,
                        &metrics,
                    );
                    (
                        AccountReport::new(account, "ok", false, Some(completed), metrics),
                        false,
                    )
                }
                Ok(WriteOutcome::ConfigChanged) => {
                    eprintln!(
                        "账号 #{} 配置在刷新期间变化，已丢弃迟到结果且未写入快照",
                        account.id
                    );
                    (failure_result(root, account, "error"), true)
                }
                Err(_) => {
                    eprintln!("账号 #{} 无法写入本地快照", account.id);
                    (failure_result(root, account, "error"), true)
                }
            }
        }
        Err(error) => {
            eprintln!("账号 #{} Copilot 查询失败：{error}", account.id);
            commit_failure(root, store, config, account, completed, error)
        }
    }
}

fn commit_failure(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    completed: i64,
    error: CopilotError,
) -> (AccountReport, bool) {
    let (status, schedule_outcome) = classify_failure(&error);
    let existing = cache::read_snapshot(root, account.provider, account.id);
    let old_success = existing.as_ref().and_then(|s| s.last_success_unix);
    let old_metrics = existing
        .as_ref()
        .map(|s| s.metrics.clone())
        .unwrap_or_default();
    let snapshot = Snapshot {
        status: if status == "needs_auth" {
            SnapshotStatus::NeedsAuth
        } else {
            SnapshotStatus::Error
        },
        last_success_unix: old_success,
        last_attempt_unix: completed,
        metrics: old_metrics.clone(),
    };
    match cache::write_snapshot_locked(store, root, config, account.provider, account.id, snapshot)
    {
        Ok(WriteOutcome::Written) => {
            record_schedule(root, config, account, completed, schedule_outcome);
            let diagnostic = match schedule_outcome {
                AttemptOutcome::AuthFailure => {
                    agentmochi_core::history::DiagnosticOutcome::NeedsAuth
                }
                AttemptOutcome::RateLimited { .. } => {
                    agentmochi_core::history::DiagnosticOutcome::RateLimited
                }
                AttemptOutcome::NetworkFailure => {
                    agentmochi_core::history::DiagnosticOutcome::NetworkFailure
                }
                _ => agentmochi_core::history::DiagnosticOutcome::Error,
            };
            records::record_diagnostic(root, account.provider, account.id, completed, diagnostic);
        }
        Ok(WriteOutcome::ConfigChanged) => {
            eprintln!("账号 #{} 配置在刷新期间变化，未记录失败状态", account.id);
        }
        Err(_) => eprintln!("账号 #{} 无法写入失败状态快照", account.id),
    }
    (
        AccountReport::new(
            account,
            static_status(status),
            true,
            old_success,
            old_metrics,
        ),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_path_is_strict_and_does_not_require_execution() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("copilot-runtime.exe");
        fs::write(&good, b"fictional").unwrap();
        assert_eq!(validate_runtime_path(good.to_str().unwrap()).unwrap(), good);
        assert_eq!(
            validate_runtime_path("copilot-runtime.exe"),
            Err(CopilotError::RelativePath)
        );
        let wrong = tmp.path().join("codex.exe");
        fs::write(&wrong, b"x").unwrap();
        assert_eq!(
            validate_runtime_path(wrong.to_str().unwrap()),
            Err(CopilotError::NotRuntimeExe)
        );
        assert_eq!(
            validate_runtime_path(tmp.path().to_str().unwrap()),
            Err(CopilotError::NotRuntimeExe)
        );
        let missing = tmp.path().join("copilot-runtime.exe");
        let _ = fs::remove_file(&missing);
        assert_eq!(
            validate_runtime_path(missing.to_str().unwrap()),
            Err(CopilotError::NotFile)
        );
    }
}
