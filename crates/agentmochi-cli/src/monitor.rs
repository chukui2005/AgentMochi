//! 后台监控授权、查看与有界并发调度。
//!
//! 只有在设置或命令行显式授权的已启用账号才会被后台读取或联网。
//! 授权文件与调度状态位于 %APPDATA% 私有目录，按服务与内部账号隔离。

mod alert_queue;
mod publication;
use publication::Publication;
pub(crate) mod runtime;

use agentmochi_adapters::{
    HttpTransport, Transport, TransportError, TransportRequest, TransportResponse,
};
use agentmochi_core::{
    config::{Config, ConfigError, ConfigStore},
    model::{Account, Provider},
    scheduler::{AccountSchedule, AttemptOutcome},
    settings::{Settings, SettingsStore, localized},
    summary::{MAX_PINS, Preferences, Summary},
};
use agentmochi_windows::{Action, AlertChange, Panel, TraySnapshot, VerifiedRefresh};
use std::{
    collections::HashSet,
    error::Error,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::Duration,
};

use crate::{
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome, provider_segment},
    claude,
    coordination::{self, Authorization, QueryResult},
    query::{
        KeyQueryContext, QueryAuthorization, check_panel_settings, failure_result, jitter_for,
        key_plan, query_key_account,
    },
    records,
    refresh::{load_config, settings_changed_message},
    report::quota_metrics,
};

/// 后台同时查询的账号上限；慢账号只占用自己的并发槽。
pub const MAX_CONCURRENT_ACCOUNTS: usize = 4;

#[derive(Debug)]
pub enum MonitorError {
    Config(ConfigError),
    AccountNotFound,
    Disabled,
    RuntimePathRequired,
    Unsupported,
    Cancelled,
    ConfigChanged,
    CorruptAuth,
    Io,
}

impl fmt::Display for MonitorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::AccountNotFound => write!(f, "找不到该账号"),
            Self::Disabled => write!(f, "账号未启用，未写入监控授权"),
            Self::RuntimePathRequired => {
                write!(
                    f,
                    "请在设置的连接与授权中确认本机程序和当前登录账号，再开启自动监控"
                )
            }
            Self::Unsupported => {
                write!(f, "该服务暂不支持后台监控，未写入监控授权")
            }
            Self::Cancelled => write!(f, "已取消，未写入监控授权"),
            Self::ConfigChanged => write!(f, "配置在确认期间发生变化，未写入监控授权"),
            Self::CorruptAuth => write!(f, "监控授权文件损坏，未覆盖，请检查后重试"),
            Self::Io => write!(f, "无法读写本地监控授权文件"),
        }
    }
}

impl Error for MonitorError {}

impl From<ConfigError> for MonitorError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<std::io::Error> for MonitorError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}

fn supported_provider(provider: Provider) -> bool {
    key_plan(provider).is_some() || provider == Provider::ClaudeCode || runtime::supports(provider)
}

/// 交互确认前的说明：账号、固定目标、持久后台读取或联网范围。
pub fn monitor_notice(account: &Account, config: &Config) -> Result<String, MonitorError> {
    if runtime::supports(account.provider) {
        return Err(MonitorError::RuntimePathRequired);
    }
    if !supported_provider(account.provider) {
        return Err(MonitorError::Unsupported);
    }
    let interval = config.refresh_seconds;
    if let Some(plan) = key_plan(account.provider) {
        Ok(format!(
            "账号 #{}（{}，{}）\n{}\n启用后后台将持续按配置间隔（当前 {interval} 秒）读取本机 DPAPI 凭据并联网查询，直到 monitor disable {} 撤销。",
            account.id,
            account.alias,
            provider_segment(account.provider),
            plan.notice,
            account.id
        ))
    } else {
        Ok(format!(
            "账号 #{}（{}，{}）\n后台将持续读取 Claude Code 主动桥接的本地额度样本（不联网、不读取凭据），当前间隔 {interval} 秒，直到 monitor disable {} 撤销。",
            account.id,
            account.alias,
            provider_segment(account.provider),
            account.id
        ))
    }
}

/// 交互确认后原子保存授权；重复授权刷新代次，但不绕过尚未到期的 429 等待。
pub fn enable(
    root: &Path,
    store: &ConfigStore,
    id: u64,
    confirm: &dyn Fn(&Account, &str) -> bool,
    now: &dyn Fn() -> i64,
) -> Result<String, MonitorError> {
    let config = store.load()?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.id == id)
        .ok_or(MonitorError::AccountNotFound)?;
    if !account.enabled {
        return Err(MonitorError::Disabled);
    }
    let notice = monitor_notice(account, &config)?;
    if !confirm(account, &notice) {
        return Err(MonitorError::Cancelled);
    }
    // 确认后复查配置与授权前一致；变化则不写入任何监控数据。
    if store.load()? != config {
        return Err(MonitorError::ConfigChanged);
    }
    let _lock = coordination::lock_monitor(root)?;
    let mut entries =
        coordination::load_authorizations_strict(root).ok_or(MonitorError::CorruptAuth)?;
    let now_unix = now();
    let existing_schedule = coordination::load_schedule(root, account.provider, id);
    let previous_generation = entries
        .iter()
        .find(|entry| entry.provider == account.provider && entry.account_id == id)
        .map(|entry| entry.generation)
        .unwrap_or(0)
        .max(
            existing_schedule
                .as_ref()
                .map(|schedule| schedule.generation)
                .unwrap_or(0),
        );
    // 即使授权被删除后重新开启，代次也必须单调唯一，避免旧请求被误接受。
    let generation = coordination::now_ns()
        .max(previous_generation.saturating_add(1))
        .max(1);
    let mut schedule = existing_schedule
        .unwrap_or_else(|| AccountSchedule::new(generation, config.refresh_seconds, now_unix));
    schedule.refresh_seconds = config.refresh_seconds;
    schedule.authorize(generation, now_unix);
    coordination::save_schedule(root, account.provider, id, &schedule)?;
    if let Some(index) = entries
        .iter()
        .position(|entry| entry.provider == account.provider && entry.account_id == id)
    {
        entries[index].generation = generation;
    } else {
        entries.push(Authorization {
            provider: account.provider,
            account_id: id,
            generation,
        });
    }
    entries.sort_by_key(|entry| (provider_segment(entry.provider), entry.account_id));
    if store.load()? != config {
        return Err(MonitorError::ConfigChanged);
    }
    coordination::save_authorizations(root, &entries)?;
    let wait = schedule.manual_rate_limit_wait(now_unix);
    let wait_note = match wait {
        Some(seconds) => format!("；仍处于限流等待，还需 {seconds} 秒"),
        None => String::new(),
    };
    Ok(format!(
        "已授权后台监控账号 #{id}（代次 {generation}），可用 monitor list 查看，monitor disable {id} 撤销{wait_note}"
    ))
}

