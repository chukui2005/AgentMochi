//! 快照按账号与服务隔离，只存类型化安全字段。
//!
//! 调用方在确认后获取账号锁，并在同一把锁内完成配置校验、解密请求与原子写回；
//! 本模块的 `write_snapshot_locked` 不再加锁，避免嵌套锁。写入前复查配置未变；
//! 读取只打开文件，不创建目录或锁文件。成功与失败状态都会保存，失败保留旧成功
//! 时间与指标，直到下一次成功刷新恢复。

use agentmochi_adapters::{BalanceMetric, Currency, Decimal, GlmKind, safe_reset};
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::Provider,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::report::{CliMetric, MAX_METRICS, SafeMetric};

const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;
const MAX_LIMIT_ID_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotStatus {
    Ok,
    Error,
    NeedsAuth,
}

impl SnapshotStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::NeedsAuth => "needs_auth",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotFile {
    schema_version: u32,
    provider: Provider,
    account_id: u64,
    status: SnapshotStatus,
    last_success_unix: Option<i64>,
    last_attempt_unix: i64,
    metrics: Vec<SafeMetric>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub status: SnapshotStatus,
    pub last_success_unix: Option<i64>,
    pub last_attempt_unix: i64,
    pub metrics: Vec<SafeMetric>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written,
    ConfigChanged,
}

/// 账号锁守卫；进程退出或 drop 时释放。
pub struct AccountLock {
    _file: File,
}

/// 服务在目录与校验中使用的固定 ASCII 名称。
pub fn provider_segment(provider: Provider) -> &'static str {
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

fn snapshot_dir(root: &Path, provider: Provider) -> PathBuf {
    root.join("snapshots").join(provider_segment(provider))
}

fn snapshot_path(root: &Path, provider: Provider, account_id: u64) -> PathBuf {
    snapshot_dir(root, provider).join(format!("{account_id}.json"))
}

fn lock_path(root: &Path, provider: Provider, account_id: u64) -> PathBuf {
    snapshot_dir(root, provider).join(format!("{account_id}.lock"))
}

