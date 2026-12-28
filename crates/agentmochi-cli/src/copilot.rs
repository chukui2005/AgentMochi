//! GitHub Copilot 官方 SDK `account.getQuota` 手动与定时刷新。
//!
//! 手动查询由用户逐次确认，后台监控由调度器核对授权与程序路径。
//! 每次由官方 SDK 单独启动本机运行时。不读取或保存 GitHub 凭据或上游正文。

use agentmochi_adapters::{CopilotQuotaReport, parse_copilot_quota};
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::{Account, Provider},
    scheduler::AttemptOutcome,
};
use agentmochi_windows::connections::State;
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
    refresh::{BOUND_RUNTIME_HINT, runtime_bound},
    report::{AccountReport, copilot_metrics},
    runtime_reading::{Identity, LoginCheck, Reading, failed},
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
    IdentityChanged,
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
            Self::IdentityChanged => write!(f, "无法确认原 GitHub 登录，请重新授权"),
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
        fetch_checked(runtime, timeout, None)
    }
}

fn fetch_checked(
    runtime: &Path,
    timeout: Duration,
    login: Option<&mut LoginCheck>,
) -> Result<CopilotQuotaReport, CopilotError> {
    run_with_deadline(timeout, sdk_query(runtime, login, timeout))
}

fn run_with_deadline(
    timeout: Duration,
    query: impl Future<Output = Result<CopilotQuotaReport, CopilotError>>,
) -> Result<CopilotQuotaReport, CopilotError> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|_| CopilotError::Unavailable)?;
    let outcome = rt.block_on(async {
        tokio::time::timeout(timeout, query)
            .await
            .unwrap_or(Err(CopilotError::TimedOut))
    });
    // The SDK kills the child on drop. Do not wait indefinitely for an SDK
    // blocking task on a timed-out request.
    rt.shutdown_timeout(Duration::from_secs(1));
    outcome
}

fn map_sdk_error(error: &copilot_sdk::Error) -> CopilotError {
    match error.rpc_code() {
        Some(429 | -429) => CopilotError::RateLimited {
            retry_after_seconds: None,
        },
        Some(401 | -401) => CopilotError::AuthRequired,
        _ => CopilotError::Unavailable,
    }
}

async fn sdk_query(
    runtime: &Path,
    login: Option<&mut LoginCheck>,
    timeout: Duration,
) -> Result<CopilotQuotaReport, CopilotError> {
    use copilot_sdk::{
        CliProgram, Client, ClientMode, ClientOptions, RuntimeConnection, SpawnedProcessOptions,
    };
    // SDK stop() can independently wait 10 s for each shutdown step. Leave
    // room for force_stop so teardown cannot turn a received 429 into timeout.
    let deadline = tokio::time::Instant::now() + timeout.saturating_sub(Duration::from_millis(100));
    let options = ClientOptions::new(ClientMode::CodingAgent)
        .with_runtime(RuntimeConnection::for_spawned_stdio(
            SpawnedProcessOptions::new().with_program(CliProgram::Path(runtime.to_path_buf())),
        ))
        .with_observability(|group| group.with_disable_client_telemetry(true));
    let client = match Client::start(options).await {
        Ok(client) => client,
        Err(error) => return Err(map_sdk_error(&error)),
    };
    let result = checked_quota(&client, login).await;
    let grace = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .min(Duration::from_secs(1));
    if grace.is_zero() || !matches!(tokio::time::timeout(grace, client.stop()).await, Ok(Ok(()))) {
        client.force_stop();
    }
    result
}

trait QuotaClient {
    async fn auth(&self) -> Result<copilot_sdk::GetAuthStatusResponse, CopilotError>;
    async fn quota(&self) -> Result<Value, CopilotError>;
}

impl QuotaClient for copilot_sdk::Client {
    async fn auth(&self) -> Result<copilot_sdk::GetAuthStatusResponse, CopilotError> {
        self.get_auth_status()
            .await
            .map_err(|error| map_sdk_error(&error))
    }

