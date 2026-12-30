//! Claude Code statusLine 本地桥接与只读额度查询。
//!
//! 桥接只保存白名单额度字段，按账号隔离并用文件锁串行化；查询只重读样本，
//! 不修改样本时间，也不发起任何外部请求。

use agentmochi_adapters::{
    CLAUDE_FIVE_HOUR_LIMIT_ID, CLAUDE_FIVE_HOUR_MINUTES, CLAUDE_SEVEN_DAY_LIMIT_ID,
    CLAUDE_SEVEN_DAY_MINUTES, Decimal, parse_claude_limits,
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider, QuotaWindow},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::quota::{CLAUDE_SOURCE, QuotaDetail, QuotaError, QuotaOutput};

pub const MAX_CLAUDE_STDIN_BYTES: usize = 64 * 1024;
const MAX_SAMPLE_BYTES: usize = 64 * 1024;
const CLAUDE_SAMPLE_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaudeSample {
    pub schema_version: u32,
    pub account_id: u64,
    pub observed_at_unix: i64,
    pub windows: Vec<QuotaWindow>,
}

fn known_limit(limit_id: &str) -> Option<(&'static str, u32)> {
    match limit_id {
        CLAUDE_FIVE_HOUR_LIMIT_ID => Some((CLAUDE_FIVE_HOUR_LIMIT_ID, CLAUDE_FIVE_HOUR_MINUTES)),
        CLAUDE_SEVEN_DAY_LIMIT_ID => Some((CLAUDE_SEVEN_DAY_LIMIT_ID, CLAUDE_SEVEN_DAY_MINUTES)),
        _ => None,
    }
}

fn sort_windows(windows: &mut [QuotaWindow]) {
    windows.sort_by_key(|window| match window.limit_id.as_str() {
        CLAUDE_FIVE_HOUR_LIMIT_ID => 0,
        CLAUDE_SEVEN_DAY_LIMIT_ID => 1,
        _ => 2,
    });
}

fn quota_dir(root: &Path) -> PathBuf {
    root.join("quota").join("claude")
}

fn sample_path(root: &Path, account_id: u64) -> PathBuf {
    quota_dir(root).join(format!("{account_id}.json"))
}

fn lock_path(root: &Path, account_id: u64) -> PathBuf {
    quota_dir(root).join(format!("{account_id}.lock"))
}

