//! A read-only view of the already-loaded dashboard history. Identity and
//! recency come from the current observation, never from display labels.
use crate::{
    records::{self, HistorySampleView},
    report::{CliMetric, SafeMetric},
    risk,
};
use agentmochi_adapters::Decimal;
use agentmochi_core::{
    forecast::{MIN_QUOTA_SAMPLES, QUOTA_WINDOW_SECONDS, rolling_quota},
    history::SampleBatch,
    model::Provider,
};
use agentmochi_ui::RecentUsage;

const MIN_SPAN_SECONDS: i64 = 5 * 60;

/// Keep the original chart boundary even when decoding drops a row. The
/// extra samples are useful only for a continuous estimate.
pub(super) fn validated_samples(
    batch: SampleBatch,
    chart_limit: usize,
) -> (Vec<HistorySampleView>, Option<i64>) {
    let mut views = Vec::with_capacity(batch.samples.len());
    let mut invalid = batch.newest_invalid_unix;
    for (index, sample) in batch.samples.into_iter().enumerate() {
        if index >= chart_limit && invalid.is_some() {
            break;
        }
        let at = sample.sampled_unix;
        if let Some(view) = records::validated_sample(sample) {
            views.push(view);
        } else {
            invalid = invalid.max(Some(at));
        }
    }
    (views, invalid)
}

fn latest_per_second(
    samples: &[HistorySampleView],
) -> impl DoubleEndedIterator<Item = &HistorySampleView> {
    samples
        .chunk_by(|a, b| a.sampled_unix == b.sampled_unix)
        .map(|group| &group[0])
}

pub(super) struct Recent<'a> {
    samples: &'a [HistorySampleView],
    provider: Provider,
    distinct: usize,
    now: i64,
    freshness: i64,
}

impl<'a> Recent<'a> {
    /// Newest first, with the last correction first within a second.
    pub fn new(
        recent: &'a [HistorySampleView],
        provider: Provider,
        updated: Option<i64>,
        now: i64,
        refresh_seconds: u32,
    ) -> Option<Self> {
        let updated = updated?;
        let oldest_sample_unix = recent.last()?.sampled_unix;
        if recent.first()?.sampled_unix != updated
            || updated > now
            || crate::cache::is_stale(updated, refresh_seconds, now)
            || updated.saturating_sub(oldest_sample_unix) < MIN_SPAN_SECONDS
        {
            return None;
        }
        let distinct = latest_per_second(recent).count();
        if distinct < MIN_QUOTA_SAMPLES {
            return None;
        }
        Some(Self {
            samples: recent,
            provider,
            distinct,
            now,
            freshness: crate::cache::freshness_seconds(refresh_seconds),
        })
    }

