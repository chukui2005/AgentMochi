//! v0.0.12 预测、告警与 精灵绑定的离线回归：临时目录、虚构数据。

use agentmochi_cli::{
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome},
    panel::build_panel,
    quota::now_unix,
    risk::{self, ForecastView},
    settings::history_store,
    summary::build_summary,
};
use agentmochi_core::{
    alerts::{AlertStore, EventKind, MUTE_ONE_HOUR_SECONDS},
    config::ConfigStore,
    model::{Account, Provider},
    settings::{Settings, SettingsStore},
};
use std::{fs, path::Path};

fn setup(dir: &Path, accounts: Vec<Account>) -> (ConfigStore, std::path::PathBuf) {
    let root = dir.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store.update(|config| config.accounts = accounts).unwrap();
    (store, root)
}

fn account(id: u64, provider: Provider, alias: &str) -> Account {
    Account {
        id,
        provider,
        alias: alias.to_owned(),
        enabled: true,
    }
}

fn write_claude_sample(root: &Path, id: u64, observed: i64, used: &str, reset: i64) {
    let dir = root.join("quota").join("claude");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{id}.json")),
        format!(
            r#"{{"schema_version":1,"account_id":{id},"observed_at_unix":{observed},"windows":[{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{reset},"used_percent":"{used}"}}]}}"#
        ),
    )
    .unwrap();
}

fn quota_metric_json(remaining: &str, reset: i64) -> String {
    let used = 100 - remaining.parse::<i64>().unwrap();
    format!(
        r#"[{{"kind":"quota","limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{reset},"used_percent":"{used}","remaining_percent":"{remaining}"}}]"#
    )
}

fn balance_metric_json(available: &str) -> String {
    format!(r#"[{{"kind":"balance","currency":"CNY","available":"{available}"}}]"#)
}

fn write_snapshot(
    root: &Path,
    store: &ConfigStore,
    account: &Account,
    metrics_json: &str,
    now: i64,
) {
    let config = store.load().unwrap();
    let metrics: Vec<agentmochi_cli::report::SafeMetric> =
        serde_json::from_str(metrics_json).unwrap();
    let outcome = cache::write_snapshot_locked(
        store,
        root,
        &config,
        account.provider,
        account.id,
        Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(now),
            last_attempt_unix: now,
            metrics,
        },
    )
    .unwrap();
    assert_eq!(outcome, WriteOutcome::Written);
}

#[test]
fn quota_prediction_requires_strictly_before_reset_and_feeds_summary_and_panel() {
    for (reset_offset, expect_urgent, expect_text) in
        [(3_600i64, true, "!60%"), (1_800, false, "60%")]
    {
        let tmp = tempfile::tempdir().unwrap();
        let claude = account(1, Provider::ClaudeCode, "工作号");
        let (_, root) = setup(tmp.path(), vec![claude]);
        let now = 2_000_000_000i64;
        let reset = now + reset_offset;
        write_claude_sample(&root, 1, now, "40", reset);
        let history = history_store(&root);
        for (remaining, offset) in [("80", 600), ("70", 300)] {
            history
                .record_sample(
                    Provider::ClaudeCode,
                    1,
                    now - offset,
                    &quota_metric_json(remaining, reset),
                )
                .unwrap();
        }
        let summary = build_summary(&root, now);
        assert_eq!(summary.cells[0].mark, "CL");
        assert_eq!(summary.cells[0].text, expect_text);

        let panel = build_panel(&root, now, "");
        let text = panel.rows[0].lines.join("\n");
        assert!(text.contains("风险："), "{text}");
        assert!(
            text.contains(
                "估算依据：近 30 分钟 3 个连续同周期样本，首 80% → 末 60%，消耗速率 2/分钟"
            ),
            "{text}"
        );
        assert!(text.contains("重置时间："), "{text}");
        if expect_urgent {
            assert!(text.contains("当前 60%"), "{text}");
            assert!(text.contains("风险：紧急"), "{text}");
            assert!(text.contains("严格早于重置"), "{text}");
            assert!(text.contains("按当前速率预计"), "{text}");
            assert!(panel.rows[0].urgent);
        } else {
            assert!(text.contains("风险：正常"), "{text}");
            assert!(text.contains("不早于重置"), "{text}");
            assert!(!panel.rows[0].urgent);
            assert!(!text.contains("风险：紧急"));
        }
    }
}

