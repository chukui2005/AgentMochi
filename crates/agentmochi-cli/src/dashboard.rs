//! Read-only conversion from validated local observations and SQLite samples.
use crate::{
    records,
    report::{CliMetric, SafeMetric},
    summary::{LocalData, local_accounts},
};
use agentmochi_adapters::{BalanceMetric, Decimal};
use agentmochi_core::{config::ConfigStore, model::Provider, summary::DataState};
use agentmochi_ui::{Board, Entry, Series};
use std::path::Path;

fn name(p: Provider) -> &'static str {
    match p {
        Provider::ClaudeCode => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Deepseek => "DeepSeek",
        Provider::Glm => "GLM",
        Provider::Kimi => "Kimi",
        Provider::Openrouter => "OpenRouter",
        Provider::GithubCopilot => "GitHub Copilot",
        Provider::Cursor => "Cursor",
        Provider::Siliconflow => "SiliconFlow",
    }
}

fn metric(m: &SafeMetric) -> Series {
    let make =
        |key: String, label: String, unit: &str, value: Option<Decimal>, reset: Option<i64>| {
            Series {
                key,
                label,
                unit: unit.into(),
                value: value.map(|v| v.normalize().to_string()),
                reset,
                ..Default::default()
            }
        };
    match m {
        SafeMetric::Cli(CliMetric::Quota {
            limit_id,
            duration_minutes,
            remaining_percent,
            reset_at_unix,
            expired,
            ..
        }) => {
            let label = match duration_minutes {
                Some(10080) => "7 d".into(),
                Some(n) if n % 60 == 0 => format!("{} h", n / 60),
                Some(n) => format!("{n} min"),
                None => limit_id.clone(),
            };
            make(
                format!("quota/{limit_id}/{duration_minutes:?}"),
                label,
                "%",
                if *expired == Some(true) {
                    None
                } else {
                    *remaining_percent
                },
                *reset_at_unix,
            )
        }
        SafeMetric::Cli(CliMetric::CodexCredits {
            limit_id, balance, ..
        }) => make(
            format!("credits/{limit_id}"),
            "Credits".into(),
            "",
            *balance,
            None,
        ),
        SafeMetric::Balance(b) => {
            let (kind, currency, value, used) = match b {
                BalanceMetric::Balance(v) => ("Balance", v.currency, v.available, None),
                BalanceMetric::KeyLimit(v) => ("Key", v.currency, v.remaining, v.used),
                BalanceMetric::Credits(v) => ("Credits", v.currency, v.remaining, v.used),
            };
            let mut s = make(
                format!("{kind}/{}", currency.code()),
                kind.into(),
                currency.code(),
                value,
                None,
            );
            s.used = used.map(|v| v.normalize().to_string());
            s
        }
        SafeMetric::Copilot(v) => Series {
            unlimited: v.unlimited,
            ..make(
                format!("copilot/{:?}/{}", v.kind, v.quota_type),
                v.quota_type.clone(),
                "%",
                if v.unlimited {
                    None
                } else {
                    v.remaining_percentage
                },
                v.reset_at_unix,
            )
        },
        // Direction has not been verified. Never label GLM's raw percentage as remaining.
        SafeMetric::Glm(v) => make(
            format!("glm/{:?}/{:?}/{:?}", v.kind, v.unit, v.number),
            format!("{:?}", v.kind),
            "raw %",
            v.percentage,
            v.reset_at_unix,
        ),
    }
}

fn append(series: &mut Vec<Series>, mut sample: Series, at: i64) {
    if sample.reset.is_some_and(|r| r <= at) {
        return;
    }
    let Some(value) = sample.number() else { return };
    let index = series
        .iter()
        .position(|s| s.key == sample.key)
        .unwrap_or_else(|| {
            sample.value = None;
            sample.used = None;
            sample.reset = None;
            series.push(sample);
            series.len() - 1
        });
    series[index].points.push((at, value));
}

