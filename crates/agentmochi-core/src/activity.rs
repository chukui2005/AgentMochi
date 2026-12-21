//! 4.5 活跃检测：只接收已授权文件的元数据与本地有效额度读数。
//!
//! 本模块不访问文件系统、不读取正文、不联网。日志探测只使用修改时间：
//! 首次发现仅建立基线，同一时间戳不会续期，时间回退、文件消失或无权限会清除
//! 该来源的活跃状态。额度下降只比较同服务、账号、指标、单位和重置周期的相邻
//! 有效读数；首次基线、重复快照、错误/过期、充值回升与周期重置都不会判活。
//! 进程存在仅作为辅助记录，不能单独判活或延长有效期。

use crate::{
    model::Provider,
    summary::{
        DEFAULT_ACTIVE_WINDOW_SECONDS, MAX_ACTIVE_WINDOW_SECONDS, MIN_ACTIVE_WINDOW_SECONDS,
        provider_rank,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const ACTIVITY_STATE_SCHEMA_VERSION: u32 = 1;

/// 文件元数据探测结果。`Denied`/`Error` 只表示无法安全读取元数据，不读取正文。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FileProbe {
    Available { modified_unix: i64 },
    Missing,
    Denied,
    Error,
}

/// 一条本地有效额度读数。`valid` 为 false（错误、过期、未授权等）时不参与比较。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaReading {
    pub provider: Provider,
    pub account_id: u64,
    pub metric: String,
    pub unit: String,
    pub reset_key: Option<String>,
    pub remaining: Decimal,
    pub sampled_unix: i64,
    pub valid: bool,
}

/// 相邻读数比较键：同服务、账号、指标、单位与重置周期。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaKey {
    pub provider: Provider,
    pub account_id: u64,
    pub metric: String,
    pub unit: String,
    pub reset_key: Option<String>,
}