#[test]
fn balance_uses_seven_complete_days_and_stops_on_recharge() {
    let tmp = tempfile::tempdir().unwrap();
    let deepseek = account(2, Provider::Deepseek, "余额号");
    let (store, root) = setup(tmp.path(), vec![deepseek.clone()]);
    let now = 10 * 86_400 + 3_600;
    let history = history_store(&root);
    for day in 3..10i64 {
        let start = day * 86_400;
        let opening = 200 - (day - 3) * 10;
        history
            .record_sample(
                Provider::Deepseek,
                2,
                start + 3_600,
                &balance_metric_json(&opening.to_string()),
            )
            .unwrap();
        history
            .record_sample(
                Provider::Deepseek,
                2,
                start + 20 * 3_600,
                &balance_metric_json(&(opening - 10).to_string()),
            )
            .unwrap();
    }
    // 当前快照 25 元，七日日均消耗 10 元 -> 可用 2.5 天，不足三天警告。
    write_snapshot(&root, &store, &deepseek, &balance_metric_json("25"), now);
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].mark, "DS");
    assert_eq!(summary.cells[0].text, "!¥25");
    let panel = build_panel(&root, now, "");
    let text = panel.rows[0].lines.join("\n");
    assert!(text.contains("估算依据：七个完整日日均消耗 10"), "{text}");
    assert!(text.contains("预计可用：2.5 天（不足三天）"), "{text}");
    assert!(text.contains("风险：警告"), "{text}");
    assert!(text.contains("重置时间：未知"), "{text}");
    assert!(panel.rows[0].urgent);

    // 历史中出现充值/回升：停止沿用旧估算，摘要不再因预测提示。
    history
        .record_sample(
            Provider::Deepseek,
            2,
            5 * 86_400 + 12 * 3_600,
            &balance_metric_json("500"),
        )
        .unwrap();
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].text, "¥25");
    let panel = build_panel(&root, now, "");
    let text = panel.rows[0].lines.join("\n");
    assert!(
        text.contains("无法估算：检测到回升、充值或退款，已停止沿用旧估算"),
        "{text}"
    );
    assert!(text.contains("风险：正常"), "{text}");
    assert!(!panel.rows[0].urgent);
}

#[test]
fn alerts_baseline_direct_drop_repeat_upgrade_recovery_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(1, Provider::ClaudeCode, "工作号");
    let (_, root) = setup(tmp.path(), vec![claude.clone()]);
    let now = now_unix();
    let reset = now + 3_600;
    // 首次样本只建基线，不提醒。
    write_claude_sample(&root, 1, now, "60", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert!(events.is_empty());
    let memory = AlertStore::new(&root).load().unwrap();
    assert!(
        memory
            .record(Provider::ClaudeCode, 1)
            .unwrap()
            .baseline_established
    );

    // 40% -> 15% 警告：困倦事件，标题带服务与账号标签。
    write_claude_sample(&root, 1, now, "85", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Sleepy);
    assert_eq!(events[0].provider, Provider::ClaudeCode);
    assert!(events[0].title.contains("Claude Code"));
    assert!(events[0].title.contains("工作号"));
    assert!(events[0].body.starts_with("剩余 15%"));
    assert!(!events[0].body.contains("工作号"));

    // 冷却内升级到 3%：立即提示萎靡，跳过重复警告。
    write_claude_sample(&root, 1, now, "97", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Wilted);
    assert!(events[0].body.starts_with("剩余 3%"));
    // 重复样本不再提示。
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert!(events.is_empty());
    // 紧急 -> 耗尽同属紧急级，不重复提示。
    write_claude_sample(&root, 1, now, "100", reset);
    assert!(risk::process_account_alert_with(&root, &claude, true, false, false).is_empty());

    // 新的有效读数恢复正常：恢复一次。
    write_claude_sample(&root, 1, now, "10", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Recovered);
    // 恢复正常后重复正常样本不再提示。
    assert!(risk::process_account_alert_with(&root, &claude, true, false, false).is_empty());

    // 重启语义：重新从磁盘加载状态，之后的重复/升级仍按持久化状态判断。
    let persisted = AlertStore::new(&root).load().unwrap();
    assert!(persisted.validate());
    assert_eq!(
        persisted
            .record(Provider::ClaudeCode, 1)
            .unwrap()
            .last_valid
            .as_ref()
            .unwrap()
            .level,
        agentmochi_core::risk::RiskLevel::Normal
    );
    // 模拟跨重启/时间流逝超过 30 分钟同级冷却，再进入警告与升级。
    AlertStore::new(&root)
        .update(|memory| {
            for record in &mut memory.records {
                for stamp in &mut record.notifications {
                    stamp.unix = stamp.unix.saturating_sub(2_000);
                }
            }
        })
        .unwrap();
    write_claude_sample(&root, 1, now, "85", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Sleepy);
    write_claude_sample(&root, 1, now, "97", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Wilted);
}