/// 撤销授权。保留按账号持久化的 429 等待，避免重新授权绕过限流。
pub fn disable(root: &Path, _store: &ConfigStore, id: u64) -> Result<String, MonitorError> {
    let Some(_lock) = coordination::lock_monitor_if_exists(root)? else {
        return Ok(format!("账号 #{id} 未启用后台监控，无需撤销"));
    };
    let mut entries =
        coordination::load_authorizations_strict(root).ok_or(MonitorError::CorruptAuth)?;
    let before = entries.len();
    let runtime_provider = entries
        .iter()
        .find(|a| a.account_id == id && runtime::supports(a.provider))
        .map(|a| a.provider);
    // 按账号 ID 撤销所有旧服务记录，避免残留授权继续生效。
    entries.retain(|entry| entry.account_id != id);
    if entries.len() == before {
        runtime::forget(root, id)?;
        return Ok(format!("账号 #{id} 未启用后台监控，无需撤销"));
    }
    coordination::save_authorizations(root, &entries)?;
    runtime::forget(root, id)?;
    drop(_lock);
    if let Some(provider) = runtime_provider {
        crate::activity::clear_account(root, provider, id, true);
    }
    Ok(format!(
        "已撤销账号 #{id} 的后台监控授权，后续自动查询已停止"
    ))
}

fn format_line(
    account: Option<&Account>,
    account_id: u64,
    provider: Provider,
    generation: Option<u64>,
    schedule: Option<&AccountSchedule>,
    now_unix: i64,
) -> String {
    let mut fields = vec![
        format!("#{account_id}"),
        format!("provider={}", provider_segment(provider)),
    ];
    match account {
        Some(account) => {
            fields.push(format!("alias={}", account.alias));
            fields.push(format!(
                "enabled={}",
                if account.enabled { "yes" } else { "no" }
            ));
        }
        None => fields.push("account=missing".to_owned()),
    }
    match generation {
        Some(generation) => fields.push(format!("monitor=on generation={generation}")),
        None => fields.push("monitor=off".to_owned()),
    }
    if let Some(schedule) = schedule {
        fields.push(format!(
            "next_attempt={}",
            schedule
                .next_attempt_unix
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_owned())
        ));
        fields.push(format!("failures={}", schedule.failures));
        fields.push(format!(
            "paused={}",
            if schedule.paused_until_reauth {
                "yes"
            } else {
                "no"
            }
        ));
        if let Some(wait) = schedule.wait_seconds(now_unix) {
            fields.push(format!("wait_seconds={wait}"));
        }
    }
    fields.join(" ")
}

// A delay from another alias only affects the effective next attempt.
// Never attribute that alias's attempts or failures to the monitored account.
fn apply_service_wait(schedule: &mut AccountSchedule, until: Option<i64>) {
    if !schedule.paused_until_reauth
        && let Some(next) = &mut schedule.next_attempt_unix
        && let Some(until) = until
    {
        *next = (*next).max(until);
    }
}

/// 查看配置账号与授权/调度状态；不读取凭据、不联网。
pub fn list(
    root: &Path,
    store: &ConfigStore,
    now: &dyn Fn() -> i64,
) -> Result<String, MonitorError> {
    let config = store.load().ok();
    let entries =
        coordination::load_authorizations_strict(root).ok_or(MonitorError::CorruptAuth)?;
    let now_unix = now();
    let mut lines = Vec::new();
    let codex: std::collections::HashMap<_, _> = config
        .iter()
        .flat_map(|c| &c.accounts)
        .filter(|a| a.provider == Provider::Codex)
        .map(|a| (a.id, coordination::load_schedule(root, a.provider, a.id)))
        .collect();
    let codex_until = std::cell::LazyCell::new(|| {
        let legacy = codex
            .values()
            .flatten()
            .filter_map(AccountSchedule::rate_limit_deadline);
        coordination::active_codex_deadlines(root, legacy, || now_unix).max()
    });
    let schedule_for = |provider, id| {
        if provider != Provider::Codex {
            return coordination::load_schedule(root, provider, id);
        }
        let mut schedule = codex
            .get(&id)
            .cloned()
            .unwrap_or_else(|| coordination::load_schedule(root, provider, id))?;
        apply_service_wait(&mut schedule, *codex_until);
        Some(schedule)
    };
    if let Some(config) = &config {
        let mut accounts: Vec<&Account> = config.accounts.iter().collect();
        accounts.sort_by_key(|account| account.id);
        for account in accounts {
            let generation = entries
                .iter()
                .find(|entry| entry.provider == account.provider && entry.account_id == account.id)
                .map(|entry| entry.generation);
            let schedule = schedule_for(account.provider, account.id);
            lines.push(format_line(
                Some(account),
                account.id,
                account.provider,
                generation,
                schedule.as_ref(),
                now_unix,
            ));
        }
    }
    for entry in &entries {
        let known = config.as_ref().is_some_and(|config| {
            config
                .accounts
                .iter()
                .any(|account| account.provider == entry.provider && account.id == entry.account_id)
        });
        if !known {
            let schedule = schedule_for(entry.provider, entry.account_id);
            lines.push(format_line(
                None,
                entry.account_id,
                entry.provider,
                Some(entry.generation),
                schedule.as_ref(),
                now_unix,
            ));
        }
    }
    if lines.is_empty() {
        Ok("没有账号或监控授权".to_owned())
    } else {
        Ok(lines.join("\n"))
    }
}

fn config_matches(store: &ConfigStore, expected: &Config) -> bool {
    matches!(store.load(), Ok(current) if current == *expected)
}

fn schedule_snapshot(
    root: &Path,
    account: &Account,
    config: &Config,
    generation: u64,
    now: i64,
) -> AccountSchedule {
    let mut schedule = coordination::load_schedule(root, account.provider, account.id)
        .unwrap_or_else(|| AccountSchedule::new(generation, config.refresh_seconds, now));
    schedule.set_refresh_seconds(config.refresh_seconds);
    schedule.generation = generation;
    schedule
}

fn claude_failure(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    generation: u64,
    completed_now: i64,
) -> QueryResult {
    let Ok(_guard) = coordination::lock_monitor(root) else {
        return failure_result(root, account, "error");
    };
    if coordination::generation_for(root, account.provider, account.id) != Some(generation)
        || !config_matches(store, config)
    {
        return failure_result(root, account, "error");
    }
    let existing = cache::read_snapshot(root, account.provider, account.id);
    let old_success = existing
        .as_ref()
        .and_then(|snapshot| snapshot.last_success_unix);
    let old_metrics = existing
        .as_ref()
        .map(|snapshot| snapshot.metrics.clone())
        .unwrap_or_default();
    let snapshot = Snapshot {
        status: SnapshotStatus::Error,
        last_success_unix: old_success,
        last_attempt_unix: completed_now,
        metrics: old_metrics.clone(),
    };
    let mut committed = true;
    match cache::write_snapshot_locked(store, root, config, account.provider, account.id, snapshot)
    {
        Ok(WriteOutcome::Written) => {}
        Ok(WriteOutcome::ConfigChanged) => committed = false,
        Err(_) => {}
    }
    if committed {
        let mut schedule = schedule_snapshot(root, account, config, generation, completed_now);
        schedule.record(
            completed_now,
            AttemptOutcome::OtherFailure,
            jitter_for(account.id, completed_now),
        );
        let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
        records::record_diagnostic(
            root,
            account.provider,
            account.id,
            completed_now,
            agentmochi_core::history::DiagnosticOutcome::Error,
        );
    }
    QueryResult {
        status: "error".to_owned(),
        stale: true,
        last_success_unix: old_success,
        metrics: old_metrics,
    }
}