pub fn load(root: &Path, urgent: &[agentmochi_core::model::Account]) -> Board {
    let now = agentmochi_ui::now();
    let config = ConfigStore::new(root).load().unwrap_or_default();
    let mut board = Board::default();
    let mut locals = local_accounts(root, &config, now);
    crate::summary::apply_session(root, &mut locals, now, config.refresh_seconds);
    for local in locals {
        let a = local.account;
        let mut series: Vec<_> = match local.data {
            LocalData::Snapshot(s) => s
                .metrics
                .iter()
                .map(|m| {
                    let mut item = metric(m);
                    if matches!(m, SafeMetric::Cli(CliMetric::Quota { .. }))
                        && item.reset.is_some_and(|t| t <= now)
                    {
                        item.value = None;
                    }
                    item
                })
                .collect(),
            LocalData::Claude(c) => c
                .windows
                .iter()
                .map(|w| {
                    metric(&SafeMetric::Cli(CliMetric::Quota {
                        limit_id: w.limit_id.clone(),
                        duration_minutes: w.duration_minutes,
                        reset_at_unix: w.reset_at_unix,
                        remaining_percent: w.remaining_percent(),
                        used_percent: w.used_percent,
                        expired: None,
                    }))
                })
                .collect(),
            LocalData::None => vec![],
        };
        let history = records::query_history(root, a.provider, a.id, 168, now);
        let history_error = history.is_err();
        if let Ok(report) = history {
            for sample in report.samples {
                for m in &sample.metrics {
                    append(&mut series, metric(m), sample.sampled_unix);
                }
            }
        }
        for s in &mut series {
            s.points.sort_by_key(|p| p.0);
        }
        board.entries.push(Entry {
            urgent: urgent.contains(&a),
            id: a.id,
            provider: name(a.provider),
            mark: agentmochi_core::summary::provider_mark(a.provider),
            alias: a.alias,
            series,
            updated: local.observation.last_success_unix,
            stale: local.observation.state != DataState::Ok,
            history_error,
        });
    }
    crate::relays::append_to(&mut board, root, now);
    board
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dashboard_preserves_unlimited_copilot_without_fake_history() {
        let data: SafeMetric = serde_json::from_value(serde_json::json!({
            "kind":"copilot_quota","quota_type":"premium_interactions",
            "entitlement_requests":-1,"remaining_percentage":"100","unlimited":true
        }))
        .unwrap();
        let item = metric(&data);
        assert!(item.unlimited);
        assert!(item.number().is_none());
        assert_eq!(item.title(false), "高级请求");
        let mut history = vec![];
        append(&mut history, item, 100);
        assert!(history.is_empty());
    }

    #[test]
    fn recharge_and_currency_changes_are_separate_balance_samples() {
        let mut series = vec![];
        for (t, c, v) in [(1, "CNY", "2.50"), (2, "USD", "9"), (3, "CNY", "102.5")] {
            let m: SafeMetric = serde_json::from_value(
                serde_json::json!({"kind":"balance","currency":c,"available":v}),
            )
            .unwrap();
            append(&mut series, metric(&m), t);
        }
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].points, [(1, 2.5), (3, 102.5)]);
        assert_eq!(series[1].points, [(2, 9.)]);
        assert!(series.iter().all(|v| v.used.is_none() && v.value.is_none()));
    }
    #[test]
    fn expired_windows_and_unknowns_do_not_become_zero() {
        let mut series = vec![];
        for (duration, reset, value) in [
            (300, 11, Some(62)),
            (300, 10, Some(0)),
            (300, 11, None),
            (10080, 20, Some(44)),
        ] {
            let m = SafeMetric::Cli(CliMetric::Quota {
                limit_id: "a".into(),
                duration_minutes: Some(duration),
                reset_at_unix: Some(reset),
                remaining_percent: value.map(Decimal::from),
                expired: None,
                used_percent: None,
            });
            append(&mut series, metric(&m), 10);
        }
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].points, [(10, 62.)]);
        assert_eq!(series[1].points, [(10, 44.)]);
    }
}