#[test]
fn alerts_suppressed_while_fullscreen_muted_or_custom_quiet_hours_without_backfill() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(1, Provider::ClaudeCode, "工作号");
    let (_, root) = setup(tmp.path(), vec![claude.clone()]);
    let now = now_unix();
    let reset = now + 3_600;
    write_claude_sample(&root, 1, now, "60", reset);
    assert!(risk::process_account_alert_with(&root, &claude, true, false, false).is_empty());
    // 全屏期间额度归零：状态更新但没有事件。
    write_claude_sample(&root, 1, now, "100", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, true, false);
    assert!(events.is_empty());
    // 退出全屏后同一状态不补发，但摘要仍能看到耗尽原因。
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert!(events.is_empty());
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].text, "!0%");
    assert!(build_panel(&root, now, "").rows[0].urgent);

    // 另一个账号验证静音与自定义时段。
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(3, Provider::ClaudeCode, "个人号");
    let (_, root2) = setup(tmp.path(), vec![kimi.clone()]);
    write_claude_sample(&root2, 3, now, "60", reset);
    assert!(risk::process_account_alert_with(&root2, &kimi, true, false, false).is_empty());
    risk::mute_account(&root2, Provider::ClaudeCode, 3, MUTE_ONE_HOUR_SECONDS);
    write_claude_sample(&root2, 3, now, "97", reset);
    assert!(risk::process_account_alert_with(&root2, &kimi, true, false, false).is_empty());
    // 取消静音后同一状态仍不补发。
    AlertStore::new(&root2)
        .update(|memory| {
            memory.record_mut(Provider::ClaudeCode, 3).muted_until_unix = None;
        })
        .unwrap();
    assert!(risk::process_account_alert_with(&root2, &kimi, true, false, false).is_empty());

    // 自定义时段与系统勿扰注入判定。
    let mut settings = Settings::default();
    settings.alerts.quiet_hours = agentmochi_core::settings::QuietHours {
        enabled: true,
        start_minute: 22 * 60,
        end_minute: 7 * 60,
    };
    assert!(risk::suppression_for(&settings, None, false, false, 23 * 60).active(now));
    assert!(risk::suppression_for(&settings, None, false, true, 12 * 60).active(now));
    assert!(risk::suppression_for(&settings, Some(now + 10), false, false, 12 * 60).active(now));
    assert!(!risk::suppression_for(&settings, None, false, false, 12 * 60).active(now));
}

#[test]
fn disabled_channels_consume_transitions_and_deepseek_exhaustion_shares_emergency_cooldown() {
    let tmp = tempfile::tempdir().unwrap();
    let ds = account(1, Provider::Deepseek, "测试");
    let (store, root) = setup(tmp.path(), vec![ds.clone()]);
    let settings = SettingsStore::new(&root);
    settings
        .update(|s| {
            s.alerts.toast_enabled = false;
            s.alerts.character_enabled = false;
            s.alerts.currency_thresholds.insert(
                "CNY".into(),
                agentmochi_core::settings::CurrencyThreshold {
                    warning: 10.into(),
                    emergency: 5.into(),
                },
            );
        })
        .unwrap();
    let sample = |offset: i64, amount: &str| {
        let now = 2_000_000_000_i64 + offset;
        write_snapshot(&root, &store, &ds, &balance_metric_json(amount), now);
        risk::process_account_alert_at(&root, &ds, now, true, false, false)
    };
    assert!(sample(0, "30").is_empty());
    assert!(sample(60, "4").is_empty());
    let memory = risk::alert_memory(&root);
    let record = memory.record(ds.provider, ds.id).unwrap();
    assert_eq!(record.notifications.len(), 1);
    assert_eq!(record.notifications[0].kind, EventKind::Wilted);

    settings.update(|s| s.alerts.toast_enabled = true).unwrap();
    assert!(sample(120, "4").is_empty());
    assert!(sample(180, "0").is_empty());
    assert!(sample(240, "4").is_empty());
    assert_eq!(sample(300, "30")[0].kind, EventKind::Recovered);
    assert!(sample(360, "0").is_empty());
    assert_eq!(sample(420, "30")[0].kind, EventKind::Recovered);
    settings
        .update(|s| {
            s.alerts.toast_enabled = false;
            s.alerts.character_enabled = true;
        })
        .unwrap();
    assert_eq!(sample(480, "8")[0].kind, EventKind::Sleepy);
    assert_eq!(sample(540, "0")[0].kind, EventKind::Wilted);
    assert!(sample(600, "4").is_empty());
    assert_eq!(sample(660, "30")[0].kind, EventKind::Recovered);
}

