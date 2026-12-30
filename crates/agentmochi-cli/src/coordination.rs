//! 本地协调：监控授权、调度状态与在途结果标记。
//!
//! 全部位于 %APPDATA% 下的 AgentMochi 私有目录，只保存服务、内部账号 ID、代次与
//! 安全指标，不保存别名、路径、凭据或上游文本。读取时按不可信输入校验。

use agentmochi_core::{config::Config, model::Provider, scheduler::AccountSchedule};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    cache::{self, provider_segment},
    report::SafeMetric,
};

pub const AUTH_SCHEMA_VERSION: u32 = 1;
pub const SCHEDULE_SCHEMA_VERSION: u32 = 1;
pub const MARKER_SCHEMA_VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_AUTHORIZATIONS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    pub provider: Provider,
    pub account_id: u64,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthFile {
    schema_version: u32,
    authorizations: Vec<Authorization>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleFile {
    schema_version: u32,
    provider: Provider,
    account_id: u64,
    schedule: AccountSchedule,
}

fn monitor_dir(root: &Path) -> PathBuf {
    root.join("monitor")
}

pub fn auth_path(root: &Path) -> PathBuf {
    monitor_dir(root).join("authorizations.json")
}

fn schedule_path(root: &Path, provider: Provider, account_id: u64) -> PathBuf {
    monitor_dir(root)
        .join("schedules")
        .join(provider_segment(provider))
        .join(format!("{account_id}.json"))
}

pub fn marker_path(root: &Path, provider: Provider, account_id: u64) -> PathBuf {
    root.join("coordination")
        .join(provider_segment(provider))
        .join(format!("{account_id}.json"))
}

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_FILE_BYTES).then_some(bytes)
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// 串行化监控授权文件的读改写；只在用户执行 monitor 命令时创建目录。
pub fn lock_monitor(root: &Path) -> io::Result<File> {
    lock_file(root, "monitor.lock")
}

/// Serialize Codex requests across aliases. Acquire before the account lock.
/// Standalone program checks without a monitor directory stay read-only.
pub(crate) fn lock_codex(root: &Path) -> io::Result<File> {
    lock_file(root, "codex.lock")
}

pub(crate) fn lock_codex_if_exists(root: &Path) -> io::Result<Option<File>> {
    monitor_dir(root)
        .try_exists()?
        .then(|| lock_codex(root))
        .transpose()
}

fn lock_file(root: &Path, name: &str) -> io::Result<File> {
    let dir = monitor_dir(root);
    fs::create_dir_all(&dir)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(name))?;
    file.lock()?;
    Ok(file)
}

/// 仅在监控目录已存在时加锁，避免普通刷新为未授权账号创建监控数据。
pub fn lock_monitor_if_exists(root: &Path) -> io::Result<Option<File>> {
    if !monitor_dir(root).exists() {
        return Ok(None);
    }
    lock_monitor(root).map(Some)
}

fn valid_authorizations(entries: &[Authorization]) -> bool {
    if entries.len() > MAX_AUTHORIZATIONS {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    entries.iter().all(|entry| {
        entry.account_id > 0
            && entry.generation > 0
            && seen.insert((provider_segment(entry.provider), entry.account_id))
    })
}

fn parse_auth(bytes: &[u8]) -> Option<Vec<Authorization>> {
    let file: AuthFile = serde_json::from_slice(bytes).ok()?;
    if file.schema_version != AUTH_SCHEMA_VERSION || !valid_authorizations(&file.authorizations) {
        return None;
    }
    Some(file.authorizations)
}

/// 缺失视为空授权；文件损坏返回 None，供 monitor 命令提示而不覆盖。
pub fn load_authorizations_strict(root: &Path) -> Option<Vec<Authorization>> {
    match fs::read(auth_path(root)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Vec::new()),
        Ok(bytes) => parse_auth(&bytes),
        Err(_) => None,
    }
}

/// 后台调度读取：缺失或损坏都视为没有授权，不创建任何目录。
pub fn load_authorizations(root: &Path) -> Vec<Authorization> {
    read_bounded(&auth_path(root))
        .and_then(|bytes| parse_auth(&bytes))
        .unwrap_or_default()
}

pub fn save_authorizations(root: &Path, entries: &[Authorization]) -> io::Result<()> {
    if !valid_authorizations(entries) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "authorization"));
    }
    let file = AuthFile {
        schema_version: AUTH_SCHEMA_VERSION,
        authorizations: entries.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "authorization"))?;
    atomic_write(&auth_path(root), &bytes)
}

pub fn generation_for(root: &Path, provider: Provider, account_id: u64) -> Option<u64> {
    load_authorizations(root)
        .into_iter()
        .find(|entry| entry.provider == provider && entry.account_id == account_id)
        .map(|entry| entry.generation)
}

/// 调度按账号独立持久化，不随授权代次失效，确保 429 等待不能被重新授权绕过。
pub fn load_schedule(root: &Path, provider: Provider, account_id: u64) -> Option<AccountSchedule> {
    let bytes = read_bounded(&schedule_path(root, provider, account_id))?;
    let file: ScheduleFile = serde_json::from_slice(&bytes).ok()?;
    if file.schema_version != SCHEDULE_SCHEMA_VERSION
        || file.provider != provider
        || file.account_id != account_id
        || !file.schedule.is_valid()
    {
        return None;
    }
    Some(file.schedule)
}