fn run_claude_background(
    root: &Path,
    store: &ConfigStore,
    config: &Config,
    account: &Account,
    generation: u64,
    now: &dyn Fn() -> i64,
) -> QueryResult {
    let claude::ClaudeRead {
        output,
        completed: completed_now,
        future,
    } = match claude::monitor_quota(root, account, config.refresh_seconds, now) {
        Ok(read) => read,
        Err(_) => return claude_failure(root, store, config, account, generation, now()),
    };
    if output.observed_at_unix.is_none() || future {
        if let Ok(_guard) = coordination::lock_monitor(root)
            && coordination::generation_for(root, account.provider, account.id) == Some(generation)
            && config_matches(store, config)
        {
            let mut schedule = schedule_snapshot(root, account, config, generation, completed_now);
            schedule.record_retry_later(completed_now);
            let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
        }
        return QueryResult {
            status: "waiting".to_owned(),
            stale: true,
            last_success_unix: None,
            metrics: Vec::new(),
        };
    }
    // 过期或非 ok 的本地样本不能当作新成功，也不能重置退避。
    if output.stale || output.status != "ok" {
        return claude_failure(root, store, config, account, generation, completed_now);
    }
    let metrics = quota_metrics(&output.details);
    let observed = output.observed_at_unix;
    let result = QueryResult {
        status: "ok".to_owned(),
        stale: false,
        last_success_unix: observed,
        metrics: metrics.clone(),
    };
    let Ok(_guard) = coordination::lock_monitor(root) else {
        return failure_result(root, account, "error");
    };
    if coordination::generation_for(root, account.provider, account.id) != Some(generation)
        || !config_matches(store, config)
    {
        return failure_result(root, account, "error");
    }
    let snapshot = Snapshot {
        status: SnapshotStatus::Ok,
        last_success_unix: observed,
        last_attempt_unix: completed_now,
        metrics,
    };
    match cache::write_snapshot_locked(store, root, config, account.provider, account.id, snapshot)
    {
        Ok(WriteOutcome::Written) => {
            let mut schedule = schedule_snapshot(root, account, config, generation, completed_now);
            schedule.record(completed_now, AttemptOutcome::Success, 0);
            let _ = coordination::save_schedule(root, account.provider, account.id, &schedule);
            let _ = records::record_success_dedup(
                root,
                account.provider,
                account.id,
                observed.unwrap_or(completed_now),
                completed_now,
                &result.metrics,
            );
            let fingerprint = coordination::config_fingerprint(config);
            let _ = coordination::write_result(
                root,
                account.provider,
                account.id,
                generation,
                &fingerprint,
                &result,
            );
            result
        }
        Ok(WriteOutcome::ConfigChanged) | Err(_) => failure_result(root, account, "error"),
    }
}

fn due_accounts(
    root: &Path,
    now: &dyn Fn() -> i64,
    codex_until: &mut Option<i64>,
) -> Vec<(Account, u64)> {
    let Ok(Some(config)) = load_config(&ConfigStore::new(root)) else {
        return Vec::new();
    };
    if config.accounts.is_empty() {
        return Vec::new();
    }
    let entries = coordination::load_authorizations(root);
    if entries.is_empty() {
        return Vec::new();
    }
    let now_unix = now();
    let mut due = Vec::new();
    for account in &config.accounts {
        if !account.enabled || !supported_provider(account.provider) {
            continue;
        }
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.provider == account.provider && entry.account_id == account.id)
        else {
            continue;
        };
        if entry.generation == 0
            || (account.provider == Provider::Codex && codex_until.is_some_and(|t| t > now_unix))
        {
            continue;
        }
        if let Some(mut schedule) = coordination::load_schedule(root, account.provider, account.id)
        {
            schedule.set_refresh_seconds(config.refresh_seconds);
            if !schedule.is_due(now_unix)
                || (runtime::supports(account.provider) && schedule.generation != entry.generation)
            {
                continue;
            }
            // A one-off query on another alias may extend the service delay.
            // Avoid polling its file every second. Dispatch rechecks under lock.
            if account.provider == Provider::Codex {
                *codex_until = coordination::codex_deadlines_excluding_account(
                    root,
                    &config,
                    account.id,
                    || now_unix,
                )
                .max();
                apply_service_wait(&mut schedule, *codex_until);
                if !schedule.is_due(now_unix) {
                    continue;
                }
            }
        } else if runtime::supports(account.provider) {
            // Missing runtime state requires fresh consent. Avoid a hot retry loop.
            continue;
        }
        due.push((account.clone(), entry.generation));
    }
    due.sort_by_key(|(account, _)| account.id);
    due
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickResult {
    pub account_id: u64,
    pub status: String,
}

/// 执行一轮到期的已授权账号查询。无配置或无授权时不创建目录、不发起请求。
pub fn run_due_accounts<T: Transport + Sync>(
    root: &Path,
    now: &(dyn Fn() -> i64 + Sync),
    transport: &T,
    max_concurrency: usize,
) -> Vec<TickResult> {
    let due = due_accounts_now(root, now);
    if due.is_empty() {
        return Vec::new();
    }
    let workers = max_concurrency.max(1).min(due.len());
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some((account, generation)) = due.get(index) else {
                        break;
                    };
                    let result = run_account_once(root, account, *generation, now, transport);
                    if let Ok(mut list) = results.lock() {
                        list.push(TickResult {
                            account_id: account.id,
                            status: result.status,
                        });
                    }
                }
            });
        }
    });
    let mut list = results.into_inner().unwrap_or_default();
    list.sort_by_key(|result| result.account_id);
    list
}

/// 读取配置与授权，返回到期账号及派发时的授权代次。无配置或无授权时不创建目录。
pub fn due_accounts_now(root: &Path, now: &dyn Fn() -> i64) -> Vec<(Account, u64)> {
    due_accounts(root, now, &mut None)
}

/// 轮转选取到期且不在途的账号，避免账号数超过并发上限时后面的账号长期饥饿。
pub fn select_round_robin(
    due: &[(Account, u64)],
    inflight: &std::collections::HashSet<u64>,
    cursor: &mut u64,
    limit: usize,
) -> Vec<(Account, u64)> {
    let mut ordered: Vec<&(Account, u64)> = due.iter().collect();
    ordered.sort_by_key(|(account, _)| account.id);
    let start = ordered
        .iter()
        .position(|(account, _)| account.id > *cursor)
        .unwrap_or(0);
    let mut picked = Vec::new();
    for offset in 0..ordered.len() {
        if picked.len() >= limit {
            break;
        }
        let (account, generation) = ordered[(start + offset) % ordered.len()];
        if inflight.contains(&account.id) {
            continue;
        }
        picked.push((account.clone(), *generation));
        *cursor = account.id;
    }
    picked
}

/// 执行单个到期账号。派发后先复查当前配置严格匹配派发账号与代次，再允许访问。
pub fn run_account_once<T: Transport + Sync>(
    root: &Path,
    account: &Account,
    generation: u64,
    now: &(dyn Fn() -> i64 + Sync),
    transport: &T,
) -> TickResult {
    let store = ConfigStore::new(root);
    let Ok(Some(config)) = load_config(&store) else {
        return TickResult {
            account_id: account.id,
            status: "skipped".to_owned(),
        };
    };
    let current = config
        .accounts
        .iter()
        .find(|candidate| candidate.id == account.id);
    if current != Some(account)
        || !account.enabled
        || !supported_provider(account.provider)
        || coordination::generation_for(root, account.provider, account.id) != Some(generation)
    {
        return TickResult {
            account_id: account.id,
            status: "skipped".to_owned(),
        };
    }
    let result = if runtime::supports(account.provider) {
        runtime::poll(root, &store, &config, account, generation, now, transport)
    } else if account.provider == Provider::ClaudeCode {
        run_claude_background(root, &store, &config, account, generation, now)
    } else {
        query_key_account(KeyQueryContext {
            root,
            store: &store,
            config: &config,
            account,
            transport: transport as &dyn Transport,
            authorization: QueryAuthorization::Background { generation },
            now,
            arrived_ns: coordination::now_ns(),
        })
        .result
    };
    TickResult {
        account_id: account.id,
        status: result.status,
    }
}