/// 删除指定账号的 Claude 样本与锁文件；不触碰其他账号。
pub fn remove_claude_sample(root: &Path, account_id: u64) -> io::Result<()> {
    for path in [sample_path(root, account_id), lock_path(root, account_id)] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn lock_account(root: &Path, account_id: u64) -> io::Result<File> {
    fs::create_dir_all(quota_dir(root))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path(root, account_id))?;
    file.lock()?;
    Ok(file)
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

fn read_bounded(reader: &mut impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(limit as u64 + 1);
    limited.read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

/// 从 stdin 读取有界 JSON，只保存白名单额度字段。成功返回 true。
/// 任何错误、禁用账号、非 Claude 账号或无有效窗口都静默返回 false。
pub fn bridge_sample(
    root: &Path,
    store: &ConfigStore,
    account_id: u64,
    reader: &mut impl Read,
    now_unix: i64,
) -> bool {
    bridge_inner(root, store, account_id, reader, now_unix).unwrap_or(false)
}

fn bridge_inner(
    root: &Path,
    store: &ConfigStore,
    account_id: u64,
    reader: &mut impl Read,
    now_unix: i64,
) -> Option<bool> {
    let config = store.load().ok()?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.id == account_id)?;
    if !account.enabled || account.provider != Provider::ClaudeCode {
        return Some(false);
    }
    let bytes = read_bounded(reader, MAX_CLAUDE_STDIN_BYTES)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let limits = parse_claude_limits(text);
    if limits.windows.is_empty() {
        return Some(false);
    }
    let _lock = lock_account(root, account_id).ok()?;
    let existing = load_claude_sample(root, account_id);
    let merged = merge_event(existing.as_ref(), &limits.windows, account_id, now_unix)?;
    let bytes = serde_json::to_vec_pretty(&merged).ok()?;
    atomic_write(&sample_path(root, account_id), &bytes).ok()?;
    Some(true)
}

/// 读取并按白名单校验样本；损坏、越界或不属于该账号的文件视为没有样本。
pub fn load_claude_sample(root: &Path, account_id: u64) -> Option<ClaudeSample> {
    read_sample(root, account_id).ok().flatten()
}

// 区分未收到样本与无效样本，避免读完再检查路径时遇到桥接文件替换。
fn read_sample(root: &Path, account_id: u64) -> io::Result<Option<ClaudeSample>> {
    let mut file = match File::open(sample_path(root, account_id)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let sample = read_bounded(&mut file, MAX_SAMPLE_BYTES)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .and_then(|s| sanitize_sample(s, account_id))
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(sample))
}

fn sanitize_sample(sample: ClaudeSample, account_id: u64) -> Option<ClaudeSample> {
    if sample.schema_version != CLAUDE_SAMPLE_SCHEMA_VERSION
        || sample.account_id != account_id
        || sample.observed_at_unix < 0
    {
        return None;
    }
    let mut windows = Vec::new();
    let mut seen = HashSet::new();
    for window in sample.windows {
        let Some((limit_id, duration)) = known_limit(&window.limit_id) else {
            continue;
        };
        let Some(used_percent) = window.used_percent else {
            continue;
        };
        if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&used_percent) {
            continue;
        }
        if !seen.insert(limit_id) {
            continue;
        }
        windows.push(QuotaWindow {
            limit_id: limit_id.to_owned(),
            duration_minutes: Some(duration),
            reset_at_unix: window.reset_at_unix.filter(|reset| *reset >= 0),
            used_percent: Some(used_percent),
        });
    }
    if windows.is_empty() {
        return None;
    }
    sort_windows(&mut windows);
    Some(ClaudeSample {
        schema_version: CLAUDE_SAMPLE_SCHEMA_VERSION,
        account_id,
        observed_at_unix: sample.observed_at_unix,
        windows,
    })
}

/// 每次有效事件整体替换双窗口：本次缺失的窗口显示未知，不继承旧值。
/// 完全无效的事件不写文件；锁内拒绝早于已保存时间的乱序事件。
fn merge_event(
    existing: Option<&ClaudeSample>,
    incoming: &[QuotaWindow],
    account_id: u64,
    now_unix: i64,
) -> Option<ClaudeSample> {
    if incoming.is_empty() {
        return None;
    }
    if existing.is_some_and(|sample| now_unix < sample.observed_at_unix) {
        return None;
    }
    let mut windows = Vec::new();
    let mut seen = HashSet::new();
    for incoming_window in incoming {
        let Some((limit_id, duration)) = known_limit(&incoming_window.limit_id) else {
            continue;
        };
        let Some(incoming_used) = incoming_window.used_percent else {
            continue;
        };
        if !(Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&incoming_used) {
            continue;
        }
        if !seen.insert(limit_id) {
            continue;
        }
        windows.push(QuotaWindow {
            limit_id: limit_id.to_owned(),
            duration_minutes: Some(duration),
            reset_at_unix: incoming_window.reset_at_unix.filter(|reset| *reset >= 0),
            used_percent: Some(incoming_used),
        });
    }
    if windows.is_empty() {
        return None;
    }
    sort_windows(&mut windows);
    Some(ClaudeSample {
        schema_version: CLAUDE_SAMPLE_SCHEMA_VERSION,
        account_id,
        observed_at_unix: now_unix,
        windows,
    })
}

pub(crate) struct ClaudeRead {
    pub output: QuotaOutput,
    pub completed: i64,
    pub future: bool,
}

