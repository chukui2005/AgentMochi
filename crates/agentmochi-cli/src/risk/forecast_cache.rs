//! 仅由托盘摘要线程持有。保存参与计算的历史，不保存风险或预测结果，
//! 也不让 SQLite 连接、事务或一次性授权读数跨轮次驻留。

use super::{DAY, ForecastHistory, HistoryPoint, forecast_start};
use crate::{
    cache::Snapshot,
    claude::ClaudeSample,
    report::{CliMetric, SafeMetric},
    summary::{LocalAccount, LocalData},
};
use agentmochi_adapters::BalanceMetric;
use agentmochi_core::{
    forecast::{BALANCE_DAYS, BalancePoint},
    history::{HistoryChangeToken, HistoryOptions, HistoryStore},
    model::Provider,
};
use std::{collections::BTreeMap, path::PathBuf, time::Instant};

const MAX_ACCOUNTS: usize = 16;
const MAX_HISTORY_BYTES: usize = 2 * 1024 * 1024;
const TTL_SECONDS: i64 = 30;

#[derive(Default)]
pub(crate) struct ForecastCache {
    root: PathBuf,
    token: Option<HistoryChangeToken>,
    options: HistoryOptions,
    now: i64,
    entries: BTreeMap<u64, Entry>,
    loaded: bool,
}

struct Entry {
    provider: Provider,
    source: Source,
    at: i64,
    loaded_at: Instant,
    history: ForecastHistory,
    bytes: usize,
}

enum Source {
    Snapshot(Snapshot),
    Claude(ClaudeSample),
}

impl Entry {
    fn valid(&self, local: &LocalAccount, now: i64) -> bool {
        self.provider == local.account.provider
            && now.saturating_sub(self.at) < TTL_SECONDS
            && self.loaded_at.elapsed().as_secs() < TTL_SECONDS as u64
            && match (&self.source, &local.data) {
                (Source::Snapshot(previous), LocalData::Snapshot(current)) => previous == current,
                (Source::Claude(previous), LocalData::Claude(current)) => previous == current,
                _ => false,
            }
    }
}

fn cacheable(local: &LocalAccount, options: HistoryOptions, now: i64) -> bool {
    if local.session_expires.is_some()
        || local
            .observation
            .last_success_unix
            .is_some_and(|sample| sample > now)
        || !local.account.enabled
        || forecast_start(&local.data, local.account.provider, now).is_none()
    {
        return false;
    }
    // 短保留期的边界每秒滑动，日首值可能在没有新写入时被淘汰。
    if options.history_retention_days() <= BALANCE_DAYS as u32
        && let LocalData::Snapshot(snapshot) = &local.data
        && snapshot
            .metrics
            .iter()
            .any(|metric| matches!(metric, SafeMetric::Balance(BalanceMetric::Balance(_))))
    {
        return false;
    }
    true
}

// 历史只存有效限额与压缩后的余额点。按实际分配的容量和字符串长度计入预算。
// 作为缓存键的本地快照另受账号数和文件读取上限约束。
fn history_bytes(history: &ForecastHistory) -> usize {
    let mut bytes = history.quotas.capacity() * size_of::<HistoryPoint>();
    for point in &history.quotas {
        bytes += point.metrics.capacity() * size_of::<SafeMetric>();
        for metric in &point.metrics {
            bytes += match metric {
                SafeMetric::Cli(CliMetric::Quota { limit_id, .. }) => limit_id.capacity(),
                SafeMetric::Copilot(limit) => limit.quota_type.capacity(),
                _ => 0,
            };
        }
    }
    for series in history.balances.values() {
        bytes += series.points.capacity() * size_of::<BalancePoint>();
    }
    bytes
}

impl ForecastCache {
    pub(super) fn prepare(&mut self, store: &HistoryStore, locals: &[LocalAccount], now: i64) {
        self.loaded = false;
        // SQL reads stop at "now". After a backwards clock jump, a new
        // cache would omit rows that will become visible again as time catches
        // up. Read through until the old horizon, even with an unchanged DB.
        if self.root == store.root() && now < self.now {
            self.entries.clear();
            self.token = None;
            return;
        }
        let options = store.options();
        let token = if locals.iter().any(|local| cacheable(local, options, now)) {
            store.change_token().ok()
        } else {
            None
        };
        if token.is_none() {
            self.entries.clear();
            self.token = None;
            return;
        }
        if self.token != token
            || self.options != options
            || self.root != store.root()
            || now.div_euclid(DAY) != self.now.div_euclid(DAY)
        {
            self.entries.clear();
            self.root = store.root().to_owned();
            self.options = options;
            self.token = token;
        } else {
            self.entries.retain(|id, entry| {
                locals.iter().any(|local| {
                    local.account.id == *id
                        && entry.valid(local, now)
                        && cacheable(local, options, now)
                })
            });
        }
        self.now = now;
    }