impl QuotaKey {
    pub fn from_reading(reading: &QuotaReading) -> Self {
        Self {
            provider: reading.provider,
            account_id: reading.account_id,
            metric: reading.metric.clone(),
            unit: reading.unit.clone(),
            reset_key: reading.reset_key.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogState {
    pub provider: Provider,
    #[serde(default)]
    pub baseline_unix: Option<i64>,
    #[serde(default)]
    pub last_active_unix: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaState {
    pub key: QuotaKey,
    #[serde(default)]
    pub last: Option<QuotaReading>,
    #[serde(default)]
    pub last_active_unix: Option<i64>,
}

/// 可序列化的活跃状态；只保存服务/账号/指标键、最近额度基线及其时间与最后活跃时间，
/// 不保存文件路径、授权内容或原始日志文本。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityTracker {
    pub schema_version: u32,
    pub window_seconds: u32,
    #[serde(default)]
    logs: Vec<LogState>,
    #[serde(default)]
    quotas: Vec<QuotaState>,
    #[serde(skip)]
    process_seen: BTreeMap<Provider, bool>,
}

impl Default for ActivityTracker {
    fn default() -> Self {
        Self::new(DEFAULT_ACTIVE_WINDOW_SECONDS)
    }
}

impl ActivityTracker {
    pub fn new(window_seconds: u32) -> Self {
        Self {
            schema_version: ACTIVITY_STATE_SCHEMA_VERSION,
            window_seconds: clamp_window(window_seconds),
            logs: Vec::new(),
            quotas: Vec::new(),
            process_seen: BTreeMap::new(),
        }
    }

    pub fn set_window(&mut self, window_seconds: u32) {
        self.window_seconds = clamp_window(window_seconds);
    }

    pub fn window_seconds(&self) -> u32 {
        self.window_seconds
    }

    pub fn validate(&self) -> bool {
        if self.schema_version != ACTIVITY_STATE_SCHEMA_VERSION
            || !(MIN_ACTIVE_WINDOW_SECONDS..=MAX_ACTIVE_WINDOW_SECONDS)
                .contains(&self.window_seconds)
        {
            return false;
        }
        for (index, log) in self.logs.iter().enumerate() {
            if self.logs[..index]
                .iter()
                .any(|other| other.provider == log.provider)
            {
                return false;
            }
            if log
                .baseline_unix
                .is_some_and(|value| value < 0 || value > i64::from(i32::MAX) * 4)
                || log.last_active_unix.is_some_and(|value| value < 0)
            {
                return false;
            }
        }
        for (index, quota) in self.quotas.iter().enumerate() {
            if self.quotas[..index]
                .iter()
                .any(|other| other.key == quota.key)
            {
                return false;
            }
            if quota.key.account_id == 0
                || quota.key.metric.is_empty()
                || quota.key.metric.len() > 128
                || quota.key.unit.len() > 64
                || quota
                    .key
                    .reset_key
                    .as_ref()
                    .is_some_and(|value| value.len() > 128)
                || quota.last.as_ref().is_some_and(|last| {
                    last.account_id != quota.key.account_id
                        || last.provider != quota.key.provider
                        || last.metric != quota.key.metric
                        || last.unit != quota.key.unit
                        || last.reset_key != quota.key.reset_key
                        || last.sampled_unix < 0
                })
                || quota.last_active_unix.is_some_and(|value| value < 0)
            {
                return false;
            }
        }
        true
    }

    fn log_mut(&mut self, provider: Provider) -> &mut LogState {
        if let Some(index) = self
            .logs
            .iter()
            .position(|state| state.provider == provider)
        {
            return &mut self.logs[index];
        }
        self.logs.push(LogState {
            provider,
            baseline_unix: None,
            last_active_unix: None,
        });
        self.logs.last_mut().expect("log state was just inserted")
    }

    fn quota_mut(&mut self, key: QuotaKey) -> &mut QuotaState {
        if let Some(index) = self.quotas.iter().position(|state| state.key == key) {
            return &mut self.quotas[index];
        }
        // A new reset period supersedes the previous baseline for this metric.
        self.quotas.retain(|q| {
            q.key.provider != key.provider
                || q.key.account_id != key.account_id
                || q.key.metric != key.metric
                || q.key.unit != key.unit
        });
        self.quotas.push(QuotaState {
            key,
            last: None,
            last_active_unix: None,
        });
        self.quotas
            .last_mut()
            .expect("quota state was just inserted")
    }

    /// 观察一次日志元数据。返回该观察是否确认了一次新的活跃事件。
    pub fn observe_log(&mut self, provider: Provider, probe: FileProbe, now_unix: i64) -> bool {
        match probe {
            FileProbe::Missing | FileProbe::Denied | FileProbe::Error => {
                let state = self.log_mut(provider);
                state.baseline_unix = None;
                state.last_active_unix = None;
                false
            }
            FileProbe::Available { modified_unix } => {
                if modified_unix < 0 || modified_unix > now_unix {
                    // 未来时间或时钟回退：不判活，也不保留旧基线。
                    let state = self.log_mut(provider);
                    state.baseline_unix = None;
                    state.last_active_unix = None;
                    return false;
                }
                let state = self.log_mut(provider);
                match state.baseline_unix {
                    None => {
                        // 旧文件首次发现只建立基线，不当作刚活跃。
                        state.baseline_unix = Some(modified_unix);
                        false
                    }
                    Some(previous) if modified_unix == previous => false,
                    Some(previous) if modified_unix < previous => {
                        // 时间回退：安全降级，不续期旧活跃状态。
                        state.baseline_unix = Some(modified_unix);
                        state.last_active_unix = None;
                        false
                    }
                    Some(_) => {
                        state.baseline_unix = Some(modified_unix);
                        state.last_active_unix = Some(modified_unix);
                        true
                    }
                }
            }
        }
    }

    /// 观察一条额度读数。只有同键相邻有效读数严格下降才判活。
    pub fn observe_quota(&mut self, reading: &QuotaReading, now_unix: i64) -> bool {
        if !reading.valid
            || reading.account_id == 0
            || reading.metric.is_empty()
            || reading.sampled_unix < 0
            || reading.sampled_unix > now_unix
        {
            return false;
        }
        let key = QuotaKey::from_reading(reading);
        let state = self.quota_mut(key);
        let Some(previous) = state.last.as_ref() else {
            state.last = Some(reading.clone());
            return false;
        };
        if reading.sampled_unix <= previous.sampled_unix {
            // 重复或更旧快照：不续期，也不改变基线。
            return false;
        }
        let decreased = reading.remaining < previous.remaining;
        let active = decreased;
        state.last = Some(reading.clone());
        if active {
            state.last_active_unix = Some(reading.sampled_unix);
        }
        active
    }

    /// 进程存在仅作辅助记录，不参与判活或延长有效期。
    pub fn observe_process(&mut self, provider: Provider, running: bool) {
        self.process_seen.insert(provider, running);
    }

    pub fn process_seen(&self, provider: Provider) -> bool {
        self.process_seen.get(&provider).copied().unwrap_or(false)
    }

    /// 撤销日志授权：立即清除该服务的日志基线与日志来源活跃状态。
    pub fn clear_log(&mut self, provider: Provider) {
        self.logs.retain(|state| state.provider != provider);
    }

    /// 清除指定服务的全部活跃状态（日志与额度）。
    pub fn clear_provider(&mut self, provider: Provider) {
        self.logs.retain(|state| state.provider != provider);
        self.quotas.retain(|state| state.key.provider != provider);
        self.process_seen.remove(&provider);
    }

    /// 禁用或删除账号后清除该账号的额度活跃状态。
    pub fn clear_account(&mut self, provider: Provider, account_id: u64) {
        self.quotas.retain(|state| {
            !(state.key.provider == provider && state.key.account_id == account_id)
        });
    }

    /// 仅保留仍启用服务的日志来源与仍启用账号的额度来源。
    pub fn retain_enabled(
        &mut self,
        providers: &BTreeSet<Provider>,
        accounts: &BTreeSet<(Provider, u64)>,
    ) {
        self.logs
            .retain(|state| providers.contains(&state.provider));
        self.quotas
            .retain(|state| accounts.contains(&(state.key.provider, state.key.account_id)));
        self.process_seen
            .retain(|provider, _| providers.contains(provider));
    }

    /// 仅保留已明确授权的日志来源。
    pub fn retain_authorized_logs(&mut self, authorized: &BTreeSet<Provider>) {
        self.logs
            .retain(|state| authorized.contains(&state.provider));
    }

    /// 服务最近一次有效活跃时间：日志与额度来源取较新者。
    pub fn last_active(&self, provider: Provider) -> Option<i64> {
        let log = self
            .logs
            .iter()
            .find(|state| state.provider == provider)
            .and_then(|state| state.last_active_unix);
        let quota = self
            .quotas
            .iter()
            .filter(|state| state.key.provider == provider)
            .filter_map(|state| state.last_active_unix)
            .max();
        match (log, quota) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// 默认从最后一次有效活动起按窗口过期；恰好到期（180 秒）即失效。
    pub fn is_active(&self, provider: Provider, now_unix: i64) -> bool {
        let Some(last) = self.last_active(provider) else {
            return false;
        };
        if now_unix < last {
            return false;
        }
        now_unix.saturating_sub(last) < i64::from(self.window_seconds)
    }

    /// 活跃服务按最近活动时间降序、服务稳定顺序去重；仅返回未过期项。
    pub fn active_providers(&self, now_unix: i64) -> Vec<Provider> {
        let mut active: Vec<(i64, u8, Provider)> = Provider::ALL
            .into_iter()
            .filter(|provider| self.is_active(*provider, now_unix))
            .filter_map(|provider| {
                self.last_active(provider)
                    .map(|last| (last, provider_rank(provider), provider))
            })
            .collect();
        active.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        active
            .into_iter()
            .map(|(_, _, provider)| provider)
            .collect()
    }

    pub fn has_any_quota_state(&self) -> bool {
        !self.quotas.is_empty()
    }
}

fn clamp_window(window_seconds: u32) -> u32 {
    window_seconds.clamp(MIN_ACTIVE_WINDOW_SECONDS, MAX_ACTIVE_WINDOW_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;
    use std::str::FromStr;

    fn dec(raw: &str) -> Decimal {
        Decimal::from_str(raw).unwrap()
    }

    fn reading(
        provider: Provider,
        account_id: u64,
        metric: &str,
        unit: &str,
        reset: Option<&str>,
        remaining: &str,
        sampled: i64,
    ) -> QuotaReading {
        QuotaReading {
            provider,
            account_id,
            metric: metric.to_owned(),
            unit: unit.to_owned(),
            reset_key: reset.map(str::to_owned),
            remaining: dec(remaining),
            sampled_unix: sampled,
            valid: true,
        }
    }

    #[test]
    fn log_requires_forward_mtime_change_and_expires_at_180_seconds() {
        let mut tracker = ActivityTracker::new(180);
        // 首次发现旧文件只建基线。
        assert!(!tracker.observe_log(
            Provider::Deepseek,
            FileProbe::Available {
                modified_unix: 1_000
            },
            1_001
        ));
        assert!(!tracker.is_active(Provider::Deepseek, 1_001));

        // 文件修改后立即生效（10 秒内）。
        assert!(tracker.observe_log(
            Provider::Deepseek,
            FileProbe::Available {
                modified_unix: 1_005
            },
            1_006
        ));
        assert!(tracker.is_active(Provider::Deepseek, 1_006));
        // 重复观察同一时间戳不能续期。
        assert!(!tracker.observe_log(
            Provider::Deepseek,
            FileProbe::Available {
                modified_unix: 1_005
            },
            1_100
        ));
        // 179 秒仍有效，180 秒回落。
        assert!(tracker.is_active(Provider::Deepseek, 1_005 + 179));
        assert!(!tracker.is_active(Provider::Deepseek, 1_005 + 180));
    }

    #[test]
    fn log_missing_denied_rollback_and_future_time_degrade_safely() {
        let mut tracker = ActivityTracker::new(180);
        tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_000,
            },
            1_000,
        );
        assert!(tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_010
            },
            1_011
        ));
        assert!(tracker.is_active(Provider::Kimi, 1_011));

        // 文件消失：清除活跃状态；重新出现按首次基线处理。
        assert!(!tracker.observe_log(Provider::Kimi, FileProbe::Missing, 1_012));
        assert!(!tracker.is_active(Provider::Kimi, 1_012));
        assert!(!tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_010
            },
            1_013
        ));
        assert!(!tracker.is_active(Provider::Kimi, 1_013));

