//! 通知状态机与本地持久化：首次样本只建基线，只对状态变化产生事件。
//!
//! 同级通知默认冷却 30 分钟且跨重启持久化，升级可立即提示；恢复必须由新的有效
//! 读数确认，网络恢复本身不触发恢复。全屏、勿扰、静音和自定义时段在事件产生前
//! 过滤，状态仍照常更新，因此不会补发。错误单独记录，不覆盖上次有效额度状态。

use crate::config::atomic_write;
use crate::model::Provider;
use crate::risk::RiskLevel;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};

pub const ALERTS_SCHEMA_VERSION: u32 = 1;
pub const ALERTS_FILE_NAME: &str = "alerts.json";
pub const DEFAULT_COOLDOWN_SECONDS: i64 = 30 * 60;
pub const MUTE_ONE_HOUR_SECONDS: i64 = 60 * 60;
const MAX_ALERTS_BYTES: usize = 256 * 1024;
const MAX_RECORDS: usize = 256;
const MAX_NOTIFICATIONS_PER_ACCOUNT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// 困倦：警告阈值。
    Sleepy,
    /// 萎靡：紧急或耗尽阈值。
    Wilted,
    /// 预测慌张：仅预测早于重置耗尽触发紧急。
    Panic,
    /// 错误：授权失效或查询失败。
    Error,
    /// 恢复：新的有效读数确认回到正常。
    Recovered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertTier {
    Warning,
    Emergency,
    Error,
}