/// 撤销监控时只清理指定 Codex 的自动快照，保留调用方正持有的账号锁。
pub(crate) fn clear_codex_snapshot(root: &Path, account_id: u64) -> io::Result<()> {
    match fs::remove_file(snapshot_path(root, Provider::Codex, account_id)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// 删除指定账号的快照与账号锁文件；其他账号不受影响。
pub fn remove_account_cache(root: &Path, provider: Provider, account_id: u64) -> io::Result<()> {
    for path in [
        snapshot_path(root, provider, account_id),
        lock_path(root, provider, account_id),
    ] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn read_bounded(file: &mut File) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_SNAPSHOT_BYTES).then_some(bytes)
}

// An unsuccessful Copilot enrollment must not replace a prior one-off snapshot.
// Caller holds the account lock until the grant is committed or rolled back.
pub(crate) fn backup_copilot_snapshot(
    root: &Path,
    id: u64,
) -> io::Result<impl FnOnce() -> io::Result<()> + use<>> {
    let path = snapshot_path(root, Provider::GithubCopilot, id);
    let previous = match File::open(&path) {
        Ok(mut file) => Some(read_bounded(&mut file).ok_or(io::ErrorKind::InvalidData)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok(move || match previous {
        Some(bytes) => atomic_write(&path, &bytes),
        None => match fs::remove_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    })
}

fn valid_limit_id(raw: &str) -> bool {
    let value = raw.trim();
    !value.is_empty()
        && value.len() <= MAX_LIMIT_ID_LEN
        && value == raw
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn in_percent(value: Decimal) -> bool {
    (Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&value)
}

fn non_negative(value: Option<i64>) -> bool {
    value.is_none_or(|number| number >= 0)
}

pub(crate) fn valid_metric(metric: &SafeMetric) -> bool {
    match metric {
        SafeMetric::Balance(metric) => match metric {
            BalanceMetric::Balance(amount) => {
                amount.available.is_some()
                    || amount.granted.is_some()
                    || amount.topped_up.is_some()
                    || amount.cash.is_some()
                    || amount.voucher.is_some()
            }
            BalanceMetric::KeyLimit(info) => {
                (info.limit.is_some() || info.remaining.is_some() || info.used.is_some())
                    && info.reset.as_deref().is_none_or(valid_reset)
            }
            BalanceMetric::Credits(info) => info.total.is_some() || info.used.is_some(),
        },
        SafeMetric::Glm(limit) => {
            let percent_ok = limit.percentage.is_none_or(in_percent);
            let has_usage = limit.percentage.is_some()
                || limit.current_value.is_some()
                || limit.total.is_some();
            let kind_ok = match limit.kind {
                GlmKind::TokensLimit => limit.current_value.is_none() && limit.total.is_none(),
                GlmKind::TimeLimit => true,
            };
            percent_ok
                && has_usage
                && kind_ok
                && non_negative(limit.unit)
                && non_negative(limit.number)
                && non_negative(limit.reset_at_unix)
                && non_negative(limit.current_value)
                && non_negative(limit.total)
        }
        SafeMetric::Copilot(limit) => limit.valid(),
        SafeMetric::Cli(CliMetric::Quota {
            limit_id,
            duration_minutes,
            reset_at_unix,
            used_percent,
            remaining_percent,
            ..
        }) => {
            valid_limit_id(limit_id)
                && duration_minutes.is_none_or(|value| value > 0)
                && non_negative(*reset_at_unix)
                && used_percent.is_none_or(in_percent)
                && remaining_percent.is_none_or(in_percent)
        }
        SafeMetric::Cli(CliMetric::CodexCredits { limit_id, .. }) => valid_limit_id(limit_id),
    }
}

/// 只接受解析阶段允许的周期关键字或严格 UTC 时间戳，拒绝任意文本。
fn valid_reset(value: &str) -> bool {
    safe_reset(value).as_deref() == Some(value)
}

/// 按服务限定快照和协调标记的指标类型，拒绝跨服务混入。
fn provider_accepts(provider: Provider, metrics: &[SafeMetric]) -> bool {
    match provider {
        Provider::Deepseek | Provider::Kimi => metrics
            .iter()
            .all(|metric| matches!(metric, SafeMetric::Balance(BalanceMetric::Balance(_)))),
        Provider::Openrouter => metrics.iter().all(|metric| match metric {
            SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => info.currency == Currency::Usd,
            _ => false,
        }),
        Provider::Glm => metrics
            .iter()
            .all(|metric| matches!(metric, SafeMetric::Glm(_))),
        Provider::GithubCopilot => metrics
            .iter()
            .all(|metric| matches!(metric, SafeMetric::Copilot(_))),
        Provider::ClaudeCode => metrics
            .iter()
            .all(|metric| matches!(metric, SafeMetric::Cli(CliMetric::Quota { .. }))),
        Provider::Codex => metrics
            .iter()
            .all(|metric| matches!(metric, SafeMetric::Cli(_))),
        _ => false,
    }
}

/// 供协调标记等复用：指标数量、服务匹配与字段范围全部有效。
pub fn metrics_valid(provider: Provider, metrics: &[SafeMetric]) -> bool {
    metrics.len() <= MAX_METRICS
        && provider_accepts(provider, metrics)
        && metrics.iter().all(valid_metric)
}

fn validate_parts(
    provider: Provider,
    status: SnapshotStatus,
    last_success_unix: Option<i64>,
    last_attempt_unix: i64,
    metrics: &[SafeMetric],
) -> bool {
    if last_attempt_unix < 0 || last_success_unix.is_some_and(|value| value < 0) {
        return false;
    }
    if metrics.len() > MAX_METRICS
        || !provider_accepts(provider, metrics)
        || !metrics.iter().all(valid_metric)
    {
        return false;
    }
    match status {
        SnapshotStatus::Ok => !metrics.is_empty() && last_success_unix.is_some(),
        SnapshotStatus::Error | SnapshotStatus::NeedsAuth => {
            last_success_unix.is_some() == !metrics.is_empty()
        }
    }
}

/// 读取指定账号与服务的快照。文件缺失、损坏、跨服务、空成功或字段异常时返回 None。
pub fn read_snapshot(root: &Path, provider: Provider, account_id: u64) -> Option<Snapshot> {
    let mut file = File::open(snapshot_path(root, provider, account_id)).ok()?;
    // Codex 手动查询只在托盘内存中展示。撤销监控或授权文件损坏后，
    // 即便磁盘上仍残留自动监控快照，也不能再读取它。
    if provider == Provider::Codex {
        crate::coordination::generation_for(root, provider, account_id)?;
    }
    let bytes = read_bounded(&mut file)?;
    let stored: SnapshotFile = serde_json::from_slice(&bytes).ok()?;
    if stored.schema_version != SNAPSHOT_SCHEMA_VERSION
        || stored.provider != provider
        || stored.account_id != account_id
    {
        return None;
    }
    if !validate_parts(
        provider,
        stored.status,
        stored.last_success_unix,
        stored.last_attempt_unix,
        &stored.metrics,
    ) {
        return None;
    }
    Some(Snapshot {
        status: stored.status,
        last_success_unix: stored.last_success_unix,
        last_attempt_unix: stored.last_attempt_unix,
        metrics: stored.metrics,
    })
}

/// 获取按账号与服务隔离的写锁。调用方需在同一锁内完成校验、请求与写回。
pub fn lock_account(root: &Path, provider: Provider, account_id: u64) -> io::Result<AccountLock> {
    fs::create_dir_all(snapshot_dir(root, provider))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path(root, provider, account_id))?;
    file.lock()?;
    Ok(AccountLock { _file: file })
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// 在调用方已持有的账号锁内写入快照；不再加锁。
/// 写入前再次校验配置未变，并拒绝无效、空成功、跨服务或超长指标，不截断。
pub fn write_snapshot_locked(
    store: &ConfigStore,
    root: &Path,
    expected_config: &Config,
    provider: Provider,
    account_id: u64,
    snapshot: Snapshot,
) -> io::Result<WriteOutcome> {
    if !validate_parts(
        provider,
        snapshot.status,
        snapshot.last_success_unix,
        snapshot.last_attempt_unix,
        &snapshot.metrics,
    ) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "snapshot"));
    }
    match store.load() {
        Ok(current) if current == *expected_config => {}
        _ => return Ok(WriteOutcome::ConfigChanged),
    }
    let stored = SnapshotFile {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        provider,
        account_id,
        status: snapshot.status,
        last_success_unix: snapshot.last_success_unix,
        last_attempt_unix: snapshot.last_attempt_unix,
        metrics: snapshot.metrics,
    };
    let bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "snapshot"))?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "snapshot"));
    }
    atomic_write(&snapshot_path(root, provider, account_id), &bytes)?;
    Ok(WriteOutcome::Written)
}

pub(crate) fn freshness_seconds(refresh_seconds: u32) -> i64 {
    i64::from(refresh_seconds) * 2
}

pub(crate) fn fresh_until(observed: i64, refresh_seconds: u32) -> i64 {
    observed.saturating_add(freshness_seconds(refresh_seconds))
}

/// 只在采样时刻至两个刷新周期后（含边界）视为新鲜。
pub fn is_stale(last_success_unix: i64, refresh_seconds: u32, now_unix: i64) -> bool {
    !(last_success_unix..=fresh_until(last_success_unix, refresh_seconds)).contains(&now_unix)
}