#[test]
fn temporary_query_failures_and_reconnects_are_silent_for_codex_and_balance_accounts() {
    for provider in [Provider::Codex, Provider::Deepseek] {
        let tmp = tempfile::tempdir().unwrap();
        let a = account(1, provider, "Work");
        let (store, root) = setup(tmp.path(), vec![a.clone()]);
        // Codex automatic snapshots are readable only for an authorized generation.
        agentmochi_cli::coordination::save_authorizations(
            &root,
            &[agentmochi_cli::coordination::Authorization {
                provider,
                account_id: a.id,
                generation: 1,
            }],
        )
        .unwrap();
        let now = now_unix();
        let observe = |t| risk::process_account_alert_at(&root, &a, t, true, false, false);
        let reading = |value: &str| {
            if provider == Provider::Codex {
                quota_metric_json(value, now + 3600)
            } else {
                balance_metric_json(value)
            }
        };
        write_snapshot(&root, &store, &a, &reading("60"), now);
        assert!(observe(now).is_empty());
        for offset in [1, 61] {
            let t = now + offset;
            let mut failed = cache::read_snapshot(&root, provider, 1).unwrap();
            failed.status = SnapshotStatus::Error;
            failed.last_attempt_unix = t;
            cache::write_snapshot_locked(
                &store,
                &root,
                &store.load().unwrap(),
                provider,
                1,
                failed,
            )
            .unwrap();
            assert!(observe(t).is_empty());
            assert_eq!(
                risk::alert_memory(&root)
                    .record(provider, 1)
                    .unwrap()
                    .last_error,
                Some(agentmochi_core::alerts::ObservationError::Error)
            );
            write_snapshot(&root, &store, &a, &reading("60"), t + 1);
            assert!(observe(t + 1).is_empty());
        }
        write_snapshot(&root, &store, &a, &reading("0"), now + 120);
        assert_eq!(observe(now + 120)[0].kind, EventKind::Wilted);
    }
}

#[test]
fn query_error_is_separate_from_last_valid_state_and_network_recovery_is_silent() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(4, Provider::Kimi, "接口号");
    let (store, root) = setup(tmp.path(), vec![kimi.clone()]);
    let now = now_unix();
    let ok_metrics = balance_metric_json("10");
    write_snapshot(&root, &store, &kimi, &ok_metrics, now);
    // 首次有效样本建立基线。
    assert!(risk::process_account_alert_with(&root, &kimi, true, false, false).is_empty());
    // 曾成功后授权失效：独立错误事件。
    let config = store.load().unwrap();
    let old_metrics: Vec<agentmochi_cli::report::SafeMetric> =
        serde_json::from_str(&ok_metrics).unwrap();
    cache::write_snapshot_locked(
        &store,
        &root,
        &config,
        Provider::Kimi,
        4,
        Snapshot {
            status: SnapshotStatus::NeedsAuth,
            last_success_unix: Some(now),
            last_attempt_unix: now,
            metrics: old_metrics,
        },
    )
    .unwrap();
    let events = risk::process_account_alert_with(&root, &kimi, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Error);
    assert!(events[0].body.contains("授权失效"));
    let memory = AlertStore::new(&root).load().unwrap();
    let record = memory.record(Provider::Kimi, 4).unwrap();
    assert_eq!(
        record.last_valid.as_ref().unwrap().level,
        agentmochi_core::risk::RiskLevel::Normal
    );
    assert_eq!(
        record.last_error,
        Some(agentmochi_core::alerts::ObservationError::AuthFailed)
    );
    // 摘要仍显示授权失效（紧急），不把旧值当成当前余额。
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].text, "!授权失效");
    // 恢复正常旧读数：网络恢复本身不触发满血恢复。
    write_snapshot(&root, &store, &kimi, &ok_metrics, now + 1);
    let events = risk::process_account_alert_with(&root, &kimi, true, false, false);
    assert!(events.is_empty());
}