// Aliases use the same local Codex session. Keep the service deadline even
// when the account that hit the limit is removed or its grant is revoked.
fn saved_codex_deadline(root: &Path) -> Option<i64> {
    let bytes = read_bounded(&monitor_dir(root).join("codex-retry-until"))?;
    serde_json::from_slice::<i64>(&bytes)
        .ok()
        .filter(|&deadline| deadline > 0)
}

pub(crate) fn codex_deadlines_excluding_account(
    root: &Path,
    config: &Config,
    excluded_account_id: u64,
    now: impl FnOnce() -> i64,
) -> impl Iterator<Item = i64> {
    // Upgrades can still have a wait stored only under another alias.
    // Do not reread the schedule the caller is already checking.
    let legacy = config
        .accounts
        .iter()
        .filter(move |a| a.provider == Provider::Codex && a.id != excluded_account_id)
        .filter_map(move |a| load_schedule(root, Provider::Codex, a.id)?.rate_limit_deadline());
    active_codex_deadlines(root, legacy, now)
}

pub(crate) fn active_codex_deadlines(
    root: &Path,
    legacy: impl Iterator<Item = i64>,
    now: impl FnOnce() -> i64,
) -> impl Iterator<Item = i64> {
    // A rollback can leave a newer deadline in an older client's per-alias file.
    // Queries can stop at the first wait. Scheduling and display need the latest.
    let now = std::cell::LazyCell::new(now);
    saved_codex_deadline(root)
        .into_iter()
        .chain(legacy)
        .filter(move |&until| until > *now)
}

// Call before taking the monitor lock, in the same order as a refresh.
pub(crate) fn preserve_codex_limit_before_delete(
    root: &Path,
    account_id: u64,
    now: i64,
) -> io::Result<()> {
    if let Some(schedule) = load_schedule(root, Provider::Codex, account_id)
        && schedule.manual_rate_limit_wait(now).is_some()
    {
        let _service = lock_codex(root)?;
        save_codex_limit(root, &schedule)?;
    }
    Ok(())
}

pub(crate) fn save_codex_limit(root: &Path, schedule: &AccountSchedule) -> io::Result<()> {
    let Some(until) = schedule.rate_limit_deadline() else {
        return Ok(());
    };
    if saved_codex_deadline(root).is_some_and(|old| old >= until) {
        return Ok(());
    }
    atomic_write(
        &monitor_dir(root).join("codex-retry-until"),
        until.to_string().as_bytes(),
    )
}

pub fn save_schedule(
    root: &Path,
    provider: Provider,
    account_id: u64,
    schedule: &AccountSchedule,
) -> io::Result<()> {
    let file = ScheduleFile {
        schema_version: SCHEDULE_SCHEMA_VERSION,
        provider,
        account_id,
        schedule: schedule.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "schedule"))?;
    atomic_write(&schedule_path(root, provider, account_id), &bytes)
}

pub fn remove_schedule(root: &Path, provider: Provider, account_id: u64) {
    let _ = fs::remove_file(schedule_path(root, provider, account_id));
}

pub fn remove_marker(root: &Path, provider: Provider, account_id: u64) {
    let _ = fs::remove_file(marker_path(root, provider, account_id));
}

/// 一次查询的对外结果（不含别名与账号标签），可在并发调用间共享。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryResult {
    pub status: String,
    pub stale: bool,
    pub last_success_unix: Option<i64>,
    pub metrics: Vec<SafeMetric>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkerFile {
    schema_version: u32,
    provider: Provider,
    account_id: u64,
    generation: u64,
    config_fingerprint: String,
    completed_at_ns: u64,
    result: QueryResult,
}

fn result_is_valid(provider: Provider, result: &QueryResult) -> bool {
    let status_ok = matches!(
        result.status.as_str(),
        "ok" | "error" | "needs_auth" | "unsupported"
    );
    if !status_ok || result.last_success_unix.is_some_and(|value| value < 0) {
        return false;
    }
    if !cache::metrics_valid(provider, &result.metrics) {
        return false;
    }
    match result.status.as_str() {
        "ok" => !result.metrics.is_empty() && result.last_success_unix.is_some(),
        _ => result.last_success_unix.is_some() == !result.metrics.is_empty(),
    }
}

/// 读取并校验最近完成结果。仅当该结果完成于本次调用开始之后才复用。
pub fn reusable_result(
    root: &Path,
    provider: Provider,
    account_id: u64,
    generation: u64,
    fingerprint: &str,
    arrived_ns: u64,
) -> Option<QueryResult> {
    let bytes = read_bounded(&marker_path(root, provider, account_id))?;
    let marker: MarkerFile = serde_json::from_slice(&bytes).ok()?;
    if marker.schema_version != MARKER_SCHEMA_VERSION
        || marker.provider != provider
        || marker.account_id != account_id
        || marker.generation != generation
        || marker.config_fingerprint != fingerprint
        || marker.completed_at_ns < arrived_ns
        || !result_is_valid(provider, &marker.result)
    {
        return None;
    }
    Some(marker.result)
}

pub fn write_result(
    root: &Path,
    provider: Provider,
    account_id: u64,
    generation: u64,
    fingerprint: &str,
    result: &QueryResult,
) -> io::Result<()> {
    if !result_is_valid(provider, result) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "result"));
    }
    let marker = MarkerFile {
        schema_version: MARKER_SCHEMA_VERSION,
        provider,
        account_id,
        generation,
        config_fingerprint: fingerprint.to_owned(),
        completed_at_ns: now_ns(),
        result: result.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&marker)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "result"))?;
    atomic_write(&marker_path(root, provider, account_id), &bytes)
}

pub fn config_fingerprint(config: &Config) -> String {
    let bytes = serde_json::to_vec(config).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

pub fn now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