    pub(super) fn get(&self, account_id: u64) -> Option<&ForecastHistory> {
        self.entries.get(&account_id).map(|entry| &entry.history)
    }

    pub(super) fn remember(&mut self, local: &LocalAccount, history: ForecastHistory) {
        if self.token.is_none()
            || self.entries.len() >= MAX_ACCOUNTS
            || !cacheable(local, self.options, self.now)
        {
            return;
        }
        let bytes = history_bytes(&history);
        if bytes
            + self
                .entries
                .values()
                .map(|entry| entry.bytes)
                .sum::<usize>()
            > MAX_HISTORY_BYTES
        {
            return;
        }
        let source = match &local.data {
            LocalData::Snapshot(snapshot) => Source::Snapshot(snapshot.clone()),
            LocalData::Claude(sample) => Source::Claude(sample.clone()),
            LocalData::None => return,
        };
        self.loaded = true;
        self.entries.insert(
            local.account.id,
            Entry {
                provider: local.account.provider,
                source,
                at: self.now,
                loaded_at: Instant::now(),
                history,
                bytes,
            },
        );
    }

    pub(super) fn changed_during_load(&self, store: &HistoryStore) -> bool {
        self.loaded && self.token != store.change_token().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cache::SnapshotStatus,
        risk::{ForecastView, assess_locals, assess_locals_with_cache},
    };
    use agentmochi_core::{
        config::Config,
        forecast::{ForecastBlocker, QUOTA_WINDOW_SECONDS},
        model::Account,
        settings::Settings,
        summary::{AccountObservation, DataState},
    };

    const NOW: i64 = 8 * DAY + 3000;
    const QUOTA: &str = r#"[{"kind":"quota","limit_id":"primary","duration_minutes":300,"reset_at_unix":700000,"remaining_percent":"40"}]"#;

    fn account(id: u64, provider: Provider, metrics: &str) -> LocalAccount {
        LocalAccount {
            account: Account {
                id,
                provider,
                alias: "offline".into(),
                enabled: true,
            },
            data: LocalData::Snapshot(Snapshot {
                status: SnapshotStatus::Ok,
                last_success_unix: Some(NOW),
                last_attempt_unix: NOW,
                metrics: serde_json::from_str(metrics).unwrap(),
            }),
            observation: AccountObservation {
                provider,
                account_id: id,
                state: DataState::Ok,
                values: vec![],
                last_success_unix: Some(NOW),
            },
            session_expires: None,
        }
    }