    pub fn estimate(&self, metric: &SafeMetric) -> Option<Vec<RecentUsage>> {
        let SafeMetric::Cli(CliMetric::Quota {
            limit_id,
            duration_minutes: Some(duration @ 1..),
            reset_at_unix: Some(reset),
            ..
        }) = metric
        else {
            return None;
        };
        let agentmochi_core::summary::Value::Percent(remaining) =
            crate::summary::metric_value(metric, self.now)?
        else {
            return None;
        };
        let anchor = (self.provider == Provider::Codex).then_some(*reset);
        let points = risk::quota_series_from_history(
            latest_per_second(self.samples).rev(),
            limit_id,
            Some(*duration),
            self.now,
            anchor,
        );
        // A missing reset, absent window or expired sample cannot silently
        // turn two runs into one, even when the time gap happens to be short.
        if points.len() != self.distinct {
            return None;
        }
        let last = points.last()?;
        if last.remaining_percent != remaining || last.reset_at_unix != *reset {
            return None;
        }
        // A cached dashboard can outlive the first point of the rolling
        // window. Prepare only the changes due before this reading expires.
        let expires = last
            .sampled_unix
            .saturating_add(self.freshness)
            .min(reset.saturating_sub(1));
        let mut rates: Vec<RecentUsage> = Vec::new();
        let mut last_hourly = None;
        for usage in rolling_quota(&points, self.now, self.freshness) {
            if usage
                .last_sample_unix
                .saturating_sub(usage.first_sample_unix)
                < MIN_SPAN_SECONDS
            {
                break;
            }
            let hourly = usage
                .rate_per_minute
                .checked_mul(Decimal::from(60))?
                .round_dp(1);
            let valid_through =
                expires.min(usage.first_sample_unix.saturating_add(QUOTA_WINDOW_SECONDS));
            let exhaustion = usage.exhausts_before_reset.then_some(usage.eta_unix);
            if let Some(prev) = rates.last_mut()
                && last_hourly == Some(hourly)
                && prev.exhaustion == exhaustion
            {
                prev.valid_through = valid_through;
            } else {
                last_hourly = Some(hourly);
                rates.push(RecentUsage {
                    points_per_hour: if hourly.is_zero() {
                        "<0.1".into()
                    } else {
                        hourly.normalize().to_string()
                    },
                    valid_through,
                    exhaustion,
                });
            }
            if valid_through == expires {
                break;
            }
        }
        (!rates.is_empty()).then_some(rates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::history::Sample;

    const NOW: i64 = 10_000;
    const END: i64 = NOW + 4_500;

    fn point(at: i64, remaining: u32, end: i64) -> HistorySampleView {
        HistorySampleView {
            sampled_unix: at,
            metrics: vec![SafeMetric::Cli(CliMetric::Quota {
                limit_id: "codex".into(),
                duration_minutes: Some(300),
                remaining_percent: Some(remaining.into()),
                reset_at_unix: Some(end),
                used_percent: None,
                expired: None,
            })],
        }
    }

    fn history() -> Vec<HistorySampleView> {
        vec![
            point(NOW, 24, END),
            point(NOW - 150, 25, END),
            point(NOW - 300, 26, END),
        ]
    }

    fn window(rows: &[HistorySampleView]) -> Recent<'_> {
        Recent::new(rows, Provider::Codex, Some(NOW), NOW, 180).unwrap()
    }

    #[test]
    fn balances_credits_and_unconfirmed_percentages_do_not_imply_quota() {
        let rows = history();
        let recent = window(&rows);
        let balance: SafeMetric = serde_json::from_value(serde_json::json!({
            "kind":"balance","currency":"CNY","available":"24"
        }))
        .unwrap();
        let raw: SafeMetric = serde_json::from_value(serde_json::json!({
            "kind":"tokens_limit", "percentage":"24", "reset_at_unix":END
        }))
        .unwrap();
        let credits = SafeMetric::Cli(CliMetric::CodexCredits {
            limit_id: "codex".into(),
            state: agentmochi_adapters::CreditsState::Unlimited,
            has_credits: None,
            unlimited: Some(true),
            balance: Some(24.into()),
        });
        for metric in [balance, raw, credits] {
            assert!(recent.estimate(&metric).is_none());
        }
    }

    #[test]
    fn local_rows_do_not_mix_accounts_or_leak_aliases() {
        use crate::{accounts, claude, dashboard, records};
        use agentmochi_core::{config::ConfigStore, settings::SettingsStore};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = ConfigStore::new(root);
        let now = agentmochi_ui::now();
        let end = now + 4500;
        let save = |alias, latest: i64, drop_first: bool| {
            let a = accounts::add(root, &store, Provider::ClaudeCode, alias, true).unwrap();
            let data = serde_json::json!({"rate_limits":{"five_hour":{"used_percentage":76,"resets_at":end}}}).to_string();
            assert!(claude::bridge_sample(
                root,
                &store,
                a.id,
                &mut data.as_bytes(),
                latest
            ));
            for (age, remaining) in [(300, 26u32), (150, 25), (0, 24)] {
                if drop_first && age == 300 {
                    continue;
                }
                let metrics = [SafeMetric::Cli(CliMetric::Quota {
                    limit_id: "five_hour".into(),
                    duration_minutes: Some(300),
                    remaining_percent: Some(remaining.into()),
                    used_percent: None,
                    reset_at_unix: Some(end),
                    expired: None,
                })];
                assert!(records::record_success(
                    root,
                    a.provider,
                    a.id,
                    latest - age,
                    latest - age,
                    &metrics
                ));
            }
            a.id
        };
        let a = save("Synthetic-A", now, false);
        let b = save("Synthetic-B", now, true);
        let stale = save("Synthetic-C", now - 7200, false);
        SettingsStore::new(root).set_privacy(true).unwrap();
        let board = dashboard::load(root, &[]);
        let series = |id| {
            let entry = board.entries.iter().find(|e| e.id == id).unwrap();
            assert!(entry.alias.is_empty());
            &entry.series[0]
        };
        assert_eq!(
            series(a).points,
            [(now - 300, 26.), (now - 150, 25.), (now, 24.)]
        );
        assert_eq!(series(a).recent.first().unwrap().points_per_hour, "24");
        assert_eq!(series(b).points.len(), 2);
        assert!(series(b).recent.is_empty());
        assert!(series(stale).recent.is_empty());
        assert_eq!(series(stale).points.len(), 3);
    }

    #[test]
    fn a_dense_quota_window_keeps_enough_history_for_an_estimate() {
        let rows: Vec<_> = (0..=QUOTA_WINDOW_SECONDS)
            .map(|i| point(NOW - i, 24 + (i / 60) as u32, END))
            .collect();
        let rates = Recent::new(&rows, Provider::Codex, Some(NOW), NOW, 1)
            .unwrap()
            .estimate(&rows[0].metrics[0])
            .unwrap();
        assert_eq!(rates[0].points_per_hour, "60");
        assert_eq!(rates.last().unwrap().valid_through, NOW + 2);
    }

    #[test]
    fn advances_the_half_hour_window_and_limits_estimates_to_two_refreshes() {
        let rows: Vec<_> = (0..=6)
            .map(|i| point(NOW - i * 300, 24 + i as u32 + u32::from(i == 6), END))
            .collect();
        let rates = window(&rows).estimate(&rows[0].metrics[0]).unwrap();
        assert_eq!(
            rates
                .iter()
                .map(|r| (r.points_per_hour.as_str(), r.valid_through))
                .collect::<Vec<_>>(),
            [("14", NOW), ("12", NOW + 360)]
        );

        // A 60 s minimum gap allowance between points never extends cache validity.
        let rows: Vec<_> = (0..=6)
            .map(|i| point(NOW - i * 50, 24 + i as u32, END))
            .collect();
        let at = |now| Recent::new(&rows, Provider::Codex, Some(NOW), now, 10);
        assert_eq!(
            at(NOW + 20).unwrap().estimate(&rows[0].metrics[0]).unwrap()[0].valid_through,
            NOW + 20
        );
        assert!(at(NOW + 21).is_none());
    }

    #[test]
    fn hourly_rate_uses_distinct_seconds_and_the_last_correction() {
        let mut rows = history();
        let current = rows[0].metrics[0].clone();
        rows.insert(1, point(NOW, 0, END));
        let usage = &window(&rows).estimate(&current).unwrap()[0];
        assert_eq!(usage.points_per_hour, "24");
        assert_eq!(usage.exhaustion, Some(NOW + 3600));
        assert_eq!(usage.valid_through, NOW + 360);
        rows.remove(2);
        assert!(Recent::new(&rows, Provider::Codex, Some(NOW), NOW, 180).is_none());
    }

    #[test]
    fn only_codex_has_one_second_of_rounding_tolerance() {
        let mut rows = history();
        let current = rows[0].metrics[0].clone();
        rows[2] = point(NOW - 300, 26, END + 1);
        assert!(window(&rows).estimate(&current).is_some());
        let mut claude = window(&rows);
        claude.provider = Provider::ClaudeCode;
        assert!(claude.estimate(&current).is_none());
        rows[2] = point(NOW - 300, 26, END + 2);
        assert!(window(&rows).estimate(&current).is_none());
    }

    const UNKNOWN: &str = r#"[{"kind":"unknown"}]"#;

    fn sample(at: i64, json: &str) -> Sample {
        Sample {
            provider: Provider::Codex,
            account_id: 1,
            sampled_unix: at,
            metrics_json: json.into(),
        }
    }

    #[test]
    fn a_semantically_invalid_metric_reports_the_latest_discontinuity() {
        for (at, newest) in [(NOW - 20, NOW - 10), (NOW, NOW)] {
            let batch = SampleBatch {
                newest_invalid_unix: Some(NOW - 10),
                samples: vec![sample(at, UNKNOWN)],
            };
            let (valid, invalid) = validated_samples(batch, 1);
            assert!(valid.is_empty());
            assert_eq!(invalid, Some(newest));
        }
    }

    #[test]
    fn estimate_only_rows_cannot_replace_a_bad_chart_reading() {
        let json = records::canonical_metrics(&point(NOW, 24, END).metrics).unwrap();
        let batch = SampleBatch {
            samples: vec![
                sample(NOW, &json),
                sample(NOW - 1, UNKNOWN),
                sample(NOW - 2, &json),
            ],
            ..Default::default()
        };
        let (chart, invalid) = validated_samples(batch, 2);
        assert_eq!(chart.len(), 1);
        assert_eq!(chart[0].sampled_unix, NOW);
        assert_eq!(invalid, Some(NOW - 1));
    }

    #[test]
    fn matching_current_window_and_recent_observation_are_required() {
        let rows = history();
        for (updated, now) in [
            (None, NOW),
            (Some(NOW - 1), NOW),
            (Some(NOW), NOW - 1),
            (Some(NOW), NOW + 361),
        ] {
            assert!(Recent::new(&rows, Provider::Codex, updated, now, 180).is_none());
        }
        let recent = window(&rows);
        assert!(recent.estimate(&point(NOW, 23, END).metrics[0]).is_none());
        for invalid in 0..5 {
            let mut current = rows[0].metrics[0].clone();
            let SafeMetric::Cli(CliMetric::Quota {
                limit_id,
                duration_minutes,
                reset_at_unix,
                expired,
                remaining_percent,
                ..
            }) = &mut current
            else {
                unreachable!()
            };
            match invalid {
                0 => *limit_id = "other".into(),
                1 => *duration_minutes = Some(10_080),
                2 => *reset_at_unix = None,
                3 => *expired = Some(true),
                _ => *remaining_percent = None,
            }
            assert!(recent.estimate(&current).is_none());
        }
    }

    #[test]
    fn reject_brief_bursts_recovery_gaps_and_flat_rates() {
        let baseline = history();
        let current = &baseline[0].metrics[0];
        for first in [
            point(NOW - 299, 26, END),
            point(NOW - 511, 26, END),
            point(NOW - 300, 23, END),
        ] {
            let mut rows = history();
            rows[2] = first;
            assert!(
                Recent::new(&rows, Provider::Codex, Some(NOW), NOW, 180)
                    .and_then(|recent| recent.estimate(current))
                    .is_none()
            );
        }
        let flat = [
            point(NOW, 24, END),
            point(NOW - 150, 24, END),
            point(NOW - 300, 24, END),
        ];
        assert!(window(&flat).estimate(current).is_none());
    }

    #[test]
    fn a_short_gap_with_an_invalid_observation_is_not_continuous() {
        let mut samples = history();
        let mut missing = point(NOW - 60, 25, END);
        if let SafeMetric::Cli(CliMetric::Quota { reset_at_unix, .. }) = &mut missing.metrics[0] {
            *reset_at_unix = None;
        }
        samples.insert(1, missing);
        assert!(window(&samples).estimate(&samples[0].metrics[0]).is_none());
        // A replacement that drops this window supersedes the old reading.
        samples[1].sampled_unix = NOW - 150;
        assert!(window(&samples).estimate(&samples[0].metrics[0]).is_none());
    }

    #[test]
    fn shows_the_rate_without_an_eta_if_reset_comes_first() {
        let rows = [
            point(NOW, 24, NOW + 3600),
            point(NOW - 150, 25, NOW + 3600),
            point(NOW - 300, 26, NOW + 3600),
        ];
        let usage = &window(&rows).estimate(&rows[0].metrics[0]).unwrap()[0];
        assert_eq!(usage.points_per_hour, "24");
        assert_eq!(usage.exhaustion, None);
    }
}