        // 无权限/错误清除。
        tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_020,
            },
            1_020,
        );
        assert!(tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_030
            },
            1_031
        ));
        assert!(!tracker.observe_log(Provider::Kimi, FileProbe::Denied, 1_032));
        assert!(!tracker.is_active(Provider::Kimi, 1_032));

        // 时间回退不续期，重新建立基线。
        tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_100,
            },
            1_100,
        );
        assert!(tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_110
            },
            1_111
        ));
        assert!(!tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 1_050
            },
            1_112
        ));
        assert!(!tracker.is_active(Provider::Kimi, 1_112));

        // 未来时间也不判活。
        assert!(!tracker.observe_log(
            Provider::Kimi,
            FileProbe::Available {
                modified_unix: 9_999
            },
            1_200
        ));
        assert!(!tracker.is_active(Provider::Kimi, 1_200));
    }

    #[test]
    fn process_presence_never_marks_or_extends_active() {
        let mut tracker = ActivityTracker::new(180);
        tracker.observe_process(Provider::ClaudeCode, true);
        assert!(!tracker.is_active(Provider::ClaudeCode, 1_000));
        assert!(tracker.active_providers(1_000).is_empty());

        tracker.observe_log(
            Provider::ClaudeCode,
            FileProbe::Available {
                modified_unix: 1_000,
            },
            1_000,
        );
        tracker.observe_log(
            Provider::ClaudeCode,
            FileProbe::Available {
                modified_unix: 1_010,
            },
            1_010,
        );
        tracker.observe_process(Provider::ClaudeCode, true);
        assert!(tracker.is_active(Provider::ClaudeCode, 1_100));
        assert!(!tracker.is_active(Provider::ClaudeCode, 1_190));
        assert!(tracker.process_seen(Provider::ClaudeCode));
    }

    #[test]
    fn quota_decline_requires_adjacent_valid_same_key_readings() {
        let mut tracker = ActivityTracker::new(180);
        let first = reading(Provider::Deepseek, 1, "balance", "CNY", None, "10", 1_000);
        // 首次基线不判活。
        assert!(!tracker.observe_quota(&first, 1_000));
        // 重复快照不能续期。
        assert!(!tracker.observe_quota(&first, 1_050));
        assert!(!tracker.is_active(Provider::Deepseek, 1_050));

        // 同键下降判活。
        let lower = reading(Provider::Deepseek, 1, "balance", "CNY", None, "9", 1_060);
        assert!(tracker.observe_quota(&lower, 1_060));
        assert!(tracker.is_active(Provider::Deepseek, 1_060));
        // 重复同一时间戳不能续期。
        assert!(!tracker.observe_quota(&lower, 1_200));
        assert!(!tracker.is_active(Provider::Deepseek, 1_060 + 180));

        // 充值回升不判活，但更新基线。
        let top_up = reading(Provider::Deepseek, 1, "balance", "CNY", None, "20", 1_300);
        assert!(!tracker.observe_quota(&top_up, 1_300));
        // 从充值后的新基线下降才判活。
        let spent = reading(Provider::Deepseek, 1, "balance", "CNY", None, "19", 1_360);
        assert!(tracker.observe_quota(&spent, 1_360));
    }

    #[test]
    fn quota_rejects_invalid_stale_cross_currency_account_and_period_reset() {
        let mut tracker = ActivityTracker::new(180);
        let baseline = reading(
            Provider::Kimi,
            1,
            "quota:five_hour",
            "percent",
            Some("1000"),
            "50",
            1_000,
        );
        assert!(!tracker.observe_quota(&baseline, 1_000));

        // 错误/过期读数被忽略，不改变基线，也不判活。
        let mut invalid = baseline.clone();
        invalid.remaining = dec("10");
        invalid.sampled_unix = 1_010;
        invalid.valid = false;
        assert!(!tracker.observe_quota(&invalid, 1_010));
        assert!(!tracker.is_active(Provider::Kimi, 1_010));

        // 不同币种/单位/账号各自独立，不跨键比较。
        let mut other_unit = baseline.clone();
        other_unit.unit = "CNY".to_owned();
        other_unit.remaining = dec("10");
        other_unit.sampled_unix = 1_020;
        assert!(!tracker.observe_quota(&other_unit, 1_020));
        let mut other_account = baseline.clone();
        other_account.account_id = 2;
        other_account.remaining = dec("10");
        other_account.sampled_unix = 1_030;
        assert!(!tracker.observe_quota(&other_account, 1_030));
        let mut other_reset = baseline.clone();
        other_reset.reset_key = Some("2000".to_owned());
        other_reset.remaining = dec("10");
        other_reset.sampled_unix = 1_040;
        assert!(!tracker.observe_quota(&other_reset, 1_040));
        assert!(!tracker.is_active(Provider::Kimi, 1_040));

        // 同键有效下降才判活。
        assert_eq!(tracker.quotas.len(), 3);
        let mut declined = other_reset.clone();
        declined.remaining = dec("9");
        declined.sampled_unix = 1_050;
        assert!(tracker.observe_quota(&declined, 1_050));
        assert!(tracker.is_active(Provider::Kimi, 1_050));

        // 更旧的快照被忽略，不续期。
        let mut older = declined.clone();
        older.remaining = dec("1");
        older.sampled_unix = 1_040;
        assert!(!tracker.observe_quota(&older, 1_060));
        assert!(tracker.is_active(Provider::Kimi, 1_050 + 179));
        assert!(!tracker.is_active(Provider::Kimi, 1_050 + 180));
    }

    #[test]
    fn revoke_disable_window_and_ordering_are_deterministic() {
        let mut tracker = ActivityTracker::new(180);
        for (provider, modified, now) in [
            (Provider::Deepseek, 1_000, 1_000),
            (Provider::Deepseek, 1_050, 1_050),
            (Provider::Kimi, 1_050, 1_050),
            (Provider::Kimi, 1_060, 1_060),
            (Provider::Glm, 1_060, 1_060),
            (Provider::Glm, 1_070, 1_070),
        ] {
            tracker.observe_log(
                provider,
                FileProbe::Available {
                    modified_unix: modified,
                },
                now,
            );
        }
        // 最近活动降序。
        assert_eq!(
            tracker.active_providers(1_070),
            vec![Provider::Glm, Provider::Kimi, Provider::Deepseek]
        );

        // 撤销日志授权立即清除该来源。
        tracker.clear_log(Provider::Kimi);
        assert!(!tracker.is_active(Provider::Kimi, 1_070));
        let authorized = BTreeSet::from([Provider::Deepseek, Provider::Glm]);
        tracker.retain_authorized_logs(&authorized);
        assert_eq!(
            tracker.active_providers(1_070),
            vec![Provider::Glm, Provider::Deepseek]
        );

        // 禁用账号/服务清除对应来源。
        tracker.observe_quota(
            &reading(Provider::Deepseek, 7, "balance", "CNY", None, "10", 1_080),
            1_080,
        );
        tracker.observe_quota(
            &reading(Provider::Deepseek, 7, "balance", "CNY", None, "9", 1_090),
            1_090,
        );
        assert!(tracker.is_active(Provider::Deepseek, 1_090));
        tracker.clear_account(Provider::Deepseek, 7);
        let accounts = BTreeSet::from([(Provider::Glm, 1)]);
        let providers = BTreeSet::from([Provider::Glm]);
        tracker.retain_enabled(&providers, &accounts);
        assert!(!tracker.is_active(Provider::Deepseek, 1_090));
        assert!(tracker.is_active(Provider::Glm, 1_070));

        // 窗口可配置。
        tracker.set_window(30);
        assert!(tracker.is_active(Provider::Glm, 1_099));
        assert!(!tracker.is_active(Provider::Glm, 1_100));
        tracker.clear_provider(Provider::Glm);
        assert!(tracker.active_providers(1_099).is_empty());
    }

    #[test]
    fn tracker_round_trips_without_paths_and_validates() {
        let mut tracker = ActivityTracker::new(180);
        tracker.observe_log(
            Provider::Deepseek,
            FileProbe::Available {
                modified_unix: 1_000,
            },
            1_000,
        );
        tracker.observe_log(
            Provider::Deepseek,
            FileProbe::Available {
                modified_unix: 1_010,
            },
            1_010,
        );
        let json = serde_json::to_string(&tracker).unwrap();
        assert!(!json.contains("path"));
        let loaded: ActivityTracker = serde_json::from_str(&json).unwrap();
        assert!(loaded.validate());
        assert_eq!(loaded, tracker);

        let mut bad = loaded;
        bad.schema_version = 2;
        assert!(!bad.validate());
    }

    #[test]
    fn same_timestamp_is_deduped_by_provider_and_stably_sorted() {
        let mut tracker = ActivityTracker::new(180);
        for provider in [Provider::Kimi, Provider::Deepseek] {
            tracker.observe_log(
                provider,
                FileProbe::Available {
                    modified_unix: 1_000,
                },
                1_000,
            );
            tracker.observe_log(
                provider,
                FileProbe::Available {
                    modified_unix: 1_010,
                },
                1_010,
            );
        }
        // 两个服务同一活跃时间：按服务稳定顺序去重，DeepSeek 在 Kimi 前。
        assert_eq!(
            tracker.active_providers(1_010),
            vec![Provider::Deepseek, Provider::Kimi]
        );
        // 同一服务的多个额度键也只算一家。
        tracker.observe_quota(
            &reading(Provider::Deepseek, 1, "balance", "CNY", None, "10", 1_020),
            1_020,
        );
        tracker.observe_quota(
            &reading(Provider::Deepseek, 2, "balance", "CNY", None, "10", 1_020),
            1_020,
        );
        tracker.observe_quota(
            &reading(Provider::Deepseek, 1, "balance", "CNY", None, "9", 1_030),
            1_030,
        );
        tracker.observe_quota(
            &reading(Provider::Deepseek, 2, "balance", "CNY", None, "9", 1_030),
            1_030,
        );
        assert_eq!(
            tracker.active_providers(1_030),
            vec![Provider::Deepseek, Provider::Kimi]
        );
    }
}