    #[test]
    fn reuses_inputs_but_recomputes_rolling_window_and_checks_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = HistoryStore::new(root);
        let mut cache = ForecastCache::default();
        let locals = [account(1, Provider::Codex, QUOTA)];
        let config = Config {
            refresh_seconds: 600,
            ..Config::default()
        };
        let settings = Settings::default();
        let evaluate = |cache: &mut ForecastCache, now| {
            let result =
                assess_locals_with_cache(root, &config, &locals, &settings, now, Some(cache));
            assert_eq!(
                result,
                assess_locals(root, &config, &locals, &settings, now)
            );
            result[&1].metrics[0].forecast.clone()
        };
        assert!(matches!(
            evaluate(&mut cache, NOW - 1),
            ForecastView::Unavailable(_)
        ));
        assert!(!store.path().exists());
        for (seconds, remaining) in [(QUOTA_WINDOW_SECONDS, "80"), (900, "60")] {
            store
                .record_sample(
                    Provider::Codex,
                    1,
                    NOW - seconds,
                    &QUOTA.replace("40", remaining),
                )
                .unwrap();
        }
        assert!(matches!(evaluate(&mut cache, NOW), ForecastView::Quota(_)));
        assert_eq!(
            evaluate(&mut cache, NOW + 1),
            ForecastView::Unavailable(ForecastBlocker::NotEnoughSamples)
        );
        assert_eq!(cache.entries[&1].at, NOW);
        evaluate(&mut cache, NOW + TTL_SECONDS);
        assert_eq!(cache.entries[&1].at, NOW + TTL_SECONDS);
        evaluate(&mut cache, NOW + 2);
        assert!(cache.entries.is_empty());
        evaluate(&mut cache, NOW + TTL_SECONDS);
        assert_eq!(cache.entries[&1].at, NOW + TTL_SECONDS);
    }

    #[test]
    fn clock_recovery_sees_samples_beyond_the_temporary_cutoff() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = HistoryStore::new(root);
        let mut cache = ForecastCache::default();
        let locals = [account(1, Provider::Codex, QUOTA)];
        for (seconds, remaining) in [(1200, "80"), (10, "60")] {
            store
                .record_sample(
                    Provider::Codex,
                    1,
                    NOW - seconds,
                    &QUOTA.replace("40", remaining),
                )
                .unwrap();
        }
        let config = Config {
            refresh_seconds: 600,
            ..Config::default()
        };
        let settings = Settings::default();
        for now in [NOW, NOW - 15, NOW - 11, NOW] {
            let result =
                assess_locals_with_cache(root, &config, &locals, &settings, now, Some(&mut cache));
            assert_eq!(
                result,
                assess_locals(root, &config, &locals, &settings, now)
            );
            if now == NOW {
                assert_eq!(cache.entries[&1].history.quotas.len(), 2);
            } else {
                assert!(cache.entries.is_empty());
            }
        }
    }

    #[test]
    fn invalidates_on_replacement_day_root_retention_or_temporary_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(dir.path());
        let short = HistoryStore::with_options(dir.path(), HistoryOptions::new(7, 7));
        let other = HistoryStore::new(dir.path().join("other"));
        let mut cache = ForecastCache::default();
        let mut local = account(
            1,
            Provider::Deepseek,
            r#"[{"kind":"balance","currency":"CNY","available":"8"}]"#,
        );
        let mut cycle = |store: &HistoryStore, local: &LocalAccount, now, expected| {
            cache.prepare(store, std::slice::from_ref(local), now);
            if cache.get(local.account.id).is_none() {
                cache.remember(local, ForecastHistory::default());
            }
            assert_eq!(
                cache.entries.get(&local.account.id).map(|row| row.at),
                expected
            );
        };
        let midnight = 9 * DAY;
        cycle(&store, &local, midnight - 1, Some(midnight - 1));
        cycle(&store, &local, midnight, Some(midnight));
        cycle(&other, &local, midnight + 1, Some(midnight + 1));
        cycle(&store, &local, midnight + 2, Some(midnight + 2));
        local.account.provider = Provider::Kimi;
        cycle(&store, &local, midnight + 3, Some(midnight + 3));
        if let LocalData::Snapshot(snapshot) = &mut local.data {
            snapshot.metrics =
                serde_json::from_str(r#"[{"kind":"balance","currency":"CNY","available":"7"}]"#)
                    .unwrap();
        }
        cycle(&store, &local, midnight + 4, Some(midnight + 4));
        cycle(&short, &local, midnight + 5, None);
        cycle(&store, &local, midnight + 6, Some(midnight + 6));
        local.session_expires = Some(midnight + 100);
        cycle(&store, &local, midnight + 7, None);
    }

    #[test]
    fn bounded_and_drops_removed_accounts_or_failed_reads() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(dir.path());
        let mut cache = ForecastCache::default();
        let locals: Vec<_> = (1..=MAX_ACCOUNTS as u64 + 1)
            .map(|id| account(id, Provider::Codex, QUOTA))
            .collect();
        cache.prepare(&store, &locals, NOW);
        for local in &locals {
            cache.remember(local, ForecastHistory::default());
        }
        assert_eq!(cache.entries.len(), MAX_ACCOUNTS);
        cache.prepare(&store, &locals[2..3], NOW + 1);
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.get(3).is_some());
        cache.prepare(&store, &[], NOW + 2);
        assert!(cache.entries.is_empty());
        cache.prepare(&store, &locals, NOW + 3);
        let huge = ForecastHistory {
            quotas: Vec::with_capacity(MAX_HISTORY_BYTES / size_of::<HistoryPoint>() + 1),
            ..ForecastHistory::default()
        };
        cache.remember(&locals[0], huge);
        assert!(cache.entries.is_empty());
        std::fs::write(store.path(), b"invalid fixture").unwrap();
        assess_locals_with_cache(
            dir.path(),
            &Config::default(),
            &locals[..1],
            &Settings::default(),
            NOW + 4,
            Some(&mut cache),
        );
        assert!(cache.entries.is_empty());
    }
}
