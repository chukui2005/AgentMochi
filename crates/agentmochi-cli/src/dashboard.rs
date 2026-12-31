//! Read-only conversion from validated local observations and SQLite samples.
mod recent;

use crate::{
    report::{CliMetric, SafeMetric},
    summary::{DeepseekBalance, LocalData, deepseek_issue, local_accounts},
};
use agentmochi_adapters::{BalanceMetric, Decimal};
use agentmochi_core::{config::ConfigStore, model::Provider, summary::DataState};
use agentmochi_ui::{Board, Entry, Series};
use std::path::Path;

fn redact(board: &mut Board) {
    for e in &mut board.entries {
        // The native header and timeline already render the numeric ID.
        e.alias.clear();
        e.renewal_days = None;
        e.series.retain(|s| s.is_percentage());
        for s in &mut e.series {
            s.used = None;
            if !s.key.starts_with("quota/") && !s.key.starts_with("copilot/") && s.unit != "raw %" {
                s.label = String::new();
            }
        }
        if e.series.is_empty() {
            e.series.push(Series {
                key: "private".into(),
                label: "Private".into(),
                ..Default::default()
            });
        }
    }
}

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
            used_percent,
            reset_at_unix,
            expired,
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
                    remaining_percent
                        .or_else(|| used_percent.and_then(|v| Decimal::ONE_HUNDRED.checked_sub(v)))
                },
                *reset_at_unix,
            )
        }
        SafeMetric::Cli(CliMetric::CodexCredits {
            limit_id,
            balance,
            state,
            unlimited,
            ..
        }) => {
            let unlimited =
                *state == agentmochi_adapters::CreditsState::Unlimited || *unlimited == Some(true);
            Series {
                unlimited,
                ..make(
                    format!("credits/{limit_id}"),
                    "Credits".into(),
                    "",
                    if unlimited { None } else { *balance },
                    None,
                )
            }
        }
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
    let mut reader = if locals.is_empty() {
        None
    } else {
        crate::settings::history_store(root).reader().ok()
    };
    for local in locals {
        let issue = deepseek_issue(&local);
        let a = local.account;
        const CHART_ROWS: usize = 168;
        let since = if local.observation.state == DataState::Ok
            && local.session_expires.is_none()
            && matches!(a.provider, Provider::Codex | Provider::ClaudeCode)
        {
            crate::risk::forecast_start(&local.data, a.provider, now)
        } else {
            None
        };
        let history = reader.as_mut().and_then(|db| {
            db.latest_sample_batch(a.provider, a.id, CHART_ROWS, now, since)
                .ok()
        });
        let history_error = history.is_none();
        let (history, invalid) = recent::validated_samples(history.unwrap_or_default(), CHART_ROWS);
        let recent = if let Some(start) = since
            && invalid.is_none_or(|t| t < start)
        {
            let count = history.partition_point(|s| s.sampled_unix >= start);
            recent::Recent::new(
                &history[..count],
                a.provider,
                local.observation.last_success_unix,
                now,
                config.refresh_seconds,
            )
        } else {
            None
        };
        let current = |m: &SafeMetric| {
            let mut item = metric(m);
            if matches!(m, SafeMetric::Cli(CliMetric::Quota { .. }))
                && item.reset.is_some_and(|t| t <= now)
            {
                item.value = None;
            } else if let Some(recent) = &recent {
                item.recent = recent.estimate(m).unwrap_or_default();
            }
            item
        };
        let mut series: Vec<_> = match local.data {
            LocalData::Snapshot(mut s) => {
                if a.provider == Provider::Deepseek {
                    // Prefer funded currencies without comparing or converting their amounts.
                    s.metrics.sort_by_key(|m| match m {
                        SafeMetric::Balance(BalanceMetric::Balance(b)) => match b.available {
                            Some(v) if v > Decimal::ZERO => 0,
                            Some(_) => 1,
                            None => 2,
                        },
                        _ => 2,
                    });
                }
                s.metrics
                    .iter()
                    .map(|m| {
                        let mut item = current(m);
                        match issue {
                            Some(DeepseekBalance::Unavailable) => {
                                item.label = "API unavailable".into()
                            }
                            Some(DeepseekBalance::Pending) => {
                                item.label = "Balance unconfirmed".into()
                            }
                            _ => {}
                        }
                        item
                    })
                    .collect()
            }
            LocalData::Claude(c) => c
                .windows
                .iter()
                .map(|w| {
                    current(&SafeMetric::Cli(CliMetric::Quota {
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
        for sample in history.into_iter().take(CHART_ROWS) {
            for m in &sample.metrics {
                append(&mut series, metric(m), sample.sampled_unix);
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
            stale: local.observation.state != DataState::Ok && issue.is_none(),
            history_error,
            renewal_days: None,
        });
    }
    let privacy = agentmochi_core::settings::SettingsStore::new(root).privacy();
    if privacy {
        redact(&mut board);
    } else {
        use agentmochi_core::subscriptions;
        if let Ok(plans) = subscriptions::load(root, &config.accounts)
            && !plans.is_empty()
        {
            let today = subscriptions::today();
            for entry in &mut board.entries {
                entry.renewal_days = plans
                    .iter()
                    .find(|p| p.id == entry.id)
                    .and_then(|p| p.days(&today).ok());
            }
        }
        crate::relays::append_to(&mut board, root, now);
    }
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

#[cfg(test)]
mod privacy_tests {
    use super::*;
    use crate::{accounts, cache, panel, settings};
    use agentmochi_core::{
        settings::{Language, Settings, SettingsForm, SettingsStore},
        subscriptions::{self, Plan, Task},
        summary::Preferences,
    };

    #[test]
    fn private_surfaces_hide_amounts_and_renewals_without_changing_account_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = ConfigStore::new(root);
        let a = accounts::add(root, &store, Provider::Deepseek, "Synthetic", true).unwrap();
        let now = agentmochi_ui::now();
        let snapshot = cache::Snapshot {
            status: cache::SnapshotStatus::Ok,
            last_success_unix: Some(now),
            last_attempt_unix: now,
            metrics: vec![
                serde_json::from_value(
                    serde_json::json!({"kind":"balance","currency":"CNY","available":"37.51"}),
                )
                .unwrap(),
            ],
        };
        assert_eq!(
            cache::write_snapshot_locked(
                &store,
                root,
                &store.load().unwrap(),
                a.provider,
                a.id,
                snapshot
            )
            .unwrap(),
            cache::WriteOutcome::Written
        );
        let p = Plan {
            title: "Test".into(),
            price: "31.90".into(),
            ..Plan::new(&a)
        };
        subscriptions::execute(root, Task::Save { old: None, new: p }).unwrap();
        let data = load(root, &[]);
        assert_eq!(data.entries[0].renewal_days, Some(0));
        assert_eq!(data.entries[0].series[0].value.as_deref(), Some("37.51"));
        let mut f = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180);
        f.privacy = true;
        assert!(
            settings::apply_settings_form(root, &f, now)
                .unwrap()
                .privacy
        );
        let panel = panel::build_panel(root, now, "");
        let row = &panel.rows[0];
        assert_eq!(row.account, a);
        assert_eq!(row.public_alias(), "••••");
        assert!(row.confirmation.is_none() && row.hover.readings.is_empty());
        assert!(!row.lines.join(" ").contains("37.51"));
        assert!(
            panel
                .summary
                .cells
                .iter()
                .all(|c| !c.text.contains("37.51"))
        );
        let data = load(root, &[]);
        let e = &data.entries[0];
        assert!(e.alias.is_empty());
        assert_eq!(e.renewal_days, None);
        assert_eq!(e.series[0].key, "private");
        assert!(e.series[0].value.is_none() && e.series[0].points.is_empty());
        f.privacy = false;
        settings::apply_settings_form(root, &f, now).unwrap();
        assert!(!SettingsStore::new(root).privacy());
        let restored = load(root, &[]);
        assert_eq!(restored.entries[0].alias, "Synthetic");
        assert_eq!(
            restored.entries[0].series[0].value.as_deref(),
            Some("37.51")
        );
        accounts::delete(root, &store, a.id, &|_, _| true, now).unwrap();
        assert!(subscriptions::load(root, &[a]).unwrap().is_empty());
    }

    #[test]
    fn privacy_survives_corrupt_settings_and_invalid_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = SettingsStore::new(root);
        assert!(!store.privacy());
        std::fs::write(root.join("privacy.json"), b"corrupt").unwrap();
        assert!(store.privacy());
        let mut f = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180);
        f.refresh_seconds = 0;
        assert!(settings::apply_settings_form(root, &f, 1).is_err());
        std::fs::write(store.path(), b"bad").unwrap();
        assert!(store.load_or_default().privacy);
        let mut alert = agentmochi_windows::UiEvent {
            account_id: 12,
            provider: Provider::Codex,
            kind: agentmochi_core::alerts::EventKind::Panic,
            level: agentmochi_core::risk::RiskLevel::Emergency,
            metric_key: "quota".into(),
            period_key: "week".into(),
            reset_at_unix: None,
            title: "Synthetic".into(),
            body: "USD 37.51".into(),
            language: Language::EnUs,
        };
        alert.redact("Codex", Language::ZhCn);
        assert_eq!(alert.title, "Codex");
        assert!(!alert.body.contains("37.51"));
    }

    #[test]
    fn privacy_retains_percentages_only_and_drops_used_amounts() {
        let mut b = Board {
            update_ready: false,
            entries: vec![Entry {
                id: 11,
                alias: "Example".into(),
                renewal_days: Some(4),
                series: vec![
                    Series {
                        key: "quota/window".into(),
                        label: "7 d".into(),
                        unit: "%".into(),
                        value: Some("24".into()),
                        used: Some("11.99".into()),
                        ..Default::default()
                    },
                    Series {
                        key: "credits/x".into(),
                        unit: "".into(),
                        value: Some("565".into()),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
        };
        redact(&mut b);
        let e = &b.entries[0];
        assert!(e.alias.is_empty());
        assert_eq!(e.renewal_days, None);
        assert_eq!(e.series.len(), 1);
        assert_eq!(e.series[0].value.as_deref(), Some("24"));
        assert!(e.series[0].used.is_none());
    }
}
