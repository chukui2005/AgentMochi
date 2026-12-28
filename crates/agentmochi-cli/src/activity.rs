//! 4.5 活跃检测的本地接线：按服务授权日志元数据、读取本地有效额度读数，
//! 并把不含路径/正文的活跃状态持久化到独立文件。
//!
//! 日志只调用 `fs::metadata`，绝不打开或读取文件正文，也不扫描目录、命令行或
//! 会话内容。授权路径只保存在 `activity_sources.json`，不进入导出包或诊断日志；
//! 持久化状态只包含服务/账号/指标键、最近额度基线及其时间与最后活跃时间。

use agentmochi_adapters::BalanceMetric;
use agentmochi_core::{
    activity::{ActivityTracker, FileProbe, QuotaReading},
    config::{Config, ConfigStore},
    model::Provider,
    summary::Preferences,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use crate::{
    cache::SnapshotStatus,
    claude::ClaudeSample,
    report::{CliMetric, SafeMetric},
    summary::{LocalAccount, LocalData},
};

pub const ACTIVITY_SOURCES_FILE: &str = "activity_sources.json";
pub const ACTIVITY_STATE_FILE: &str = "activity_state.json";
const ACTIVITY_SCHEMA_VERSION: u32 = 1;
const MAX_SOURCES_BYTES: usize = 64 * 1024;
const MAX_STATE_BYTES: usize = 256 * 1024;
const MAX_PATH_CHARS: usize = 4096;
const MAX_SOURCES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivitySourcesFile {
    schema_version: u32,
    sources: Vec<ActivitySource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivitySource {
    provider: Provider,
    path: String,
}

impl ActivitySourcesFile {
    fn validate(&self) -> bool {
        self.schema_version == ACTIVITY_SCHEMA_VERSION
            && self.sources.len() <= MAX_SOURCES
            && self.sources.iter().enumerate().all(|(index, source)| {
                valid_source_path(&source.path)
                    && self.sources[..index]
                        .iter()
                        .all(|other| other.provider != source.provider)
            })
    }
}

#[cfg(windows)]
fn local_path(path: &str) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = Path::new(path).components().next() else {
        return false;
    };
    matches!(prefix.kind(), Prefix::Disk(_))
        && !path[2..].contains(':')
        && !Path::new(path)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
}
#[cfg(not(windows))]
fn local_path(path: &str) -> bool {
    !path.starts_with("//")
}

// Check before authorization and every probe. Reject mapped drives and
// junctions along the path, including a log replaced with a symlink.
fn local_metadata(path: &str) -> io::Result<fs::Metadata> {
    let path = Path::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        };
        let drive = [path.as_os_str().as_encoded_bytes()[0] as u16, 58, 92, 0];
        // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_RAMDISK
        if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut part = PathBuf::new();
        for component in path.components() {
            part.push(component);
            if matches!(component, std::path::Component::Normal(_)) {
                let meta = fs::symlink_metadata(&part)?;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                if part == path {
                    return Ok(meta);
                }
            }
        }
        Err(io::ErrorKind::InvalidInput.into())
    }
    #[cfg(not(windows))]
    fs::symlink_metadata(path)
}

fn valid_source_path(path: &str) -> bool {
    local_path(path)
        && path.chars().count() <= MAX_PATH_CHARS
        && !path.chars().any(char::is_control)
        && Path::new(path).is_absolute()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityError {
    UnknownService,
    InvalidPath,
    NotFound,
    CorruptSources,
    Io,
}

impl std::fmt::Display for ActivityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownService => write!(f, "未知服务名；运行 agentmochi providers 查看可用名称"),
            Self::InvalidPath => write!(f, "日志路径必须是已存在的本地文件的绝对路径"),
            Self::NotFound => write!(f, "找不到该服务的日志授权"),
            Self::CorruptSources => write!(f, "活跃检测授权文件损坏，未覆盖"),
            Self::Io => write!(f, "无法读写本地活跃检测文件"),
        }
    }
}

impl std::error::Error for ActivityError {}

fn sources_path(root: &Path) -> PathBuf {
    root.join(ACTIVITY_SOURCES_FILE)
}

fn state_path(root: &Path) -> PathBuf {
    root.join(ACTIVITY_STATE_FILE)
}

fn lock_path(root: &Path) -> PathBuf {
    root.join("activity.lock")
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

fn lock_root(root: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(root)?;
    let file = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path(root))?;
    file.lock()?;
    Ok(file)
}

fn read_bounded(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "activity"));
    }
    Ok(Some(bytes))
}