/// 只重读最近样本；不更新时间戳、不写文件、不发起推理或请求。
pub fn read_claude_quota(
    root: &Path,
    store: &ConfigStore,
    account_id: u64,
    now_unix: i64,
) -> Result<QuotaOutput, QuotaError> {
    Ok(refresh_quota(root, store, account_id, &|| now_unix)?.output)
}

pub(crate) fn refresh_quota(
    root: &Path,
    store: &ConfigStore,
    account_id: u64,
    now: &dyn Fn() -> i64,
) -> Result<ClaudeRead, QuotaError> {
    let started = now();
    let config = store.load()?;
    let account = config
        .accounts
        .iter()
        .find(|account| account.id == account_id)
        .ok_or(QuotaError::AccountNotFound)?;
    if !account.enabled {
        return Err(QuotaError::Disabled);
    }
    if account.provider != Provider::ClaudeCode {
        return Err(QuotaError::UnsupportedProvider);
    }
    Ok(quota_for_sample(
        account,
        config.refresh_seconds,
        load_claude_sample(root, account_id),
        started,
        now(),
    ))
}

/// 后台调用方已复核账号与授权。缺失样本等待，损坏样本按读取失败处理。
pub(crate) fn monitor_quota(
    root: &Path,
    account: &Account,
    refresh_seconds: u32,
    now: &dyn Fn() -> i64,
) -> io::Result<ClaudeRead> {
    let started = now();
    Ok(quota_for_sample(
        account,
        refresh_seconds,
        read_sample(root, account.id)?,
        started,
        now(),
    ))
}

fn quota_for_sample(
    account: &Account,
    refresh_seconds: u32,
    sample: Option<ClaudeSample>,
    started: i64,
    completed: i64,
) -> ClaudeRead {
    // 两端都要达到采样时刻，且任一端都不能越过有效期或窗口重置时间。
    let future = sample
        .as_ref()
        .is_some_and(|s| s.observed_at_unix > started.min(completed));
    let now_unix = started.max(completed);
    let mut details = Vec::new();
    for (limit_id, duration) in [
        (CLAUDE_FIVE_HOUR_LIMIT_ID, CLAUDE_FIVE_HOUR_MINUTES),
        (CLAUDE_SEVEN_DAY_LIMIT_ID, CLAUDE_SEVEN_DAY_MINUTES),
    ] {
        let window = sample
            .as_ref()
            .and_then(|sample| {
                sample
                    .windows
                    .iter()
                    .find(|window| window.limit_id == limit_id)
                    .cloned()
            })
            .unwrap_or(QuotaWindow {
                limit_id: limit_id.to_owned(),
                duration_minutes: Some(duration),
                reset_at_unix: None,
                used_percent: None,
            });
        let expired =
            sample.is_some() && window.reset_at_unix.is_some_and(|reset| reset <= now_unix);
        details.push(QuotaDetail::new(window).with_expired(expired));
    }
    let (status, stale, observed_at_unix, expires_at_unix) = match &sample {
        None => ("waiting", false, None, None),
        Some(sample) => {
            let observed = sample.observed_at_unix;
            let expires = crate::cache::fresh_until(observed, refresh_seconds);
            let stale_cycle = crate::cache::is_stale(observed, refresh_seconds, now_unix);
            let reset_passed = details
                .iter()
                .any(|detail| detail.window.used_percent.is_some() && detail.expired == Some(true));
            let expired = future || stale_cycle || reset_passed;
            (
                if expired { "expired" } else { "ok" },
                expired,
                Some(observed),
                Some(expires),
            )
        }
    };
    let output = QuotaOutput::new(
        Provider::ClaudeCode,
        account.id,
        &account.alias,
        status,
        CLAUDE_SOURCE,
        stale,
        observed_at_unix,
        refresh_seconds,
        expires_at_unix,
        details,
        Vec::new(),
    );
    ClaudeRead {
        output,
        completed,
        future,
    }
}