/// 面板动作队列上限；满时拒绝新动作，避免积压。
const ACTION_QUEUE_CAPACITY: usize = 16;

/// 在授权的首次 HTTP 查询时才创建客户端，手动和定时刷新共享。
#[derive(Default)]
struct LazyHttp(Mutex<Option<Arc<HttpTransport>>>);

impl LazyHttp {
    // Called only on blocking workers. A failed initialization leaves the
    // slot empty for the next authorized request. Never lock over network I/O.
    fn client(
        &self,
        init: impl FnOnce() -> Result<HttpTransport, TransportError>,
    ) -> Result<Arc<HttpTransport>, TransportError> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(client) = slot.as_ref() {
            return Ok(Arc::clone(client));
        }
        let client = Arc::new(init()?);
        *slot = Some(Arc::clone(&client));
        Ok(client)
    }
}

impl Transport for LazyHttp {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.client(HttpTransport::new)?.get(request)
    }
}

struct SharedTransport(Arc<dyn Transport + Send + Sync>);

impl Transport for SharedTransport {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.0.get(request)
    }
}

/// 托盘后台服务：单实例成功后启动，在独立线程运行 tokio 调度、摘要与动作队列，
/// 退出时停止并回收。
pub struct MonitorService {
    root: PathBuf,
    transport: Arc<SharedTransport>,
    scheduler_wake: Arc<tokio::sync::Notify>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    done: Option<std::sync::mpsc::Receiver<()>>,
    snapshot: Arc<RwLock<Publication>>,
    notice: Arc<Mutex<String>>,
    summary_stop: Arc<AtomicBool>,
    summary_wake: Option<SyncSender<()>>,
    summary_done: Option<std::sync::mpsc::Receiver<()>>,
    summary_handle: Option<JoinHandle<()>>,
    action_tx: Option<SyncSender<VerifiedRefresh>>,
    action_stop: Arc<AtomicBool>,
    action_done: Option<std::sync::mpsc::Receiver<()>>,
    action_handle: Option<JoinHandle<()>>,
    settings_tx: Option<SyncSender<Action>>,
    settings_stop: Arc<AtomicBool>,
    settings_done: Option<std::sync::mpsc::Receiver<()>>,
    settings_handle: Option<JoinHandle<()>>,
    refresh_pending: Arc<Mutex<HashSet<u64>>>,
    events: Arc<alert_queue::Pending>,
}

/// 摘要后台只读本地文件，按固定间隔刷新，退出时由通道立即唤醒。
const SUMMARY_REFRESH: Duration = Duration::from_millis(1_000);

impl MonitorService {
    pub fn new(root: PathBuf) -> Self {
        Self::with_transport(root, Arc::new(LazyHttp::default()))
    }

    /// 注入传输用于离线测试；生产路径使用固定地址的 HTTPS 传输。
    pub fn with_transport(root: PathBuf, transport: Arc<dyn Transport + Send + Sync>) -> Self {
        Self {
            root,
            transport: Arc::new(SharedTransport(transport)),
            scheduler_wake: Arc::new(tokio::sync::Notify::new()),
            stop: Arc::new(AtomicBool::new(false)),
            handle: None,
            done: None,
            snapshot: Arc::new(RwLock::new(Publication::new(TraySnapshot {
                panel: Panel::default(),
                settings: Settings::default(),
                refresh_seconds: 180,
            }))),
            notice: Arc::new(Mutex::new(String::new())),
            summary_stop: Arc::new(AtomicBool::new(false)),
            summary_wake: None,
            summary_done: None,
            summary_handle: None,
            action_tx: None,
            action_stop: Arc::new(AtomicBool::new(false)),
            action_done: None,
            action_handle: None,
            settings_tx: None,
            settings_stop: Arc::new(AtomicBool::new(false)),
            settings_done: None,
            settings_handle: None,
            refresh_pending: Arc::new(Mutex::new(HashSet::new())),
            events: Arc::new(alert_queue::Pending::default()),
        }
    }