fn load_sources_strict(root: &Path) -> Result<Vec<ActivitySource>, ActivityError> {
    let bytes =
        read_bounded(&sources_path(root), MAX_SOURCES_BYTES).map_err(|_| ActivityError::Io)?;
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    let stored: ActivitySourcesFile =
        serde_json::from_slice(&bytes).map_err(|_| ActivityError::CorruptSources)?;
    if !stored.validate() {
        return Err(ActivityError::CorruptSources);
    }
    Ok(stored.sources)
}

/// 读取时损坏或越界一律视为没有授权，避免错误授权任意路径。
fn load_sources(root: &Path) -> Vec<ActivitySource> {
    load_sources_strict(root).unwrap_or_default()
}

fn save_sources(root: &Path, sources: Vec<ActivitySource>) -> Result<(), ActivityError> {
    let file = ActivitySourcesFile {
        schema_version: ACTIVITY_SCHEMA_VERSION,
        sources,
    };
    if !file.validate() {
        return Err(ActivityError::Io);
    }
    let bytes = serde_json::to_vec_pretty(&file).map_err(|_| ActivityError::Io)?;
    if bytes.len() > MAX_SOURCES_BYTES {
        return Err(ActivityError::Io);
    }
    atomic_write(&sources_path(root), &bytes).map_err(|_| ActivityError::Io)
}

fn load_tracker_file(root: &Path) -> Option<ActivityTracker> {
    let bytes = read_bounded(&state_path(root), MAX_STATE_BYTES).ok()??;
    let tracker: ActivityTracker = serde_json::from_slice(&bytes).ok()?;
    tracker.validate().then_some(tracker)
}

fn save_tracker(root: &Path, tracker: &ActivityTracker) -> io::Result<()> {
    if !tracker.validate() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "activity"));
    }
    let bytes = serde_json::to_vec(tracker)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "activity"))?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    atomic_write(&state_path(root), &bytes)
}

/// 授权一个服务的日志文件（只读元数据）。授权不会读取正文，也不扫描目录。
pub fn authorize(root: &Path, provider: Provider, path: &str) -> Result<String, ActivityError> {
    let path = path.trim();
    if !valid_source_path(path) {
        return Err(ActivityError::InvalidPath);
    }
    let metadata = local_metadata(path).map_err(|_| ActivityError::InvalidPath)?;
    if !metadata.is_file() {
        return Err(ActivityError::InvalidPath);
    }
    let _lock = lock_root(root).map_err(|_| ActivityError::Io)?;
    let mut sources = load_sources_strict(root)?;
    sources.retain(|source| source.provider != provider);
    sources.push(ActivitySource {
        provider,
        path: path.to_owned(),
    });
    save_sources(root, sources)?;
    if let Some(mut tracker) = load_tracker_file(root) {
        tracker.clear_log(provider);
        save_tracker(root, &tracker).map_err(|_| ActivityError::Io)?;
    }
    Ok(format!(
        "已授权 {} 的活跃检测日志（仅读取文件修改时间，不读取正文）",
        crate::cache::provider_segment(provider)
    ))
}

/// 撤销服务日志授权并立即清除该来源活跃状态。
pub fn revoke(root: &Path, provider: Provider) -> Result<String, ActivityError> {
    let _lock = lock_root(root).map_err(|_| ActivityError::Io)?;
    let mut sources = load_sources_strict(root)?;
    let before = sources.len();
    sources.retain(|source| source.provider != provider);
    if sources.len() == before {
        return Err(ActivityError::NotFound);
    }
    save_sources(root, sources)?;
    if let Some(mut tracker) = load_tracker_file(root) {
        tracker.clear_log(provider);
        save_tracker(root, &tracker).map_err(|_| ActivityError::Io)?;
    }
    Ok(format!(
        "已撤销 {} 的活跃检测日志授权并清除日志活跃状态",
        crate::cache::provider_segment(provider)
    ))
}

/// 禁用账号后立即清除该账号的额度活跃状态；服务没有其他启用账号时也清除日志状态。
pub fn clear_account(root: &Path, provider: Provider, account_id: u64, keep_log: bool) {
    if !root.exists() {
        return;
    }
    let Ok(_lock) = lock_root(root) else {
        return;
    };
    let Some(mut tracker) = load_tracker_file(root) else {
        return;
    };
    let before = tracker.clone();
    if keep_log {
        tracker.clear_account(provider, account_id);
    } else {
        tracker.clear_provider(provider);
    }
    if tracker != before {
        let _ = save_tracker(root, &tracker);
    }
}

fn probe_file(path: &str) -> FileProbe {
    match local_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return FileProbe::Error;
            }
            match metadata.modified() {
                Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
                    Ok(duration) => FileProbe::Available {
                        modified_unix: duration.as_secs().min(i64::MAX as u64) as i64,
                    },
                    Err(_) => FileProbe::Error,
                },
                Err(_) => FileProbe::Denied,
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => FileProbe::Missing,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => FileProbe::Denied,
        Err(_) => FileProbe::Error,
    }
}