#[test]
fn prediction_panic_event_uses_panic_character_and_provider_title() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let reset = now + 3_600;
    let copilot = account(6, Provider::GithubCopilot, "Copilot 工作");
    let (store, root) = setup(tmp.path(), vec![copilot.clone()]);
    let cop_metrics = |remaining: &str| {
        format!(
            r#"[{{"kind":"copilot_quota","quota_type":"premium_interactions","entitlement_requests":100,"used_requests":0,"remaining_percentage":"{remaining}","reset_at_unix":{reset},"unlimited":false}}]"#
        )
    };
    write_snapshot(&root, &store, &copilot, &cop_metrics("60"), now);
    // 首次样本只建基线。
    assert!(risk::process_account_alert_with(&root, &copilot, true, false, false).is_empty());
    let history = history_store(&root);
    for (remaining, offset) in [("80", 600), ("70", 300)] {
        history
            .record_sample(
                Provider::GithubCopilot,
                6,
                now - offset,
                &cop_metrics(remaining),
            )
            .unwrap();
    }
    // 当前 60%，近 10 分钟从 80% 降到 60%（2%/分钟），预计 30 分钟后耗尽，
    // 早于 60 分钟后重置 -> 预测慌张紧急。
    let assets = risk::assess_root(&root, now);
    let view = assets.get(&6).unwrap();
    assert!(view.assessment.trusted);
    assert_eq!(
        view.assessment.level,
        agentmochi_core::risk::RiskLevel::Emergency
    );
    assert!(view.assessment.predicted_panic);
    assert!(matches!(
        view.metrics[0].forecast,
        ForecastView::Quota(ref estimate) if estimate.exhausts_before_reset
    ));
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].mark, "GH");
    assert_eq!(summary.cells[0].text, "!60%");
    let panel = build_panel(&root, now, "");
    let text = panel.rows[0].lines.join("\n");
    assert!(text.contains("预测慌张") || text.contains("预计"), "{text}");
    assert!(
        text.contains("估算依据：近 30 分钟 3 个连续同周期样本"),
        "{text}"
    );
    // 触发事件并核对 UI 载荷：服务、账号标签与预测慌张角色事件。
    let events = risk::process_account_alert_with(&root, &copilot, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Panic);
    assert_eq!(events[0].provider, Provider::GithubCopilot);
    assert!(events[0].title.contains("GitHub Copilot"));
    assert!(events[0].title.contains("Copilot 工作"));
    assert!(events[0].body.starts_with("剩余 60% · 预计"));
    assert!(events[0].body.ends_with("耗尽"));
}

#[test]
fn reset_passed_without_new_sample_waits_without_recovery_or_error_popup() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(7, Provider::ClaudeCode, "周期号");
    let (_, root) = setup(tmp.path(), vec![claude.clone()]);
    let now = now_unix();
    let reset = now + 3_600;
    write_claude_sample(&root, 7, now, "60", reset);
    assert!(risk::process_account_alert_with(&root, &claude, true, false, false).is_empty());
    write_claude_sample(&root, 7, now, "97", reset);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Wilted);
    assert_eq!(events[0].reset_at_unix, Some(reset));

    // 到达重置时间但尚无新样本：摘要显示未知/等待，不弹错误或恢复。
    write_claude_sample(&root, 7, now, "97", now - 1);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert!(events.is_empty());
    let memory = AlertStore::new(&root).load().unwrap();
    assert_eq!(
        memory
            .record(Provider::ClaudeCode, 7)
            .unwrap()
            .last_valid
            .as_ref()
            .unwrap()
            .level,
        agentmochi_core::risk::RiskLevel::Emergency
    );
    let summary = build_summary(&root, now);
    assert_eq!(summary.cells[0].text, "未知");

    // 新周期的有效正常读数到达后才恢复一次。
    write_claude_sample(&root, 7, now, "10", now + 3_600);
    let events = risk::process_account_alert_with(&root, &claude, true, false, false);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, EventKind::Recovered);
}

#[test]
fn toast_and_character_toggles_persist_independently() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = SettingsStore::new(&root);
    store
        .update(|s| {
            s.alerts.toast_enabled = false;
            s.alerts.character_enabled = true;
        })
        .unwrap();
    let loaded = store.load().unwrap();
    assert!(!loaded.alerts.toast_enabled);
    assert!(loaded.alerts.character_enabled);
    store
        .update(|s| {
            s.alerts.toast_enabled = true;
            s.alerts.character_enabled = false;
        })
        .unwrap();
    let loaded = store.load().unwrap();
    assert!(loaded.alerts.toast_enabled);
    assert!(!loaded.alerts.character_enabled);
    // 旧配置值 builtin_mochi 与新别名仍能读取，序列化保持兼容值。
    let legacy: Settings = serde_json::from_str(
        r#"{"schema_version":1,"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":false},"skin":"builtin_mochi","history_retention_days":30,"diagnostic_retention_days":7}"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&legacy).unwrap()["skin"],
        "builtin_mochi"
    );
    let alias: Settings = serde_json::from_str(
        r#"{"schema_version":1,"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":false},"skin":"builtin_ai_characters","history_retention_days":30,"diagnostic_retention_days":7}"#,
    )
    .unwrap();
    assert_eq!(alias.skin, legacy.skin);
}