    fn current(&self) -> std::sync::RwLockReadGuard<'_, Publication> {
        self.snapshot.read().unwrap_or_else(|e| e.into_inner())
    }

    /// 轻量摘要后台：只读本地配置、缓存快照与偏好，不联网、不读取凭据。
    fn spawn_summary(
        &mut self,
        ready: Box<dyn FnOnce() + Send>,
        privacy_changed: Box<dyn Fn() + Send>,
    ) {
        if self.summary_handle.is_some() {
            return;
        }
        let root = self.root.clone();
        let stop = Arc::clone(&self.summary_stop);
        let snapshot = Arc::clone(&self.snapshot);
        let notice = Arc::clone(&self.notice);
        // The reader always rebuilds from current state. One outstanding
        // signal covers a burst of writes, including a concurrent shutdown.
        let (wake_tx, wake_rx) = std::sync::mpsc::sync_channel(1);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        self.summary_wake = Some(wake_tx);
        self.summary_done = Some(done_rx);
        self.summary_handle = Some(std::thread::spawn(move || {
            let mut forecast_cache = crate::risk::ForecastCache::default();
            let mut first = Some(ready);
            loop {
                let published = Publication::refresh(&snapshot, || {
                    let text = match notice.lock() {
                        Ok(guard) => guard.clone(),
                        Err(poisoned) => poisoned.into_inner().clone(),
                    };
                    let settings = SettingsStore::new(&root).load_or_default();
                    let refresh_seconds = ConfigStore::new(&root)
                        .load()
                        .map(|config| config.refresh_seconds)
                        .unwrap_or(180);
                    let next = crate::panel::build_panel_with_cache(
                        &root,
                        crate::quota::now_unix(),
                        &text,
                        &settings,
                        &mut forecast_cache,
                    );
                    TraySnapshot {
                        panel: next,
                        settings,
                        refresh_seconds,
                    }
                });
                if let Some(changed) = published {
                    if let Some(signal) = first.take()
                        && !stop.load(Ordering::SeqCst)
                    {
                        signal();
                        // The reader applies retention itself. Physical cleanup
                        // should not delay the first usable taskbar summary.
                        if !stop.load(Ordering::SeqCst) {
                            let _ =
                                crate::settings::cleanup_history(&root, crate::quota::now_unix());
                        }
                    } else if changed && !stop.load(Ordering::SeqCst) {
                        privacy_changed();
                    }
                }
                match wake_rx.recv_timeout(SUMMARY_REFRESH) {
                    Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
            }
            let _ = done_tx.send(());
        }));
    }

    fn spawn(&mut self) {
        if self.handle.is_some() {
            return;
        }
        let root = self.root.clone();
        let stop = Arc::clone(&self.stop);
        let transport = Arc::clone(&self.transport);
        let events_slot = Arc::clone(&self.events);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let scheduler_wake = Arc::clone(&self.scheduler_wake);
        self.done = Some(done_rx);
        self.handle = Some(std::thread::spawn(move || {
            // All I/O tasks run on the bounded set of blocking workers.
            // The timer and completion bookkeeping can share this thread.
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => {
                    let _ = done_tx.send(());
                    return;
                }
            };
            runtime.block_on(async {
                let mut tasks: tokio::task::JoinSet<u64> = tokio::task::JoinSet::new();
                let mut inflight: HashSet<u64> = HashSet::new();
                let mut running = std::collections::HashMap::new();
                let mut cursor: u64 = 0;
                let mut codex_until = None;
                let mut next_update = std::time::Instant::now();
                while !stop.load(Ordering::SeqCst) {
                    // No extra resident worker or wake-up. Check the local opt-in
                    // at most once per 15 minutes. A network check is limited to daily.
                    if std::time::Instant::now() >= next_update {
                        next_update =
                            std::time::Instant::now() + std::time::Duration::from_secs(900);
                        if agentmochi_core::update::automatic_due(&root, crate::quota::now_unix()) {
                            let base = root.clone();
                            let stop = Arc::clone(&stop);
                            tasks.spawn_blocking(move || {
                                crate::updates::scheduled(&base, &stop);
                                0 // account IDs start at 1
                            });
                        }
                    }
                    reap_finished(&mut tasks, &mut running, &mut inflight);
                    if !stop.load(Ordering::SeqCst) && inflight.len() < MAX_CONCURRENT_ACCOUNTS {
                        let now = || crate::quota::now_unix();
                        let due = due_accounts(&root, &now, &mut codex_until);
                        let limit = MAX_CONCURRENT_ACCOUNTS - inflight.len();
                        let picked = select_round_robin(&due, &inflight, &mut cursor, limit);
                        for (account, generation) in picked {
                            inflight.insert(account.id);
                            let task_root = root.clone();
                            let task_transport = Arc::clone(&transport);
                            let task_stop = Arc::clone(&stop);
                            let task_events = Arc::clone(&events_slot);
                            let id = account.id;
                            let handle = tasks.spawn_blocking(move || {
                                if !task_stop.load(Ordering::SeqCst) {
                                    let now = || crate::quota::now_unix();
                                    let tick = run_account_once(
                                        &task_root,
                                        &account,
                                        generation,
                                        &now,
                                        task_transport.as_ref(),
                                    );
                                    if task_stop.load(Ordering::SeqCst)
                                        || tick.status == "skipped"
                                        || (runtime::supports(account.provider)
                                            && !matches!(tick.status.as_str(), "ok" | "needs_auth"))
                                        || coordination::generation_for(
                                            &task_root,
                                            account.provider,
                                            account.id,
                                        ) != Some(generation)
                                    {
                                        return account.id;
                                    }
                                    task_events.observe(&task_root, &account);
                                }
                                account.id
                            });
                            running.insert(handle.id(), id);
                        }
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(1), scheduler_wake.notified())
                        .await;
                }
                tasks.abort_all();
                while tasks.try_join_next().is_some() {}
            });
            runtime.shutdown_timeout(Duration::from_millis(500));
            let _ = done_tx.send(());
        }));
    }

    /// 刷新动作队列：在独立线程串行执行，慢网络不阻塞摘要与设置。
    fn spawn_actions(&mut self) {
        if self.action_handle.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<VerifiedRefresh>(ACTION_QUEUE_CAPACITY);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root = self.root.clone();
        let stop = Arc::clone(&self.action_stop);
        let pending = Arc::clone(&self.refresh_pending);
        let notice = Arc::clone(&self.notice);
        let wake = self.summary_wake.clone();
        let transport = Arc::clone(&self.transport);
        let events_slot = Arc::clone(&self.events);
        self.action_tx = Some(tx);
        self.action_done = Some(done_rx);
        self.action_handle = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                // stop() drops the sole sender, waking this thread without idle polling.
                let Ok(request) = rx.recv() else {
                    break;
                };
                let outcome = if stop.load(Ordering::SeqCst) {
                    RefreshOutcome::Skipped(account_message(
                        &request,
                        "服务正在退出，未刷新",
                        "AgentMochi is exiting. Refresh cancelled.",
                    ))
                } else {
                    execute_refresh(&root, transport.as_ref(), &request, &crate::quota::now_unix)
                };
                clear_pending(&pending, request.account.id);
                let message = match outcome {
                    RefreshOutcome::Skipped(reason) => reason,
                    RefreshOutcome::Attempted(message) => {
                        events_slot.observe(&root, &request.account);
                        message
                    }
                };
                publish_notice(&notice, wake.as_ref(), message);
            }
            let _ = done_tx.send(());
        }));
    }

    /// 设置队列：独立有界线程，即时写回本地偏好并唤醒摘要，不被刷新请求阻塞。
    fn spawn_settings(&mut self) {
        if self.settings_handle.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<Action>(ACTION_QUEUE_CAPACITY);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root = self.root.clone();
        let stop = Arc::clone(&self.settings_stop);
        let notice = Arc::clone(&self.notice);
        let wake = self.summary_wake.clone();
        let events = Arc::clone(&self.events);
        let snapshot = Arc::clone(&self.snapshot);
        self.settings_tx = Some(tx);
        self.settings_done = Some(done_rx);
        self.settings_handle = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                // stop() drops the sole sender, waking this thread without idle polling.
                let Ok(action) = rx.recv() else { break };
                let muted = match &action {
                    Action::MuteAlerts {
                        provider,
                        account_id,
                        ..
                    } => Some((*provider, *account_id)),
                    _ => None,
                };
                let privacy = action.edits_privacy();
                let message = apply_setting(&root, action);
                if privacy {
                    snapshot
                        .write()
                        .unwrap_or_else(|e| e.into_inner())
                        .completed();
                }
                if let Some((provider, id)) = muted {
                    events.dismiss(provider, id);
                }
                publish_notice(&notice, wake.as_ref(), message);
            }
            let _ = done_tx.send(());
        }));
    }

    fn set_notice(&self, message: String) {
        publish_notice(&self.notice, self.summary_wake.as_ref(), message);
    }

    fn enqueue_refresh(&self, request: VerifiedRefresh) -> bool {
        let Some(tx) = self.action_tx.as_ref() else {
            return false;
        };
        let id = request.account.id;
        let language = request.language;
        let inserted = self
            .refresh_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id);
        if !inserted {
            self.set_notice(account_message(
                &request,
                "正在刷新，已忽略重复请求",
                "A refresh is already in progress.",
            ));
            return false;
        }
        match tx.try_send(request) {
            Ok(()) => true,
            Err(err) => {
                clear_pending(&self.refresh_pending, id);
                if matches!(err, TrySendError::Full(_)) {
                    self.set_notice(localized(
                        language,
                        "操作队列已满，请稍后再试",
                        "The queue is full. Try again shortly.",
                    ));
                }
                false
            }
        }
    }
}