fn reading(
    provider: Provider,
    account_id: u64,
    metric: &str,
    unit: &str,
    reset_key: Option<String>,
    remaining: agentmochi_adapters::Decimal,
    sampled_unix: i64,
) -> QuotaReading {
    QuotaReading {
        provider,
        account_id,
        metric: metric.to_owned(),
        unit: unit.to_owned(),
        reset_key,
        remaining,
        sampled_unix,
        valid: true,
    }
}

fn snapshot_readings(local: &LocalAccount, now_unix: i64) -> Vec<QuotaReading> {
    let LocalData::Snapshot(snapshot) = &local.data else {
        return Vec::new();
    };
    if snapshot.status != SnapshotStatus::Ok {
        return Vec::new();
    }
    let Some(sampled) = snapshot.last_success_unix else {
        return Vec::new();
    };
    if sampled < 0 || sampled > now_unix {
        return Vec::new();
    }
    let provider = local.account.provider;
    let account_id = local.account.id;
    let mut readings = Vec::new();
    for metric in crate::summary::monitor_metrics(provider, snapshot) {
        match metric {
            SafeMetric::Balance(BalanceMetric::Balance(amount)) => {
                if let Some(available) = amount.available {
                    readings.push(reading(
                        provider,
                        account_id,
                        "balance",
                        amount.currency.code(),
                        None,
                        available,
                        sampled,
                    ));
                }
            }
            SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => {
                if let Some(remaining) = info.remaining {
                    readings.push(reading(
                        provider,
                        account_id,
                        "key_limit",
                        info.currency.code(),
                        info.reset.clone(),
                        remaining,
                        sampled,
                    ));
                }
            }
            SafeMetric::Balance(BalanceMetric::Credits(info)) => {
                if let Some(remaining) = info.remaining {
                    readings.push(reading(
                        provider,
                        account_id,
                        "credits",
                        info.currency.code(),
                        None,
                        remaining,
                        sampled,
                    ));
                }
            }
            SafeMetric::Copilot(limit) => {
                if !limit.unlimited
                    && limit.reset_at_unix.is_none_or(|end| end > now_unix)
                    && let Some(remaining) = limit.remaining_percentage
                {
                    readings.push(reading(
                        provider,
                        account_id,
                        &format!("copilot:{}", limit.quota_type),
                        "percent",
                        limit.reset_at_unix.map(|value| value.to_string()),
                        remaining,
                        sampled,
                    ));
                }
            }
            SafeMetric::Cli(CliMetric::Quota {
                limit_id,
                duration_minutes,
                reset_at_unix,
                used_percent,
                remaining_percent,
                expired,
            }) => {
                if *expired == Some(true) || reset_at_unix.is_some_and(|reset| reset <= now_unix) {
                    continue;
                }
                let remaining = remaining_percent.or_else(|| {
                    used_percent.and_then(|used| {
                        agentmochi_adapters::Decimal::ONE_HUNDRED.checked_sub(used)
                    })
                });
                if let Some(remaining) = remaining {
                    readings.push(reading(
                        provider,
                        account_id,
                        &format!("quota:{limit_id}:{}", duration_minutes.unwrap_or(0)),
                        "percent",
                        reset_at_unix.map(|value| value.to_string()),
                        remaining,
                        sampled,
                    ));
                }
            }
            SafeMetric::Cli(CliMetric::CodexCredits {
                limit_id, balance, ..
            }) => {
                if let Some(balance) = balance {
                    readings.push(reading(
                        provider,
                        account_id,
                        &format!("credits:{limit_id}"),
                        "",
                        None,
                        *balance,
                        sampled,
                    ));
                }
            }
            // GLM 百分比方向尚未实测，不用于推断剩余下降。
            SafeMetric::Glm(_) => {}
        }
    }
    readings
}

fn claude_readings(local: &LocalAccount, now_unix: i64) -> Vec<QuotaReading> {
    let LocalData::Claude(sample) = &local.data else {
        return Vec::new();
    };
    claude_sample_readings(local.account.provider, local.account.id, sample, now_unix)
}

fn claude_sample_readings(
    provider: Provider,
    account_id: u64,
    sample: &ClaudeSample,
    now_unix: i64,
) -> Vec<QuotaReading> {
    if sample.observed_at_unix < 0 || sample.observed_at_unix > now_unix {
        return Vec::new();
    }
    let mut readings = Vec::new();
    for window in &sample.windows {
        if window.reset_at_unix.is_some_and(|reset| reset <= now_unix) {
            continue;
        }
        let Some(remaining) = window.remaining_percent() else {
            continue;
        };
        readings.push(reading(
            provider,
            account_id,
            &format!("quota:{}", window.limit_id),
            "percent",
            window.reset_at_unix.map(|value| value.to_string()),
            remaining,
            sample.observed_at_unix,
        ));
    }
    readings
}