    async fn quota(&self) -> Result<Value, CopilotError> {
        // Keep absent fields distinct from explicit zero values.
        self.call("account.getQuota", Some(Value::Object(Map::new())))
            .await
            .map_err(|error| map_sdk_error(&error))
    }
}

async fn checked_quota(
    client: &impl QuotaClient,
    mut login: Option<&mut LoginCheck>,
) -> Result<CopilotQuotaReport, CopilotError> {
    let auth = client.auth().await?;
    if !auth.is_authenticated {
        return Err(CopilotError::AuthRequired);
    }
    if let Some(check) = login.as_mut()
        && !check.matches(auth.login.as_deref(), auth.host.as_deref())
    {
        return Err(CopilotError::IdentityChanged);
    }
    let raw = client.quota().await?;
    if let Some(check) = login {
        let after = client.auth().await?;
        if !after.is_authenticated || !check.matches(after.login.as_deref(), after.host.as_deref())
        {
            return Err(CopilotError::IdentityChanged);
        }
    }
    parse_copilot_quota(&raw).map_err(|_| CopilotError::InvalidResponse)
}

pub(crate) fn monitor_query(
    exe: &Path,
    account: &Account,
    refresh_seconds: u32,
    now: &dyn Fn() -> i64,
    expected: Option<Identity>,
) -> Reading {
    if !account.enabled || account.provider != Provider::GithubCopilot || refresh_seconds == 0 {
        return failed("error");
    }
    let Ok(exe) = validate_runtime_path(exe.to_str().unwrap_or_default()) else {
        return failed("error");
    };
    let mut login = LoginCheck::new(Provider::GithubCopilot, expected);
    let result = fetch_checked(
        &exe,
        Duration::from_secs(COPILOT_TOTAL_TIMEOUT_SECONDS),
        Some(&mut login),
    );
    monitor_result(result, login, now)
}