fn clear_pending(pending: &Mutex<HashSet<u64>>, id: u64) {
    pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

// Retain the task-to-account association until completion. A failed
// worker has no return value and must still release its concurrency slot.
fn reap_finished(
    tasks: &mut tokio::task::JoinSet<u64>,
    running: &mut std::collections::HashMap<tokio::task::Id, u64>,
    inflight: &mut HashSet<u64>,
) {
    while let Some(result) = tasks.try_join_next_with_id() {
        let id = match result {
            Ok((id, _)) => id,
            Err(error) => error.id(),
        };
        if let Some(account) = running.remove(&id) {
            inflight.remove(&account);
        }
    }
}

fn publish_notice(notice: &Mutex<String>, wake: Option<&SyncSender<()>>, message: String) {
    match notice.lock() {
        Ok(mut slot) => *slot = message,
        Err(poisoned) => *poisoned.into_inner() = message,
    }
    if let Some(wake) = wake {
        let _ = wake.try_send(());
    }
}

enum RefreshOutcome {
    Skipped(String),
    Attempted(String),
}

fn account_message(request: &VerifiedRefresh, zh: &str, en: &str) -> String {
    let id = request.account.id;
    if request.language.is_en() {
        format!("Account #{id} · {en}")
    } else {
        format!("账号 #{id} {zh}")
    }
}

/// 执行单账号刷新：执行前复核账号与配置完整相同且启用，确认闭包再校验一次，
/// 直接使用已校验的同一配置调用刷新路径，不再重新选择账号；限流、合并与历史
/// 写入沿用既有实现，不写入任何后台监控授权。
fn execute_refresh(
    root: &Path,
    transport: &SharedTransport,
    request: &VerifiedRefresh,
    now: &dyn Fn() -> i64,
) -> RefreshOutcome {
    let dispatched = &request.account;
    let language = request.language;
    // A previous request may have held the worker while the settings changed.
    if let Err(display) = check_panel_settings(root, language) {
        return RefreshOutcome::Skipped(settings_changed_message(display).into());
    }
    let store = ConfigStore::new(root);
    let config = match store.load() {
        Ok(config) => config,
        Err(_) => {
            return RefreshOutcome::Skipped(account_message(
                request,
                "无法读取本地配置，未刷新",
                "Could not read the local configuration. Refresh cancelled.",
            ));
        }
    };
    let current = config
        .accounts
        .iter()
        .find(|account| account.id == dispatched.id);
    if current != Some(dispatched) || !dispatched.enabled {
        return RefreshOutcome::Skipped(account_message(
            request,
            "已变更或未启用，未刷新",
            "This account changed or is disabled. Refresh cancelled.",
        ));
    }
    if crate::panel::refresh_confirmation(dispatched).is_none() {
        return RefreshOutcome::Skipped(refresh_notice(request, "unsupported"));
    }
    let transport: Option<&dyn Transport> = Some(transport);
    let confirm = |candidate: &Account| candidate == dispatched && candidate.enabled;
    let (report, _) = crate::refresh::refresh_validated_account(
        root,
        &store,
        &config,
        dispatched,
        transport,
        QueryAuthorization::Panel {
            confirm: &confirm,
            language,
        },
        now,
        coordination::now_ns(),
    );
    if report.status == "cancelled" {
        return RefreshOutcome::Skipped(
            report
                .reason
                .unwrap_or_else(|| settings_changed_message(language))
                .into(),
        );
    }
    let mut notice = refresh_notice(request, report.status);
    if matches!(report.status, "error" | "needs_auth")
        && let Some(reason) = report.reason
    {
        notice.push_str(if language.is_en() { ". " } else { "。" });
        notice.push_str(reason);
    }
    RefreshOutcome::Attempted(notice)
}

fn refresh_notice(request: &VerifiedRefresh, status: &str) -> String {
    let (zh, en) = match status {
        "ok" => ("刷新完成", "Refresh complete"),
        "waiting" => ("暂无新的本地样本", "No new local sample yet"),
        "expired" => ("样本已过期", "The local sample has expired"),
        "needs_auth" => ("需要重新授权", "Authorization required"),
        "disabled" => ("未启用，未刷新", "This account is disabled"),
        "unsupported" => (
            "暂不支持手动刷新",
            "Refresh is unavailable for this service",
        ),
        _ => ("刷新失败", "Refresh failed"),
    };
    account_message(request, zh, en)
}

/// 仅任务栏选择动作需要读取 summary.json，其他设置可以独立更新。
fn update_selection(root: &Path, edit: impl FnOnce(&mut Preferences) -> (bool, String)) -> String {
    let mut selection = crate::summary::load_preferences(root);
    let (changed, message) = edit(&mut selection);
    if changed && crate::summary::save_selection(root, &selection).is_err() {
        return "无法写入本地偏好".to_owned();
    }
    message
}

fn set_flag(flag: &mut bool, next: bool, on: &str, off: &str) -> (bool, String) {
    let changed = *flag != next;
    *flag = next;
    (changed, if next { on } else { off }.to_owned())
}

fn apply_setting(root: &Path, action: Action) -> String {
    match action {
        Action::SetPrivacy { enabled, language } => {
            if SettingsStore::new(root).set_privacy(enabled).is_err() {
                localized(
                    language,
                    "未能保存隐私模式，请重试",
                    "Could not save privacy mode. Try again.",
                )
            } else if enabled {
                localized(language, "隐私模式已开启", "Privacy mode on")
            } else {
                localized(language, "隐私模式已关闭", "Privacy mode off")
            }
        }
        Action::Pin(provider, pinned) => update_selection(root, |preferences| {
            let segment = provider_segment(provider);
            let pins = &mut preferences.pins;
            if pinned {
                if pins.contains(&provider) {
                    (false, format!("{segment} 已在置顶"))
                } else if pins.len() >= MAX_PINS {
                    (false, "最多置顶两家服务，未更换现有置顶".to_owned())
                } else {
                    pins.push(provider);
                    (true, format!("已置顶 {segment}"))
                }
            } else if let Some(index) = pins.iter().position(|p| *p == provider) {
                pins.remove(index);
                (true, format!("已取消置顶 {segment}"))
            } else {
                (false, format!("{segment} 未置顶"))
            }
        }),
        Action::Urgent(on) => update_selection(root, |preferences| {
            set_flag(
                &mut preferences.urgent_first,
                on,
                "告急优先已开启",
                "告急优先已关闭",
            )
        }),
        Action::Visible(visible) => update_selection(root, |preferences| {
            set_flag(
                &mut preferences.visible,
                visible,
                "任务栏用量已显示",
                "任务栏用量已隐藏",
            )
        }),
        Action::SelectViewAccount(account) => {
            let store = ConfigStore::new(root);
            let Ok(config) = store.load() else {
                return "无法读取本地配置".to_owned();
            };
            let Some(current) = config
                .accounts
                .iter()
                .find(|candidate| candidate.id == account.id)
            else {
                return format!("找不到账号 #{}", account.id);
            };
            if current != &account || !account.enabled {
                return format!("账号 #{} 已变更或未启用，未切换查看账号", account.id);
            }
            let language = SettingsStore::new(root).load_or_default().language;
            if SettingsStore::new(root)
                .update(|settings| {
                    settings.set_default_account(account.provider, account.id);
                })
                .is_err()
            {
                return "无法写入本地设置".to_owned();
            }
            localized(
                language,
                &format!("已切换查看账号为 #{}，第三方登录和计费不变。", account.id),
                &format!(
                    "Switched view account to #{}. Sign-in and billing are unchanged.",
                    account.id
                ),
            )
        }
        Action::ApplySettings(form) => {
            let language = form.language;
            match crate::settings::apply_settings_form(root, &form, crate::quota::now_unix()) {
                Ok(_) => localized(language, "设置已保存", "Settings saved"),
                Err(error) => format!("{error}"),
            }
        }
        Action::MuteAlerts {
            provider,
            account_id,
            seconds,
        } => {
            let language = SettingsStore::new(root).load_or_default().language;
            if crate::risk::mute_account(root, provider, account_id, seconds) {
                return localized(
                    language,
                    &format!("账号 #{account_id} 的提醒已静音"),
                    &format!("Alerts muted for account #{account_id}"),
                );
            }
            "无法写入本地提醒状态".to_owned()
        }
        Action::Refresh(_) => String::new(),
    }
}

impl agentmochi_windows::TrayBackground for MonitorService {
    fn session_reading(&self, reading: &str) {
        if crate::summary::accept_session(&self.root, reading, crate::quota::now_unix()) {
            self.accounts_changed();
        }
    }
    fn accounts_changed(&self) {
        if let Some(tx) = &self.summary_wake {
            let _ = tx.try_send(());
        }
    }
    fn account_creator(&self) -> Option<agentmochi_windows::AccountCreator> {
        let root = self.root.clone();
        let wake = self.summary_wake.clone();
        Some(Arc::new(move |provider, alias, key| {
            let account =
                crate::accounts::add_from_panel(&root, provider, alias.trim(), key).ok()?;
            if let Some(tx) = &wake {
                let _ = tx.try_send(());
            }
            Some(account.id)
        }))
    }
    fn dashboard_loader(&self) -> Option<agentmochi_ui::Loader> {
        let root = self.root.clone();
        let snapshot = Arc::clone(&self.snapshot);
        Some(Box::new(move || {
            let urgent: Vec<_> = snapshot
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .view
                .panel
                .rows
                .iter()
                .filter(|row| row.urgent)
                .map(|row| row.account.clone())
                .collect();
            crate::dashboard::load(&root, &urgent)
        }))
    }
    fn start(&mut self) {
        self.start_with_first_panel(Box::new(|| {}));
    }

    fn start_with_first_panel(&mut self, ready: Box<dyn FnOnce() + Send>) {
        self.start_with_panel_events(ready, Box::new(|| {}));
    }

    fn start_with_panel_events(
        &mut self,
        first: Box<dyn FnOnce() + Send>,
        privacy_changed: Box<dyn Fn() + Send>,
    ) {
        self.spawn_summary(first, privacy_changed);
        self.spawn();
        self.spawn_actions();
        self.spawn_settings();
    }

    fn menu_privacy(&self) -> Option<bool> {
        self.current().menu_privacy()
    }

    /// UI 只从内存取摘要，不等待文件或网络。
    fn summary(&self) -> Summary {
        self.current().view.panel.summary.clone()
    }

    fn snapshot(&self) -> TraySnapshot {
        self.current().view.clone()
    }

    fn panel(&self) -> Panel {
        self.current().view.panel.clone()
    }

    fn settings(&self) -> Settings {
        self.current().view.settings.clone()
    }

    fn refresh_seconds(&self) -> u32 {
        self.current().view.refresh_seconds
    }

    /// 非阻塞入队；重复刷新与队列满时返回 false 并给出简明提示。
    fn dispatch(&self, action: Action) -> bool {
        match action {
            Action::Refresh(consent) => {
                // Hold a single publication through the nonblocking enqueue. New privacy
                // writes and published panels cannot overtake this decision.
                let current = self.current();
                let Some(request) = consent.verify(&current.view, current.menu_privacy()) else {
                    return false;
                };
                self.enqueue_refresh(request)
            }
            action => {
                let Some(tx) = self.settings_tx.as_ref() else {
                    return false;
                };
                let muted = match &action {
                    Action::MuteAlerts {
                        provider,
                        account_id,
                        ..
                    } => Some((*provider, *account_id)),
                    _ => None,
                };
                // Mark an accepted write before the worker can acknowledge it. The
                // bounded channel never waits while the publication lock is held.
                let sent = if action.edits_privacy() {
                    let mut state = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
                    let sent = tx.try_send(action);
                    if sent.is_ok() {
                        state.queued();
                    }
                    sent
                } else {
                    tx.try_send(action)
                };
                match sent {
                    Ok(()) => {
                        // Drop even if the tray drains before the settings worker writes the mute.
                        if let Some((provider, id)) = muted {
                            self.events.dismiss(provider, id);
                        }
                        true
                    }
                    Err(TrySendError::Full(_)) => {
                        self.set_notice("设置队列已满，请稍后再试".to_owned());
                        false
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                }
            }
        }
    }

    fn stop(&mut self) {
        // 先停止调度、摘要、刷新与设置线程，再等待后台线程有界退出。
        self.stop.store(true, Ordering::SeqCst);
        self.scheduler_wake.notify_one();
        self.action_stop.store(true, Ordering::SeqCst);
        self.settings_stop.store(true, Ordering::SeqCst);
        self.summary_stop.store(true, Ordering::SeqCst);
        self.action_tx.take();
        self.settings_tx.take();
        if let Some(wake) = self.summary_wake.take() {
            let _ = wake.try_send(());
        }
        if let Some(done) = self.summary_done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
        if let Some(handle) = self.summary_handle.take()
            && handle.is_finished()
        {
            let _ = handle.join();
        }
        if let Some(done) = self.settings_done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
        if let Some(handle) = self.settings_handle.take()
            && handle.is_finished()
        {
            let _ = handle.join();
        }
        if let Some(done) = self.action_done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
        if let Some(handle) = self.action_handle.take()
            && handle.is_finished()
        {
            let _ = handle.join();
        }
        // 有界等待后台线程退出；超时则分离，避免阻塞 Win32 退出回调。
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
        if let Some(handle) = self.handle.take()
            && handle.is_finished()
        {
            let _ = handle.join();
        }
    }

    fn take_events(&self) -> Vec<(std::time::Instant, AlertChange)> {
        self.events.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::settings::Language;
    use agentmochi_windows::TrayBackground;

    fn set_privacy(enabled: bool) -> Action {
        Action::SetPrivacy {
            enabled,
            language: Language::ZhCn,
        }
    }

    #[test]
    fn lazy_transport_retries_init_and_shares_one_client() {
        let lazy = LazyHttp::default();
        assert!(lazy.client(|| Err(TransportError::Network)).is_err());
        let client = lazy.client(HttpTransport::new).unwrap();
        let second = lazy.client(|| panic!("unexpected second client")).unwrap();
        assert!(Arc::ptr_eq(&client, &second));
    }

    #[test]
    fn no_http_without_authorization_and_no_queue_backlog() {
        let tmp = tempfile::tempdir().unwrap();
        let http = Arc::new(LazyHttp::default());
        let mut service =
            MonitorService::with_transport(tmp.path().join("AgentMochi"), http.clone());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        service.summary_wake = Some(tx);
        for _ in 0..1_000 {
            service.accounts_changed();
        }
        assert_eq!(rx.try_iter().count(), 1);
        let (ready, signal) = std::sync::mpsc::channel();
        service.start_with_first_panel(Box::new(move || ready.send(()).unwrap()));
        signal.recv_timeout(Duration::from_secs(5)).unwrap();
        service.stop();
        assert!(http.0.lock().unwrap().is_none());
    }

    #[test]
    fn unrelated_draft_edits_cannot_restore_old_privacy() {
        use agentmochi_core::settings::SettingsForm;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = SettingsStore::new(root);
        for enabled in [true, false] {
            let mut draft = SettingsForm::from_parts(
                &store.load().unwrap(),
                &crate::summary::load_preferences(root),
                180,
            );
            assert_ne!(draft.privacy, enabled);
            draft.privacy_write = agentmochi_core::settings::PrivacyWrite::Keep;
            draft.alert_position.x = if enabled { 200 } else { 800 };
            apply_setting(root, set_privacy(enabled));
            assert_eq!(store.privacy(), enabled);
            let updated =
                crate::settings::apply_settings_form(root, &draft, crate::quota::now_unix())
                    .unwrap();
            assert_eq!(updated.privacy, enabled);
            assert_eq!(store.load().unwrap().alerts.position, draft.alert_position);
            assert_eq!(store.privacy(), enabled);
        }
        let mut explicit = SettingsForm::from_parts(
            &store.load().unwrap(),
            &crate::summary::load_preferences(root),
            180,
        );
        explicit.privacy = true;
        crate::settings::apply_settings_form(root, &explicit, crate::quota::now_unix()).unwrap();
        assert!(store.privacy());
    }

    #[test]
    fn failed_privacy_updates_do_not_claim_success_or_leak_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("settings.lock")).unwrap();
        let message = apply_setting(root, set_privacy(true));
        assert_eq!(message, "未能保存隐私模式，请重试");
        let en = Action::SetPrivacy {
            enabled: true,
            language: Language::EnUs,
        };
        assert_eq!(
            apply_setting(root, en),
            "Could not save privacy mode. Try again."
        );
        assert!(!SettingsStore::new(root).privacy());
        let service = MonitorService::new(root.to_owned());
        assert!(!service.dispatch(set_privacy(true)));
        assert!(!SettingsStore::new(root).privacy());
    }

    fn start_and_wait_for_panel(service: &mut MonitorService) -> std::sync::mpsc::Receiver<()> {
        let (ready, signal) = std::sync::mpsc::channel();
        let (published, changed) = std::sync::mpsc::channel();
        assert_eq!(service.menu_privacy(), None);
        service.start_with_panel_events(
            Box::new(move || ready.send(()).unwrap()),
            Box::new(move || published.send(()).unwrap()),
        );
        signal.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(service.menu_privacy(), Some(false));
        changed
    }

    #[test]
    fn waiting_for_disk_or_a_failed_save_never_confirms_the_requested_value() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut service = MonitorService::new(root.to_owned());
        let changed = start_and_wait_for_panel(&mut service);
        let timeout = Duration::from_secs(5);
        let path = root.join("settings.lock");
        let store = SettingsStore::new(root);
        let lock = store.writer().unwrap();
        assert!(service.dispatch(set_privacy(true)));
        assert_eq!(service.menu_privacy(), None);
        // A stalled privacy write must not freeze an unrelated panel refresh.
        service.set_notice("fresh reading".into());
        let start = std::time::Instant::now();
        while service.current().view.panel.notice != "fresh reading" {
            assert!(start.elapsed() < timeout, "snapshot did not refresh");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(service.menu_privacy(), None);
        assert!(!service.snapshot().settings.privacy);
        assert!(changed.try_recv().is_err());
        drop(lock);
        changed.recv_timeout(timeout).unwrap();
        assert_eq!(service.menu_privacy(), Some(true));

        // A directory at the lock path forces the following write to fail.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(path).unwrap();
        assert!(service.dispatch(set_privacy(false)));
        changed.recv_timeout(timeout).unwrap();
        assert_eq!(service.menu_privacy(), Some(true));
        assert!(store.privacy());
        service.stop();
    }

    #[test]
    fn privacy_and_rows_are_published_together_on_every_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let alias = "MochiPrivateFixture";
        crate::accounts::add(root, &ConfigStore::new(root), Provider::Kimi, alias, true).unwrap();
        let settings = SettingsStore::new(root);
        let http = Arc::new(LazyHttp::default());
        let mut service = MonitorService::with_transport(root.to_owned(), http.clone());
        let changed = start_and_wait_for_panel(&mut service);
        let config_bytes = std::fs::read(ConfigStore::new(root).path()).unwrap();
        for enabled in [true, false, true] {
            assert!(service.dispatch(set_privacy(enabled)));
            changed.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(service.menu_privacy(), Some(enabled));
            let snap = service.snapshot();
            let row = &snap.panel.rows[0];
            assert_eq!(snap.settings.privacy, row.private);
            if row.private {
                assert_ne!(row.public_alias(), alias);
                assert!(!row.lines.iter().any(|line| line.contains(alias)));
                assert!(
                    !row.confirmation
                        .as_deref()
                        .unwrap_or_default()
                        .contains(alias)
                );
                assert!(!format!("{:?}", row.hover).contains(alias));
            } else {
                assert_eq!(row.public_alias(), alias);
            }
            assert_eq!(row.private, enabled);
        }
        service.stop();
        assert!(settings.privacy());
        assert_eq!(
            config_bytes,
            std::fs::read(ConfigStore::new(root).path()).unwrap()
        );
        assert!(!root.join("summary.json").exists());
        assert!(http.0.lock().unwrap().is_none());
    }

    #[test]
    fn panicked_and_successful_tasks_both_release_slots() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut tasks = tokio::task::JoinSet::new();
            let failed = tasks.spawn_blocking(|| -> u64 { panic!("synthetic failure") });
            let done = tasks.spawn_blocking(|| 2u64);
            let mut running = std::collections::HashMap::from([(failed.id(), 1), (done.id(), 2)]);
            let mut inflight = HashSet::from([1, 2, 3]);
            tokio::time::timeout(Duration::from_secs(5), async {
                while !tasks.is_empty() {
                    reap_finished(&mut tasks, &mut running, &mut inflight);
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            assert!(running.is_empty());
            assert_eq!(inflight, HashSet::from([3]));
        });
    }

    #[test]
    fn shutdown_during_first_panel_skips_cleanup_and_can_be_repeated() {
        let tmp = tempfile::tempdir().unwrap();
        let history = crate::settings::history_store(tmp.path());
        let now = crate::quota::now_unix();
        history
            .record_sample(
                Provider::Kimi,
                1,
                now - 400 * 86_400,
                r#"[{"kind":"balance","currency":"CNY","available":"9"}]"#,
            )
            .unwrap();
        let mut service = MonitorService::new(tmp.path().to_owned());
        let stop = Arc::clone(&service.summary_stop);
        let (ready, signal) = std::sync::mpsc::sync_channel(0);
        service.spawn_summary(
            Box::new(move || {
                // Close during the callback, before the worker considers disk cleanup.
                stop.store(true, Ordering::SeqCst);
                ready.send(()).unwrap();
            }),
            Box::new(|| {}),
        );
        // Queue the wake before releasing the callback. The first stop must
        // reap a finished worker and the second must see no worker.
        service.summary_wake.as_ref().unwrap().send(()).unwrap();
        let worker = service.summary_handle.as_ref().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut published = false;
        while !worker.is_finished() {
            assert!(std::time::Instant::now() < deadline);
            published |= signal.try_recv().is_ok();
            std::thread::yield_now();
        }
        assert!(published);
        service.summary_done.as_ref().unwrap().try_recv().unwrap();
        service.stop();
        service.stop();
        assert!(service.summary_handle.is_none() && service.summary_done.is_none());
        assert_eq!(history.cleanup(now).unwrap(), 1);
    }

    #[test]
    fn stopping_suppresses_late_first_panel() {
        let tmp = tempfile::tempdir().unwrap();
        let mut service = MonitorService::new(tmp.path().join("AgentMochi"));
        // Reproduce shutdown winning the race with the first local read.
        service.summary_stop.store(true, Ordering::SeqCst);
        let (tx, rx) = std::sync::mpsc::channel();
        service.spawn_summary(Box::new(move || tx.send(()).unwrap()), Box::new(|| {}));
        service.stop();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