fn local_readings(local: &LocalAccount, now_unix: i64) -> Vec<QuotaReading> {
    // 只有当前仍有效（非过期/错误/首次缺值）的读数参与比较。
    if local.observation.state != agentmochi_core::summary::DataState::Ok {
        return Vec::new();
    }
    match &local.data {
        LocalData::Snapshot(_) => snapshot_readings(local, now_unix),
        LocalData::Claude(_) => claude_readings(local, now_unix),
        LocalData::None => Vec::new(),
    }
}

/// 读取已授权的本地来源，更新活跃跟踪器并返回按最近活动排序的服务。
pub(crate) fn update_activity(
    root: &Path,
    config: &Config,
    locals: &[LocalAccount],
    preferences: &Preferences,
    now_unix: i64,
) -> Vec<Provider> {
    // 仅智能/活跃模式且摘要可见时需要活跃信号；隐藏或其他模式不探测文件、
    // 不写状态，切换模式或隐藏时自然释放这部分后台工作。
    if !root.exists()
        || !preferences.visible
        || !matches!(
            preferences.mode,
            agentmochi_core::summary::SummaryMode::Ball
                | agentmochi_core::summary::SummaryMode::Smart
                | agentmochi_core::summary::SummaryMode::Active
        )
    {
        return Vec::new();
    }
    let Ok(_lock) = lock_root(root) else {
        return Vec::new();
    };
    if ConfigStore::new(root).load().as_ref().ok() != Some(config) {
        return Vec::new();
    }
    let sources = load_sources(root);
    let authorized: BTreeSet<Provider> = sources.iter().map(|source| source.provider).collect();
    let enabled_providers: BTreeSet<Provider> = config
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .map(|account| account.provider)
        .collect();
    let enabled_accounts: BTreeSet<(Provider, u64)> = config
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .map(|account| (account.provider, account.id))
        .collect();

    let mut tracker = load_tracker_file(root)
        .unwrap_or_else(|| ActivityTracker::new(preferences.active_window_seconds));
    let before = tracker.clone();
    tracker.set_window(preferences.active_window_seconds);
    tracker.retain_enabled(&enabled_providers, &enabled_accounts);
    tracker.retain_authorized_logs(&authorized);

    for source in &sources {
        if enabled_providers.contains(&source.provider) {
            let probe = probe_file(&source.path);
            tracker.observe_log(source.provider, probe, now_unix);
        }
    }
    for local in locals {
        if !local.account.enabled {
            continue;
        }
        for reading in local_readings(local, now_unix) {
            tracker.observe_quota(&reading, now_unix);
        }
    }
    if tracker != before {
        let _ = save_tracker(root, &tracker);
    }
    tracker.active_providers(now_unix)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActivityStatus {
    pub schema_version: u32,
    pub window_seconds: u32,
    pub authorized: Vec<Provider>,
    pub active: Vec<Provider>,
}

/// 查看授权服务与当前活跃服务；不返回文件路径，不创建或修改文件。
pub fn status(root: &Path, preferences: &Preferences, now_unix: i64) -> ActivityStatus {
    let authorized: Vec<Provider> = load_sources(root)
        .into_iter()
        .map(|source| source.provider)
        .collect();
    let enabled: BTreeSet<(Provider, u64)> = ConfigStore::new(root)
        .load()
        .map(|config| {
            config
                .accounts
                .into_iter()
                .filter(|account| account.enabled)
                .map(|account| (account.provider, account.id))
                .collect()
        })
        .unwrap_or_default();
    let mut tracker = load_tracker_file(root).unwrap_or_default();
    tracker.set_window(preferences.active_window_seconds);
    tracker.retain_authorized_logs(&authorized.iter().copied().collect());
    tracker.retain_enabled(&enabled.iter().map(|(p, _)| *p).collect(), &enabled);
    let active = tracker.active_providers(now_unix);
    ActivityStatus {
        schema_version: ACTIVITY_SCHEMA_VERSION,
        window_seconds: preferences.active_window_seconds,
        authorized,
        active,
    }
}

pub fn authorized_providers(root: &Path) -> Vec<Provider> {
    load_sources(root)
        .into_iter()
        .map(|source| source.provider)
        .collect()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn reject_non_local_paths_before_metadata_lookup() {
        for path in [
            r"\\host\share\log",
            r"\\?\UNC\host\share\log",
            r"\\.\pipe\example",
            r"C:\logs\..\file",
            r"C:\logs\file:stream",
        ] {
            assert!(!valid_source_path(path));
        }
    }
}