fn tier_for(level: RiskLevel) -> Option<AlertTier> {
    match level {
        RiskLevel::Normal => None,
        RiskLevel::Warning => Some(AlertTier::Warning),
        RiskLevel::Emergency | RiskLevel::Exhausted => Some(AlertTier::Emergency),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationError {
    AuthFailed,
    Error,
}

impl ObservationError {
    fn event_level(self) -> RiskLevel {
        match self {
            Self::AuthFailed => RiskLevel::Emergency,
            Self::Error => RiskLevel::Warning,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidObservation {
    pub metric_key: String,
    pub period_key: String,
    pub level: RiskLevel,
    pub predicted_panic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertObservation {
    pub provider: Provider,
    pub account_id: u64,
    pub sampled_unix: i64,
    pub valid: Option<ValidObservation>,
    pub error: Option<ObservationError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationStamp {
    pub metric_key: String,
    pub period_key: String,
    pub tier: AlertTier,
    pub kind: EventKind,
    pub unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IgnoredEvent {
    pub metric_key: String,
    pub period_key: String,
    pub tier: AlertTier,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountAlertRecord {
    pub provider: Provider,
    pub account_id: u64,
    #[serde(default)]
    pub baseline_established: bool,
    #[serde(default)]
    pub last_valid: Option<ValidObservation>,
    #[serde(default)]
    pub last_error: Option<ObservationError>,
    #[serde(default)]
    pub notifications: Vec<NotificationStamp>,
    #[serde(default)]
    pub ignored: Option<IgnoredEvent>,
    #[serde(default)]
    pub muted_until_unix: Option<i64>,
}

impl AccountAlertRecord {
    fn new(provider: Provider, account_id: u64) -> Self {
        Self {
            provider,
            account_id,
            baseline_established: false,
            last_valid: None,
            last_error: None,
            notifications: Vec::new(),
            ignored: None,
            muted_until_unix: None,
        }
    }

    fn reset(&mut self, provider: Provider, account_id: u64) {
        let muted = self.muted_until_unix;
        *self = Self::new(provider, account_id);
        self.muted_until_unix = muted;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertMemory {
    pub schema_version: u32,
    #[serde(default)]
    pub records: Vec<AccountAlertRecord>,
}

impl Default for AlertMemory {
    fn default() -> Self {
        Self {
            schema_version: ALERTS_SCHEMA_VERSION,
            records: Vec::new(),
        }
    }
}

impl AlertMemory {
    pub fn validate(&self) -> bool {
        self.schema_version == ALERTS_SCHEMA_VERSION
            && self.records.len() <= MAX_RECORDS
            && self.records.iter().all(|record| {
                record.account_id > 0
                    && record.notifications.len() <= MAX_NOTIFICATIONS_PER_ACCOUNT
                    && record.notifications.iter().all(|stamp| stamp.unix >= 0)
                    && record.muted_until_unix.is_none_or(|until| until >= 0)
            })
            && self.records.iter().enumerate().all(|(index, record)| {
                self.records[..index].iter().all(|other| {
                    !(other.provider == record.provider && other.account_id == record.account_id)
                })
            })
    }

    pub fn record_mut(&mut self, provider: Provider, account_id: u64) -> &mut AccountAlertRecord {
        if let Some(index) = self
            .records
            .iter()
            .position(|r| r.account_id == account_id && r.provider == provider)
        {
            return &mut self.records[index];
        }
        // 同 ID 改绑服务时重置记录，避免跨账号/服务串用状态。
        if let Some(index) = self.records.iter().position(|r| r.account_id == account_id) {
            self.records[index].reset(provider, account_id);
            return &mut self.records[index];
        }
        self.records
            .push(AccountAlertRecord::new(provider, account_id));
        self.records.last_mut().expect("just pushed")
    }

    pub fn record(&self, provider: Provider, account_id: u64) -> Option<&AccountAlertRecord> {
        self.records
            .iter()
            .find(|r| r.account_id == account_id && r.provider == provider)
    }

    pub fn muted_until(&self, provider: Provider, account_id: u64) -> Option<i64> {
        self.record(provider, account_id)
            .and_then(|record| record.muted_until_unix)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Suppression {
    pub fullscreen: bool,
    pub system_dnd: bool,
    pub quiet_hours_active: bool,
    pub muted_until_unix: Option<i64>,
}

impl Suppression {
    pub fn active(&self, now_unix: i64) -> bool {
        self.fullscreen
            || self.system_dnd
            || self.quiet_hours_active
            || self.muted_until_unix.is_some_and(|until| until > now_unix)
    }

    fn active_for(&self, record: &AccountAlertRecord, now_unix: i64) -> bool {
        // AlertStore 在同一把写锁内检查静音，避免预读状态与后续静音请求交错。
        self.active(now_unix)
            || record
                .muted_until_unix
                .is_some_and(|until| until > now_unix)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlertPolicy {
    pub now_unix: i64,
    pub cooldown_seconds: Option<i64>,
    pub suppression: Suppression,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertEvent {
    pub account_id: u64,
    pub provider: Provider,
    pub kind: EventKind,
    pub level: RiskLevel,
    pub metric_key: String,
    pub period_key: String,
    pub predicted_panic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlertUpdate {
    /// 允许展示的事件；抑制期间为空，但状态已经消耗。
    pub events: Vec<AlertEvent>,
    /// 因全屏/勿扰/静音/免打扰时段被抑制且不补发的事件（供测试与审计）。
    pub suppressed_events: Vec<AlertEvent>,
    /// The previous presentation no longer describes this account. A change
    /// can invalidate a notice without creating a new notification.
    pub supersedes_previous: bool,
}

fn notification_stamp(
    record: &mut AccountAlertRecord,
    metric_key: &str,
    period_key: &str,
    tier: AlertTier,
    kind: EventKind,
    now_unix: i64,
) {
    record.notifications.retain(|stamp| {
        !(stamp.metric_key == metric_key && stamp.period_key == period_key && stamp.tier == tier)
    });
    record.notifications.push(NotificationStamp {
        metric_key: metric_key.to_owned(),
        period_key: period_key.to_owned(),
        tier,
        kind,
        unix: now_unix,
    });
    if record.notifications.len() > MAX_NOTIFICATIONS_PER_ACCOUNT {
        let excess = record.notifications.len() - MAX_NOTIFICATIONS_PER_ACCOUNT;
        record.notifications.drain(0..excess);
    }
}

// DeepSeek 的正余额按币种判定，耗尽则是全账号状态。进入或离开耗尽
// 时不要因为主指标键切换而再发一次同级提醒。
fn same_deepseek_emergency(provider: Provider, tier: AlertTier, a: &str, b: &str) -> bool {
    provider == Provider::Deepseek
        && tier == AlertTier::Emergency
        && (a == "balance:all" || b == "balance:all")
        && a.starts_with("balance:")
        && b.starts_with("balance:")
}

// Codex 同一窗口的重置秒数可能相差 1 秒。仅复用已记录的周期，不随
// 每次采样滑动锚点。原始快照及界面仍使用服务实际返回的时间。
fn anchor_codex_period(
    record: &AccountAlertRecord,
    valid: &mut ValidObservation,
    sampled_unix: i64,
) {
    if record.provider != Provider::Codex {
        return;
    }
    let Some((window, duration)) = valid.metric_key.rsplit_once(':') else {
        return;
    };
    let Some((limit, reset)) = valid.period_key.rsplit_once(":reset:") else {
        return;
    };
    if !window.starts_with("quota:")
        || window != limit
        || !matches!(duration.parse::<u32>(), Ok(1..))
    {
        return;
    }
    let Ok(reset) = reset.parse::<i64>() else {
        return;
    };
    let last = record
        .last_valid
        .iter()
        .map(|v| (&v.metric_key, &v.period_key));
    let stamps = record
        .notifications
        .iter()
        .rev()
        .map(|s| (&s.metric_key, &s.period_key));
    for (metric, period) in last.chain(stamps) {
        if metric == &valid.metric_key
            && let Some((id, anchor)) = period.rsplit_once(":reset:")
            && id == limit
            && let Ok(anchor) = anchor.parse::<i64>()
            && anchor.min(reset) > sampled_unix
            && anchor.abs_diff(reset) <= 1
        {
            valid.period_key.clone_from(period);
            break;
        }
    }
}

fn recently_notified(
    record: &AccountAlertRecord,
    metric_key: &str,
    period_key: &str,
    tier: AlertTier,
    now_unix: i64,
    cooldown_seconds: Option<i64>,
) -> bool {
    record.notifications.iter().any(|stamp| {
        stamp.tier == tier
            && ((stamp.metric_key == metric_key && stamp.period_key == period_key)
                || same_deepseek_emergency(record.provider, tier, &stamp.metric_key, metric_key))
            && cooldown_seconds
                .is_none_or(|seconds| now_unix.saturating_sub(stamp.unix) < seconds.max(0))
    })
}

fn emit(
    record: &mut AccountAlertRecord,
    event: AlertEvent,
    tier: AlertTier,
    policy: &AlertPolicy,
    update: &mut AlertUpdate,
) {
    notification_stamp(
        record,
        &event.metric_key,
        &event.period_key,
        tier,
        event.kind,
        policy.now_unix,
    );
    if policy.suppression.active_for(record, policy.now_unix) {
        update.suppressed_events.push(event);
    } else {
        update.events.push(event);
    }
}

/// 处理一条观察：有效读数用于状态转换，错误单独记录。重复样本不重复通知。
pub fn observe(
    memory: &mut AlertMemory,
    observation: &AlertObservation,
    policy: &AlertPolicy,
) -> AlertUpdate {
    let mut update = AlertUpdate::default();
    if observation.account_id == 0 {
        return update;
    }
    let provider = observation.provider;
    let account_id = observation.account_id;
    if let Some(error) = observation.error {
        let record = memory.record_mut(provider, account_id);
        if !record.baseline_established {
            // 首次缺凭据/网络错误属未知，不弹窗；仅记录错误类别。
            record.last_error = Some(error);
            return update;
        }
        let escalation = record.last_error == Some(ObservationError::Error)
            && error == ObservationError::AuthFailed;
        let changed = record.last_error != Some(error);
        record.last_error = Some(error);
        if !changed {
            return update;
        }
        update.supersedes_previous = true;
        // A temporary query failure invalidates a queued reading, but is not
        // actionable. Keep the last valid quota and do not consume an auth alert.
        if error == ObservationError::Error {
            return update;
        }
        let kind = EventKind::Error;
        let metric_key = "error".to_owned();
        let period_key = String::new();
        let ignored = record.ignored.as_ref().is_some_and(|ignored| {
            ignored.metric_key == metric_key
                && ignored.period_key == period_key
                && ignored.tier == AlertTier::Error
                && ignored.kind == kind
        });
        if ignored && !escalation {
            return update;
        }
        if !escalation
            && recently_notified(
                record,
                &metric_key,
                &period_key,
                AlertTier::Error,
                policy.now_unix,
                Some(policy.cooldown_seconds.unwrap_or(DEFAULT_COOLDOWN_SECONDS)),
            )
        {
            return update;
        }
        let event = AlertEvent {
            account_id,
            provider,
            kind,
            level: error.event_level(),
            metric_key: metric_key.clone(),
            period_key: period_key.clone(),
            predicted_panic: false,
        };
        emit(record, event, AlertTier::Error, policy, &mut update);
        return update;
    }
    let Some(mut valid) = observation.valid.clone() else {
        return update;
    };
    let record = memory.record_mut(provider, account_id);
    anchor_codex_period(record, &mut valid, observation.sampled_unix);
    // 错误后重新拿到有效读数：清除错误记录；是否播放恢复只看上次有效额度状态。
    update.supersedes_previous = record.last_error.take().is_some();
    if record
        .ignored
        .as_ref()
        .is_some_and(|ignored| ignored.tier == AlertTier::Error)
    {
        record.ignored = None;
    }
    if !record.baseline_established || record.last_valid.is_none() {
        record.baseline_established = true;
        record.last_valid = Some(valid);
        record.ignored = None;
        return update;
    }
    let previous = record.last_valid.as_ref().expect("checked above");
    let previous_tier = tier_for(previous.level);
    let new_tier = tier_for(valid.level);
    update.supersedes_previous |= previous != &valid;
    if new_tier.is_none() {
        // 恢复正常（充值或新周期新读数）：只在之前处于告急状态时播放一次恢复。
        if previous_tier.is_some() {
            let event = AlertEvent {
                account_id,
                provider,
                kind: EventKind::Recovered,
                level: RiskLevel::Normal,
                metric_key: previous.metric_key.clone(),
                period_key: previous.period_key.clone(),
                predicted_panic: false,
            };
            // 恢复不受同级冷却限制，但仍受全屏/勿扰/静音/时段抑制且不补发。
            if policy.suppression.active_for(record, policy.now_unix) {
                update.suppressed_events.push(event);
            } else {
                update.events.push(event);
            }
        }
        record.ignored = None;
        record.last_valid = Some(valid);
        return update;
    }
    let new_tier = new_tier.expect("urgent level has tier");
    let escalation = previous_tier.is_some_and(|prev| prev < new_tier);
    let downgrade = previous_tier.is_some_and(|prev| prev > new_tier);
    let same_metric_period =
        previous.metric_key == valid.metric_key && previous.period_key == valid.period_key;
    let key_changed = !(same_metric_period
        || (previous_tier == Some(new_tier)
            && same_deepseek_emergency(
                provider,
                new_tier,
                &previous.metric_key,
                &valid.metric_key,
            )));
    let kind = if valid.predicted_panic && valid.level == RiskLevel::Emergency {
        EventKind::Panic
    } else if new_tier == AlertTier::Emergency {
        EventKind::Wilted
    } else {
        EventKind::Sleepy
    };
    let ignored = record.ignored.as_ref().is_some_and(|ignored| {
        ignored.metric_key == valid.metric_key
            && ignored.period_key == valid.period_key
            && ignored.tier == new_tier
            && ignored.kind == kind
    });
    // 升级（警告→紧急）立即提示；重复样本与降级不提示；从正常再次进入
    // 同一级别或新指标/新周期进入时按对应键与级别检查冷却。
    let should_emit = if downgrade || ignored {
        false
    } else if escalation && policy.cooldown_seconds.is_some() {
        true
    } else if escalation || previous_tier.is_none() || key_changed {
        !recently_notified(
            record,
            &valid.metric_key,
            &valid.period_key,
            new_tier,
            policy.now_unix,
            policy.cooldown_seconds,
        )
    } else {
        false
    };
    if should_emit {
        let event = AlertEvent {
            account_id,
            provider,
            kind,
            level: valid.level,
            metric_key: valid.metric_key.clone(),
            period_key: valid.period_key.clone(),
            predicted_panic: valid.predicted_panic,
        };
        emit(record, event, new_tier, policy, &mut update);
    }
    if !same_metric_period || previous_tier != Some(new_tier) {
        record.ignored = None;
    }
    record.last_valid = Some(valid);
    update
}

pub fn mute_for(
    memory: &mut AlertMemory,
    provider: Provider,
    account_id: u64,
    now_unix: i64,
    seconds: i64,
) -> i64 {
    let record = memory.record_mut(provider, account_id);
    let until = now_unix.saturating_add(seconds.max(0));
    record.muted_until_unix = Some(until);
    until
}

pub fn clear_mute(memory: &mut AlertMemory, provider: Provider, account_id: u64) {
    let record = memory.record_mut(provider, account_id);
    record.muted_until_unix = None;
}

pub fn acknowledge_current(
    memory: &mut AlertMemory,
    provider: Provider,
    account_id: u64,
    event: &AlertEvent,
) {
    if (provider, account_id) != (event.provider, event.account_id) {
        return;
    }
    let record = memory.record_mut(provider, account_id);
    if let Some(tier) = match event.kind {
        EventKind::Error => Some(AlertTier::Error),
        _ => tier_for(event.level),
    } {
        record.ignored = Some(IgnoredEvent {
            metric_key: event.metric_key.clone(),
            period_key: event.period_key.clone(),
            tier,
            kind: event.kind,
        });
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AlertError {
    #[error("无法访问本地提醒状态文件")]
    Io(#[from] io::Error),
    #[error("提醒状态文件无效，未覆盖")]
    Invalid,
    #[error("不支持的提醒状态版本，未覆盖")]
    Version,
}

pub struct AlertStore {
    root: PathBuf,
}

impl AlertStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(ALERTS_FILE_NAME)
    }

    fn lock(&self) -> io::Result<fs::File> {
        fs::create_dir_all(&self.root)?;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("alerts.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn read(&self) -> Result<AlertMemory, AlertError> {
        let file = match fs::File::open(self.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(AlertMemory::default());
            }
            Err(error) => return Err(AlertError::Io(error)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_ALERTS_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_ALERTS_BYTES {
            return Err(AlertError::Invalid);
        }
        let memory: AlertMemory =
            serde_json::from_slice(&bytes).map_err(|_| AlertError::Invalid)?;
        if memory.schema_version != ALERTS_SCHEMA_VERSION {
            return Err(AlertError::Version);
        }
        if !memory.validate() {
            return Err(AlertError::Invalid);
        }
        Ok(memory)
    }

    pub fn load(&self) -> Result<AlertMemory, AlertError> {
        self.read()
    }

    pub fn load_or_default(&self) -> AlertMemory {
        self.read().unwrap_or_default()
    }

    fn write(&self, memory: &AlertMemory) -> Result<(), AlertError> {
        if !memory.validate() {
            return Err(AlertError::Invalid);
        }
        let bytes = serde_json::to_vec_pretty(memory).map_err(|_| AlertError::Invalid)?;
        if bytes.len() > MAX_ALERTS_BYTES {
            return Err(AlertError::Invalid);
        }
        atomic_write(&self.path(), &bytes)?;
        Ok(())
    }

    pub fn update(&self, edit: impl FnOnce(&mut AlertMemory)) -> Result<AlertMemory, AlertError> {
        let _lock = self.lock()?;
        let mut memory = self.read()?;
        edit(&mut memory);
        self.write(&memory)?;
        Ok(memory)
    }

    pub fn observe(
        &self,
        observation: &AlertObservation,
        policy: &AlertPolicy,
    ) -> Result<AlertUpdate, AlertError> {
        let mut update = AlertUpdate::default();
        self.update(|memory| {
            update = observe(memory, observation, policy);
        })?;
        Ok(update)
    }

    pub fn mute(
        &self,
        provider: Provider,
        account_id: u64,
        now_unix: i64,
        seconds: i64,
    ) -> Result<i64, AlertError> {
        let mut until = now_unix;
        self.update(|memory| {
            until = mute_for(memory, provider, account_id, now_unix, seconds);
        })?;
        Ok(until)
    }

    pub fn acknowledge(
        &self,
        provider: Provider,
        account_id: u64,
        event: &AlertEvent,
    ) -> Result<(), AlertError> {
        self.update(|memory| acknowledge_current(memory, provider, account_id, event))
            .map(|_| ())
    }

    /// 删除账号时清理该账号的提醒记录；其他账号不受影响。
    pub fn remove_account(&self, provider: Provider, account_id: u64) -> Result<(), AlertError> {
        if !self.path().exists() {
            return Ok(());
        }
        self.update(|memory| {
            memory
                .records
                .retain(|record| !(record.provider == provider && record.account_id == account_id));
        })
        .map(|_| ())
    }
}

/// 测试与离线回放用的纯函数辅助：检查一个观察序列产生的事件（不读写文件）。
pub fn replay(
    observations: &[AlertObservation],
    policy: &AlertPolicy,
) -> (AlertMemory, Vec<AlertUpdate>) {
    let mut memory = AlertMemory::default();
    let updates = observations
        .iter()
        .map(|obs| {
            let policy = AlertPolicy {
                now_unix: obs.sampled_unix,
                ..*policy
            };
            observe(&mut memory, obs, &policy)
        })
        .collect();
    (memory, updates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(level: RiskLevel, predicted_panic: bool, reset: i64) -> AlertObservation {
        AlertObservation {
            provider: Provider::ClaudeCode,
            account_id: 1,
            sampled_unix: 0,
            valid: Some(ValidObservation {
                metric_key: "claude:five_hour".into(),
                period_key: format!("reset:{reset}"),
                level,
                predicted_panic,
            }),
            error: None,
        }
    }

    fn policy(now: i64) -> AlertPolicy {
        AlertPolicy {
            now_unix: now,
            cooldown_seconds: Some(DEFAULT_COOLDOWN_SECONDS),
            suppression: Suppression::default(),
        }
    }

    fn at(mut obs: AlertObservation, now: i64) -> AlertObservation {
        obs.sampled_unix = now;
        obs
    }

    #[test]
    fn first_sample_baselines_direct_drop_alerts_once_and_repeats_stay_silent() {
        let mut memory = AlertMemory::default();
        let baseline = at(valid(RiskLevel::Normal, false, 10_000), 1_000);
        let update = observe(&mut memory, &baseline, &policy(1_000));
        assert!(update.events.is_empty());
        assert!(
            memory
                .record(Provider::ClaudeCode, 1)
                .unwrap()
                .baseline_established
        );

        // 40% -> 3% 直降：跳过警告，只产生一次萎靡。
        let drop = at(valid(RiskLevel::Emergency, false, 10_000), 1_060);
        let update = observe(&mut memory, &drop, &policy(1_060));
        assert_eq!(update.events.len(), 1);
        assert_eq!(update.events[0].kind, EventKind::Wilted);
        assert_eq!(update.events[0].level, RiskLevel::Emergency);

        // 连续 3% 重复刷新不再提示。
        for now in [1_120, 1_180, 1_240] {
            let update = observe(
                &mut memory,
                &at(valid(RiskLevel::Emergency, false, 10_000), now),
                &policy(now),
            );
            assert!(update.events.is_empty());
        }
    }

    #[test]
    fn upgrade_is_immediate_but_downgrade_and_same_level_cooldown_are_suppressed() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_000),
            &policy(1_000),
        );
        let warning = observe(
            &mut memory,
            &at(valid(RiskLevel::Warning, false, 10_000), 1_060),
            &policy(1_060),
        );
        assert_eq!(warning.events[0].kind, EventKind::Sleepy);
        // 冷却内升级到紧急：立即提示。
        let upgrade = observe(
            &mut memory,
            &at(valid(RiskLevel::Emergency, false, 10_000), 1_120),
            &policy(1_120),
        );
        assert_eq!(upgrade.events.len(), 1);
        assert_eq!(upgrade.events[0].kind, EventKind::Wilted);
        // 紧急 -> 耗尽同属紧急级，不重复。
        let exhausted = observe(
            &mut memory,
            &at(valid(RiskLevel::Exhausted, false, 10_000), 1_180),
            &policy(1_180),
        );
        assert!(exhausted.events.is_empty());
        // 降级到警告不重复打扰。
        let downgrade = observe(
            &mut memory,
            &at(valid(RiskLevel::Warning, false, 10_000), 1_240),
            &policy(1_240),
        );
        assert!(downgrade.events.is_empty());
        // 恢复正常后 30 分钟内再次警告：同级冷却压住。
        let recovered = observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_300),
            &policy(1_300),
        );
        assert_eq!(recovered.events[0].kind, EventKind::Recovered);
        let re_warn = observe(
            &mut memory,
            &at(valid(RiskLevel::Warning, false, 10_000), 1_360),
            &policy(1_360),
        );
        assert!(re_warn.events.is_empty());
        // 冷却（从 1_060 警告起算 30 分钟）后再次进入警告才提示。
        let later = 1_060 + DEFAULT_COOLDOWN_SECONDS + 1;
        let re_warn = observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), later - 10),
            &policy(later - 10),
        );
        assert_eq!(re_warn.events[0].kind, EventKind::Recovered);
        let re_warn = observe(
            &mut memory,
            &at(valid(RiskLevel::Warning, false, 10_000), later),
            &policy(later),
        );
        assert_eq!(re_warn.events.len(), 1);
        assert_eq!(re_warn.events[0].kind, EventKind::Sleepy);
    }

    #[test]
    fn blank_interval_limits_each_tier_per_period_across_restarts() {
        use RiskLevel::{Emergency, Normal, Warning};
        let tmp = tempfile::tempdir().unwrap();
        let sample = |now, level, reset, cooldown_seconds| {
            AlertStore::new(tmp.path())
                .observe(
                    &at(valid(level, false, reset), now),
                    &AlertPolicy {
                        cooldown_seconds,
                        ..policy(now)
                    },
                )
                .unwrap()
                .events
        };
        assert!(sample(100, Normal, 100_000, None).is_empty());
        assert_eq!(
            sample(200, Warning, 100_000, None)[0].kind,
            EventKind::Sleepy
        );
        assert_eq!(
            sample(300, Emergency, 100_000, None)[0].kind,
            EventKind::Wilted
        );
        assert_eq!(
            sample(400, Normal, 100_000, None)[0].kind,
            EventKind::Recovered
        );
        assert!(sample(90_000, Warning, 100_000, None).is_empty());
        assert!(sample(91_000, Emergency, 100_000, None).is_empty());
        assert_eq!(
            sample(101_000, Emergency, 200_000, None)[0].kind,
            EventKind::Wilted
        );
        assert_eq!(
            sample(101_100, Normal, 200_000, Some(0))[0].kind,
            EventKind::Recovered
        );
        assert_eq!(
            sample(101_101, Emergency, 200_000, Some(0))[0].kind,
            EventKind::Wilted
        );
    }

    #[test]
    fn prediction_panic_is_distinct_from_threshold_wilted() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_000),
            &policy(1_000),
        );
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Emergency, true, 10_000), 1_060),
            &policy(1_060),
        );
        assert_eq!(update.events[0].kind, EventKind::Panic);
    }

    #[test]
    fn error_is_separate_and_network_recovery_never_triggers_recovered() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Emergency, false, 10_000), 1_000),
            &policy(1_000),
        );
        // 首次样本只是基线，所以 3% 基线没有弹窗；现在记录错误。
        let mut error = AlertObservation {
            provider: Provider::ClaudeCode,
            account_id: 1,
            sampled_unix: 1_060,
            valid: None,
            error: Some(ObservationError::AuthFailed),
        };
        let update = observe(&mut memory, &error, &policy(1_060));
        assert_eq!(update.events[0].kind, EventKind::Error);
        assert_eq!(update.events[0].level, RiskLevel::Emergency);
        // 错误不覆盖上次有效额度状态。
        assert_eq!(
            memory
                .record(Provider::ClaudeCode, 1)
                .unwrap()
                .last_valid
                .as_ref()
                .unwrap()
                .level,
            RiskLevel::Emergency
        );
        // 重复错误不重复提示。
        error.sampled_unix = 1_120;
        assert!(
            observe(&mut memory, &error, &policy(1_120))
                .events
                .is_empty()
        );
        // 正常数据恢复但上次有效仍是紧急：属于有效读数确认恢复。
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_180),
            &policy(1_180),
        );
        assert_eq!(update.events[0].kind, EventKind::Recovered);

        // 上次有效为正常：网络错误后恢复同一正常读数，不触发满血恢复。
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_000),
            &policy(1_000),
        );
        let network = AlertObservation {
            provider: Provider::ClaudeCode,
            account_id: 1,
            sampled_unix: 1_060,
            valid: None,
            error: Some(ObservationError::Error),
        };
        let error_update = observe(&mut memory, &network, &policy(1_060));
        assert!(error_update.events.is_empty() && error_update.suppressed_events.is_empty());
        assert!(error_update.supersedes_previous);
        let record = memory.record(Provider::ClaudeCode, 1).unwrap();
        assert_eq!(record.last_error, Some(ObservationError::Error));
        assert!(record.notifications.is_empty());
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_120),
            &policy(1_120),
        );
        assert!(update.events.is_empty());
        assert!(update.supersedes_previous);
        assert!(
            !observe(
                &mut memory,
                &at(valid(RiskLevel::Normal, false, 10_000), 1_180),
                &policy(1_180)
            )
            .supersedes_previous
        );
    }

    #[test]
    fn reset_passed_without_new_reading_does_not_emit_recovery() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Emergency, false, 10_000), 1_000),
            &policy(1_000),
        );
        // 时间越过重置点但没有新观察事件：状态保持，不凭空恢复。
        let record = memory.record(Provider::ClaudeCode, 1).unwrap();
        assert_eq!(
            record.last_valid.as_ref().unwrap().level,
            RiskLevel::Emergency
        );
        // 同一紧急读数在新周期（period_key 变化）仍为紧急：按新周期键可提示一次。
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Emergency, false, 20_000), 10_060),
            &policy(10_060),
        );
        assert_eq!(update.events[0].kind, EventKind::Wilted);
        // 新周期的正常新读数是有效恢复。
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 20_000), 10_120),
            &policy(10_120),
        );
        assert_eq!(update.events[0].kind, EventKind::Recovered);
    }

    #[test]
    fn suppression_updates_state_without_backfill() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_000),
            &policy(1_000),
        );
        let mut suppressed = policy(1_060);
        suppressed.suppression.fullscreen = true;
        let drop = at(valid(RiskLevel::Exhausted, false, 10_000), 1_060);
        let update = observe(&mut memory, &drop, &suppressed);
        assert!(update.events.is_empty());
        assert_eq!(update.suppressed_events.len(), 1);
        assert_eq!(update.suppressed_events[0].kind, EventKind::Wilted);
        // 退出全屏后同一状态不补发。
        let update = observe(
            &mut memory,
            &at(valid(RiskLevel::Exhausted, false, 10_000), 1_120),
            &policy(1_120),
        );
        assert!(update.events.is_empty());
        // 静音 / 勿扰 / 自定义时段同样禁止弹出。
        let mut suppressed = policy(1_180);
        suppressed.suppression.muted_until_unix = Some(2_000);
        assert!(suppressed.suppression.active(1_180));
        assert!(!policy(1_180).suppression.active(1_180));
    }

    #[test]
    fn memory_round_trip_preserves_baseline_and_cooldown_across_restart() {
        let mut memory = AlertMemory::default();
        observe(
            &mut memory,
            &at(valid(RiskLevel::Normal, false, 10_000), 1_000),
            &policy(1_000),
        );
        observe(
            &mut memory,
            &at(valid(RiskLevel::Warning, false, 10_000), 1_060),
            &policy(1_060),
        );
        let bytes = serde_json::to_vec(&memory).unwrap();
        let mut reloaded: AlertMemory = serde_json::from_slice(&bytes).unwrap();
        assert!(reloaded.validate());
        // 重启后重复警告不重复提示；升级仍立即提示。
        let repeat = observe(
            &mut reloaded,
            &at(valid(RiskLevel::Warning, false, 10_000), 1_120),
            &policy(1_120),
        );
        assert!(repeat.events.is_empty());
        let upgrade = observe(
            &mut reloaded,
            &at(valid(RiskLevel::Emergency, false, 10_000), 1_180),
            &policy(1_180),
        );
        assert_eq!(upgrade.events[0].kind, EventKind::Wilted);
    }

    #[test]
    fn suppression_is_persisted_without_backfill_and_does_not_block_escalation() {
        use RiskLevel::{Emergency, Normal, Warning};
        let off = Suppression::default();
        for blocked in [
            Suppression {
                fullscreen: true,
                ..off
            },
            Suppression {
                system_dnd: true,
                ..off
            },
            Suppression {
                quiet_hours_active: true,
                ..off
            },
            off, // 仅在持久化状态中静音，不向策略重复传入。
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let sample = |t, level, suppression| {
                AlertStore::new(tmp.path())
                    .observe(
                        &at(valid(level, false, 10_000), t),
                        &AlertPolicy {
                            suppression,
                            ..policy(t)
                        },
                    )
                    .unwrap()
            };
            assert!(sample(1_000, Normal, off).events.is_empty());
            if blocked == off {
                AlertStore::new(tmp.path())
                    .mute(Provider::ClaudeCode, 1, 1_000, 120)
                    .unwrap();
            }
            let warning = sample(1_060, Warning, blocked);
            assert!(warning.events.is_empty());
            assert_eq!(warning.suppressed_events[0].kind, EventKind::Sleepy);
            assert!(sample(1_120, Warning, off).events.is_empty());
            assert_eq!(
                sample(1_180, Emergency, off).events[0].kind,
                EventKind::Wilted
            );

            if blocked == off {
                AlertStore::new(tmp.path())
                    .mute(Provider::ClaudeCode, 1, 1_200, 100)
                    .unwrap();
            }
            let recovered = sample(1_240, Normal, blocked);
            assert!(recovered.events.is_empty());
            assert_eq!(recovered.suppressed_events[0].kind, EventKind::Recovered);
            assert!(sample(1_300, Normal, off).events.is_empty());
            // 被抑制的警告也计入冷却。恢复后恰好满 30 分钟才能再次警告。
            assert!(sample(1_360, Warning, off).events.is_empty());
            sample(1_420, Normal, off);
            assert_eq!(
                sample(2_860, Warning, off).events[0].kind,
                EventKind::Sleepy
            );
        }
    }

    #[test]
    fn codex_reset_rounding_is_scoped_and_never_moves_the_anchor() {
        use RiskLevel::{Normal, Warning};
        let mut memory = AlertMemory::default();
        let mut sample = |provider, account_id, limit: &str, duration, reset, level| {
            let mut obs = at(valid(level, false, reset), 1_000);
            obs.provider = provider;
            obs.account_id = account_id;
            let value = obs.valid.as_mut().unwrap();
            value.metric_key = format!("quota:{limit}:{duration}");
            value.period_key = format!("quota:{limit}:reset:{reset}");
            observe(&mut memory, &obs, &policy(1_000)).events
        };
        let codex = Provider::Codex;
        assert!(sample(codex, 1, "a", 300, 10_000, Normal).is_empty());
        assert_eq!(sample(codex, 1, "a", 300, 10_000, Warning).len(), 1);
        assert!(sample(codex, 1, "a", 300, 9_999, Warning).is_empty());
        assert!(sample(codex, 1, "a", 300, 10_001, Warning).is_empty());
        assert_eq!(sample(codex, 1, "a", 300, 10_002, Warning).len(), 1);
        assert_eq!(sample(codex, 1, "a", 10_080, 10_003, Warning).len(), 1);
        assert_eq!(sample(codex, 1, "b", 10_080, 10_003, Warning).len(), 1);
        // 切回第一个指标时也应沿用通知记录里的冷却周期。
        assert!(sample(codex, 1, "a", 300, 9_999, Warning).is_empty());
        assert!(sample(codex, 2, "a", 300, 10_001, Normal).is_empty());
        assert_eq!(
            sample(codex, 2, "a", 300, 10_001, Warning)[0].period_key,
            "quota:a:reset:10001"
        );
        let claude = Provider::ClaudeCode;
        assert!(sample(claude, 1, "a", 300, 10_000, Warning).is_empty());
        assert_eq!(sample(claude, 1, "a", 300, 10_001, Warning).len(), 1);
    }

    #[test]
    fn legacy_ignored_network_error_does_not_hide_auth_failure() {
        let mut memory = AlertMemory::default();
        let provider = Provider::ClaudeCode;
        let warning = valid(RiskLevel::Warning, false, 10_000);
        observe(&mut memory, &at(warning.clone(), 1_000), &policy(1_000));
        let network = AlertObservation {
            provider,
            account_id: 1,
            sampled_unix: 1_060,
            valid: None,
            error: Some(ObservationError::Error),
        };
        assert!(
            observe(&mut memory, &network, &policy(1_060))
                .events
                .is_empty()
        );
        // An acknowledged network error can still be present after upgrading.
        let event = &AlertEvent {
            provider,
            account_id: 1,
            kind: EventKind::Error,
            level: RiskLevel::Warning,
            metric_key: "error".into(),
            period_key: String::new(),
            predicted_panic: false,
        };
        acknowledge_current(&mut memory, provider, 2, event);
        assert!(memory.record(provider, 2).is_none());
        acknowledge_current(&mut memory, provider, 1, event);
        assert_eq!(
            memory
                .record(provider, 1)
                .unwrap()
                .ignored
                .as_ref()
                .unwrap()
                .tier,
            AlertTier::Error
        );
        let auth = AlertObservation {
            error: Some(ObservationError::AuthFailed),
            sampled_unix: 1_120,
            ..network.clone()
        };
        assert_eq!(
            observe(&mut memory, &auth, &policy(1_120)).events[0].level,
            RiskLevel::Emergency
        );
        assert!(
            observe(&mut memory, &auth, &policy(1_130))
                .events
                .is_empty()
        );
        assert!(
            observe(&mut memory, &at(warning, 1_180), &policy(1_180))
                .events
                .is_empty()
        );
        assert!(
            observe(&mut memory, &at(network, 3_000), &policy(3_000))
                .events
                .is_empty()
        );
    }

    #[test]
    fn store_mutes_persists_and_rejects_corrupt_file_without_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AlertStore::new(tmp.path());
        let until = store
            .mute(Provider::ClaudeCode, 1, 1_000, MUTE_ONE_HOUR_SECONDS)
            .unwrap();
        assert_eq!(until, 4_600);
        assert_eq!(
            store.load().unwrap().muted_until(Provider::ClaudeCode, 1),
            Some(4_600)
        );
        let mut bad = store.path();
        fs::write(&bad, b"{bad").unwrap();
        assert!(store.load().is_err());
        assert_eq!(fs::read(&bad).unwrap(), b"{bad");
        bad.set_extension("json.tmp");
        let _ = bad;
    }
}