fn monitor_result(
    result: Result<CopilotQuotaReport, CopilotError>,
    login: LoginCheck,
    now: &dyn Fn() -> i64,
) -> Reading {
    match result {
        Ok(report) => login.finish(copilot_metrics(report.snapshots), now()),
        Err(CopilotError::IdentityChanged) => failed("identity_changed"),
        Err(CopilotError::AuthRequired) => failed("needs_auth"),
        Err(CopilotError::TimedOut) => failed("timeout"),
        Err(CopilotError::RateLimited { .. }) => failed("rate_limited"),
        Err(CopilotError::InvalidResponse) => failed("no_reading"),
        Err(_) => failed("error"),
    }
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

fn classify_failure(error: &CopilotError) -> (&'static str, AttemptOutcome, State) {
    let other = |state| ("error", AttemptOutcome::OtherFailure, state);
    match error {
        CopilotError::AuthRequired => ("needs_auth", AttemptOutcome::AuthFailure, State::Auth),
        CopilotError::RateLimited {
            retry_after_seconds,
        } => (
            "error",
            AttemptOutcome::RateLimited {
                retry_after_seconds: *retry_after_seconds,
            },
            State::Limited,
        ),
        CopilotError::TimedOut => ("error", AttemptOutcome::NetworkFailure, State::Timeout),
        CopilotError::InvalidPath
        | CopilotError::RelativePath
        | CopilotError::NotRuntimeExe
        | CopilotError::NotFile => other(State::InvalidPath),
        CopilotError::Cancelled => other(State::Changed),
        CopilotError::IdentityChanged => other(State::Auth),
        CopilotError::InvalidResponse => other(State::NoReading),
        CopilotError::Unavailable => other(State::Failed),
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
    let (report, result) = refresh_account_with_state(
        root,
        store,
        config,
        account,
        runtime_raw,
        factory,
        confirm,
        now,
    );
    (report, result.is_err())
}

/// 设置页保留本次查询的失败原因。CLI 报告和磁盘快照仍使用原有状态集合。
#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_account_with_state(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    runtime_raw: &str,
    factory: &dyn CopilotRuntimeFactory,
    confirm: &dyn Fn(&Account, &Path) -> bool,
    now: &dyn Fn() -> i64,
) -> (AccountReport, Result<(), State>) {
    if !account.enabled
        || config
            .accounts
            .iter()
            .find(|candidate| candidate.id == account.id)
            != Some(account)
    {
        return (
            AccountReport::new(account, "disabled", false, None, Vec::new()),
            Err(State::Changed),
        );
    }
    if account.provider != Provider::GithubCopilot {
        return (
            AccountReport::new(account, "error", false, None, Vec::new()),
            Err(State::Unsupported),
        );
    }
    let failed = |state| (failure_result(root, account, "error"), Err(state));
    if runtime_bound(root, account) {
        eprintln!("账号 #{}：{BOUND_RUNTIME_HINT}", account.id);
        return failed(State::RuntimeConflict);
    }
    let runtime = match validate_runtime_path(runtime_raw) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("账号 #{} Copilot Runtime 路径无效：{error}", account.id);
            return failed(State::InvalidPath);
        }
    };
    if !confirm(account, &runtime) {
        eprintln!("账号 #{} 已取消 Copilot 查询，未启动 runtime", account.id);
        return (
            AccountReport::new(account, "cancelled", false, None, Vec::new()),
            Err(State::Changed),
        );
    }
    let config_unchanged =
        |store: &ConfigStore| matches!(store.load(), Ok(current) if current == *config);
    if !config_unchanged(store) {
        eprintln!(
            "账号 #{} 配置在确认期间变化，未启动 Copilot runtime 且未写入数据",
            account.id
        );
        return failed(State::Changed);
    }
    let _lock = match cache::lock_account(root, account.provider, account.id) {
        Ok(lock) => lock,
        Err(_) => {
            eprintln!("账号 #{} 无法获取本地快照锁", account.id);
            return failed(State::Failed);
        }
    };
    if !config_unchanged(store) {
        eprintln!("账号 #{} 配置已变化，未启动 Copilot runtime", account.id);
        return failed(State::Changed);
    }
    // A one-off query only checks that GitHub is signed in. It must never
    // replace a snapshot, schedule, or history tied to a verified login.
    if runtime_bound(root, account) {
        eprintln!("账号 #{}：{BOUND_RUNTIME_HINT}", account.id);
        return failed(State::RuntimeConflict);
    }
    let now_before = now();
    if let Some(wait) = coordination::load_schedule(root, account.provider, account.id)
        .and_then(|schedule| schedule.manual_rate_limit_wait(now_before))
    {
        eprintln!(
            "账号 #{} 限流等待中（还需 {wait} 秒），未启动 Copilot runtime",
            account.id
        );
        return failed(State::Limited);
    }
    let outcome = factory.fetch_quota(&runtime, Duration::from_secs(COPILOT_TOTAL_TIMEOUT_SECONDS));
    let completed = now();
    if !config_unchanged(store) || runtime_bound(root, account) {
        eprintln!(
            "账号 #{} 配置或授权在查询期间变化，已丢弃迟到结果且未写入快照",
            account.id
        );
        return failed(State::Changed);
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
                        Ok(()),
                    )
                }
                Ok(WriteOutcome::ConfigChanged) => {
                    eprintln!(
                        "账号 #{} 配置在刷新期间变化，已丢弃迟到结果且未写入快照",
                        account.id
                    );
                    failed(State::Changed)
                }
                Err(_) => {
                    eprintln!("账号 #{} 无法写入本地快照", account.id);
                    failed(State::Failed)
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
) -> (AccountReport, Result<(), State>) {
    let (status, schedule_outcome, state) = classify_failure(&error);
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
    let written =
        cache::write_snapshot_locked(store, root, config, account.provider, account.id, snapshot);
    let state = match written {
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
            state
        }
        Ok(WriteOutcome::ConfigChanged) => {
            eprintln!("账号 #{} 配置在刷新期间变化，未记录失败状态", account.id);
            State::Changed
        }
        Err(_) => {
            eprintln!("账号 #{} 无法写入失败状态快照", account.id);
            State::Failed
        }
    };
    (
        AccountReport::new(
            account,
            static_status(status),
            true,
            old_success,
            old_metrics,
        ),
        Err(state),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Mock {
        before: Option<&'static str>,
        after: Option<&'static str>,
        host: &'static str,
        reads: Cell<usize>,
        calls: Cell<usize>,
    }

    impl Mock {
        fn new(before: Option<&'static str>, after: Option<&'static str>) -> Self {
            Self {
                before,
                after,
                host: "example.test",
                reads: Cell::new(0),
                calls: Cell::new(0),
            }
        }

        fn sample(&self, expected: Option<Identity>) -> Reading {
            let mut login = LoginCheck::new(Provider::GithubCopilot, expected);
            let result = run_with_deadline(
                Duration::from_secs(1),
                checked_quota(self, Some(&mut login)),
            );
            monitor_result(result, login, &|| 1_700_000_000)
        }
    }

    impl QuotaClient for Mock {
        async fn auth(&self) -> Result<copilot_sdk::GetAuthStatusResponse, CopilotError> {
            let user = if self.reads.get() == 0 {
                self.before
            } else {
                self.after
            };
            self.reads.set(self.reads.get() + 1);
            Ok(serde_json::from_value(serde_json::json!({
                "isAuthenticated":true, "login":user, "host":self.host
            }))
            .unwrap())
        }

        async fn quota(&self) -> Result<Value, CopilotError> {
            self.calls.set(self.calls.get() + 1);
            Ok(
                serde_json::json!({"quotaSnapshots":{"premium_interactions":{
                    "entitlementRequests":100,"remainingPercentage":42
                }}}),
            )
        }
    }

    #[test]
    fn copilot_monitor_checks_login_and_host_around_each_sample() {
        let work = Some("fictional-work");
        let home = Some("fictional-home");
        let client = Mock::new(work, work);
        let (sample, fingerprint) = client.sample(None);
        assert!(fingerprint.is_some());
        assert_eq!(sample.status, "ok");
        assert_eq!(sample.metrics.len(), 1);
        assert_eq!((client.reads.get(), client.calls.get()), (2, 1));
        let text = serde_json::to_string(&sample).unwrap();
        assert!(!text.contains("fictional") && !text.contains(client.host));
        assert_eq!(
            Mock::new(work, work).sample(fingerprint),
            (sample, fingerprint)
        );
        for (before, after, calls) in [
            (home, work, 0),
            (None, work, 0),
            (work, home, 1),
            (work, None, 1),
        ] {
            let client = Mock::new(before, after);
            assert_eq!(client.sample(fingerprint), failed("identity_changed"));
            assert_eq!(client.calls.get(), calls);
        }
        let mut other_host = Mock::new(work, work);
        other_host.host = "other.test";
        assert_eq!(other_host.sample(fingerprint), failed("identity_changed"));
        assert_eq!(other_host.calls.get(), 0);
        let manual = Mock::new(None, None);
        assert!(run_with_deadline(Duration::from_secs(1), checked_quota(&manual, None)).is_ok());
        assert_eq!((manual.reads.get(), manual.calls.get()), (1, 1));
    }

    #[test]
    fn copilot_monitor_without_quota_is_not_a_zero_reading() {
        let empty = serde_json::json!({"quotaSnapshots": {}});
        let result = parse_copilot_quota(&empty).map_err(|_| CopilotError::InvalidResponse);
        let login = LoginCheck::new(Provider::GithubCopilot, None);
        assert_eq!(monitor_result(result, login, &|| 0), failed("no_reading"));
    }

    #[test]
    fn copilot_deadline_works_in_a_scheduler_blocking_task() {
        let scheduler = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap();
        scheduler.block_on(async {
            tokio::task::spawn_blocking(|| {
                assert_eq!(
                    Mock::new(Some("work"), Some("work")).sample(None).0.status,
                    "ok"
                );
                let result = run_with_deadline(Duration::from_millis(10), std::future::pending());
                let login = LoginCheck::new(Provider::GithubCopilot, None);
                assert_eq!(monitor_result(result, login, &|| 0), failed("timeout"));
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn manual_copilot_reports_specific_remedies_without_changing_cli_status_or_monitoring() {
        struct Stub(CopilotError);
        impl CopilotRuntimeFactory for Stub {
            fn fetch_quota(
                &self,
                _: &Path,
                _: Duration,
            ) -> Result<CopilotQuotaReport, CopilotError> {
                Err(self.0.clone())
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = root.join("copilot-runtime.exe");
        fs::write(&exe, b"fictional").unwrap();
        let account = Account {
            id: 5,
            provider: Provider::GithubCopilot,
            alias: "fictional".into(),
            enabled: true,
        };
        let store = ConfigStore::new(root);
        store.init().unwrap();
        store
            .update(|cfg| cfg.accounts.push(account.clone()))
            .unwrap();
        let config = store.load().unwrap();
        let check = |error| {
            refresh_account_with_state(
                root,
                &store,
                &config,
                &account,
                exe.to_str().unwrap(),
                &Stub(error),
                &|_, _| true,
                &|| 1_700_000_000,
            )
        };
        for (error, expected, cli) in [
            (CopilotError::AuthRequired, State::Auth, "needs_auth"),
            (CopilotError::TimedOut, State::Timeout, "error"),
            (CopilotError::InvalidResponse, State::NoReading, "error"),
            (CopilotError::Unavailable, State::Failed, "error"),
            (
                CopilotError::RateLimited {
                    retry_after_seconds: Some(60),
                },
                State::Limited,
                "error",
            ),
            // During the wait, the stored limit must win over the fake response.
            (CopilotError::TimedOut, State::Limited, "error"),
        ] {
            let (report, result) = check(error);
            assert_eq!(result, Err(expected));
            assert_eq!(report.status, cli);
            assert!(report.stale);
            assert!(!runtime_bound(root, &account));
        }
    }

    #[test]
    fn manual_copilot_refresh_cannot_overwrite_a_bound_account() {
        struct NeverRun;
        impl CopilotRuntimeFactory for NeverRun {
            fn fetch_quota(
                &self,
                _: &Path,
                _: Duration,
            ) -> Result<CopilotQuotaReport, CopilotError> {
                panic!("manual query must not run for a monitored account");
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let exe = root.join("copilot-runtime.exe");
        fs::write(&exe, b"fictional").unwrap();
        let account = Account {
            id: 4,
            provider: Provider::GithubCopilot,
            alias: "work".into(),
            enabled: true,
        };
        let store = ConfigStore::new(root);
        store.init().unwrap();
        store
            .update(|cfg| cfg.accounts.push(account.clone()))
            .unwrap();
        coordination::save_authorizations(
            root,
            &[coordination::Authorization {
                provider: account.provider,
                account_id: account.id,
                generation: 1,
            }],
        )
        .unwrap();
        let (report, failed) = refresh_account(
            root,
            &store,
            &store.load().unwrap(),
            &account,
            exe.to_str().unwrap(),
            &NeverRun,
            &|_, _| panic!("bound accounts should not request one-off confirmation"),
            &|| 0,
            0,
        );
        assert!(failed && report.stale);
        assert!(cache::read_snapshot(root, account.provider, account.id).is_none());
        assert!(coordination::load_schedule(root, account.provider, account.id).is_none());
    }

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
