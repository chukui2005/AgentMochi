//! v0.0.13 任务栏六模式、活跃检测、旧配置迁移与导出隐私的离线集成测试。
//! 全部使用临时目录、虚构账号与虚构数值。

use agentmochi_cli::{
    activity,
    panel::build_panel_with_settings,
    settings as settings_cli,
    summary::{build_summary, load_preferences, run_command},
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
    settings::Settings,
    summary::{GUIDE_MARK, QUIET_DOT_MARK, SummaryMode},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.to_owned(),
        enabled,
    }
}

fn store_with(dir: &Path, accounts: Vec<Account>, refresh_seconds: u32) -> (ConfigStore, PathBuf) {
    let root = dir.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store
        .update(|config| {
            config.accounts = accounts;
            config.refresh_seconds = refresh_seconds;
        })
        .unwrap();
    (store, root)
}

fn snapshot_path(root: &Path, provider: Provider, id: u64) -> PathBuf {
    root.join("snapshots")
        .join(agentmochi_cli::cache::provider_segment(provider))
        .join(format!("{id}.json"))
}

fn write_snapshot(root: &Path, provider: Provider, id: u64, last_success: i64, metrics: &str) {
    let path = snapshot_path(root, provider, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        format!(
            r#"{{"schema_version":1,"provider":"{}","account_id":{id},"status":"ok","last_success_unix":{last_success},"last_attempt_unix":{last_success},"metrics":[{metrics}]}}"#,
            agentmochi_cli::cache::provider_segment(provider)
        ),
    )
    .unwrap();
}

fn run_cli(appdata: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", appdata)
        .args(args)
        .output()
        .unwrap()
}

fn set_mtime(path: &Path, unix_seconds: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(unix_seconds))
        .unwrap();
}

#[test]
fn old_summary_config_keeps_old_fields_and_defaults_to_smart() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), Vec::new(), 180);
    fs::write(
        root.join("summary.json"),
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":["kimi","deepseek"],"urgent_first":false}"#,
    )
    .unwrap();
    let prefs = load_preferences(&root);
    assert!(prefs.visible);
    assert_eq!(prefs.slots, 2);
    assert_eq!(prefs.pins, vec![Provider::Kimi, Provider::Deepseek]);
    assert!(!prefs.urgent_first);
    assert_eq!(prefs.mode, SummaryMode::Smart);
    assert!(prefs.fixed.is_empty());
    assert!(!prefs.carousel_all);
    assert_eq!(prefs.carousel_seconds, 10);
    assert_eq!(prefs.active_window_seconds, 180);

    // 写入一次后保留旧设置并写出新字段。
    run_command(&root, &["mode", "quiet"]).unwrap();
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("summary.json")).unwrap()).unwrap();
    assert_eq!(stored["mode"], "quiet");
    assert_eq!(stored["slots"], 2);
    assert_eq!(stored["pins"][0], "kimi");
    assert_eq!(stored["urgent_first"], false);
    assert_eq!(stored["carousel_seconds"], 10);
}

#[test]
fn cli_modes_fixed_carousel_and_active_window_validate_and_persist() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), Vec::new(), 180);
    run_command(&root, &["pins", "deepseek", "kimi"]).unwrap();

    run_command(&root, &["mode", "fixed"]).unwrap();
    assert_eq!(load_preferences(&root).mode, SummaryMode::Fixed);
    assert_eq!(
        load_preferences(&root).pins,
        vec![Provider::Deepseek, Provider::Kimi]
    );
    run_command(&root, &["fixed", "deepseek", "kimi", "glm", "openrouter"]).unwrap();
    assert_eq!(
        load_preferences(&root).fixed,
        vec![
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Glm,
            Provider::Openrouter
        ]
    );
    for bad in [
        vec!["fixed", "deepseek"],
        vec!["fixed", "deepseek", "kimi", "glm", "openrouter", "codex"],
        vec!["fixed", "deepseek", "deepseek"],
        vec!["fixed", "unknown", "kimi"],
        vec!["mode", "unknown"],
    ] {
        assert!(run_command(&root, &bad).is_err(), "{bad:?}");
    }
    run_command(&root, &["fixed"]).unwrap();
    assert!(load_preferences(&root).fixed.is_empty());

    run_command(&root, &["mode", "carousel"]).unwrap();
    run_command(&root, &["carousel", "all"]).unwrap();
    assert!(load_preferences(&root).carousel_all);
    run_command(&root, &["carousel", "pinned"]).unwrap();
    assert!(!load_preferences(&root).carousel_all);
    for (seconds, ok) in [
        ("2", false),
        ("3", true),
        ("10", true),
        ("60", true),
        ("61", false),
        ("abc", false),
    ] {
        let result = run_command(&root, &["carousel", "interval", seconds]);
        assert_eq!(result.is_ok(), ok, "interval {seconds}: {result:?}");
    }
    assert_eq!(load_preferences(&root).carousel_seconds, 60);
    run_command(&root, &["carousel-interval", "10"]).unwrap();
    assert_eq!(load_preferences(&root).carousel_seconds, 10);

    assert!(run_command(&root, &["active-window", "0"]).is_err());
    assert!(run_command(&root, &["active-window", "86401"]).is_err());
    run_command(&root, &["active-window", "90"]).unwrap();
    assert_eq!(load_preferences(&root).active_window_seconds, 90);

    for mode in ["smart", "quiet", "fixed", "dots", "carousel", "active"] {
        run_command(&root, &["mode", mode]).unwrap();
    }
    assert_eq!(load_preferences(&root).mode, SummaryMode::Active);
    // 切换模式不清空置顶或固定选择。
    assert_eq!(
        load_preferences(&root).pins,
        vec![Provider::Deepseek, Provider::Kimi]
    );
}

#[test]
fn corrupt_or_out_of_range_new_preferences_are_safely_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), Vec::new(), 180);
    for broken in [
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":[],"urgent_first":true,"mode":"unknown"}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":[],"urgent_first":true,"mode":"smart","fixed":["deepseek"]}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":[],"urgent_first":true,"mode":"smart","carousel_seconds":2}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":[],"urgent_first":true,"mode":"smart","carousel_seconds":61}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":[],"urgent_first":true,"mode":"smart","active_window_seconds":0}"#,
    ] {
        fs::write(root.join("summary.json"), broken).unwrap();
        let prefs = load_preferences(&root);
        assert!(!prefs.visible, "{broken}");
    }
}

#[test]
fn quiet_fixed_dot_carousel_build_from_cli_preferences() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_000i64;
    let (_, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::Deepseek, "一", true),
            account(2, Provider::Kimi, "二", true),
            account(3, Provider::Openrouter, "三", true),
        ],
        10_000,
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        now,
        r#"{"kind":"balance","currency":"CNY","available":"80"}"#,
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        2,
        now,
        r#"{"kind":"balance","currency":"CNY","available":"70"}"#,
    );
    write_snapshot(
        &root,
        Provider::Openrouter,
        3,
        now,
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"50","used":"50"}"#,
    );

    run_command(&root, &["mode", "quiet"]).unwrap();
    let quiet = build_summary(&root, now);
    assert_eq!(quiet.cells.len(), 1);
    assert_eq!(quiet.cells[0].mark, QUIET_DOT_MARK);

    run_command(&root, &["mode", "fixed"]).unwrap();
    let guide = build_summary(&root, now);
    assert_eq!(guide.cells[0].mark, GUIDE_MARK);
    run_command(&root, &["fixed", "openrouter", "deepseek", "kimi"]).unwrap();
    let fixed = build_summary(&root, now);
    assert_eq!(
        fixed
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["OR", "DS", "KM"]
    );

    run_command(&root, &["mode", "dot_matrix"]).unwrap();
    let dots = build_summary(&root, now);
    assert_eq!(dots.cells.len(), 3);
    assert_eq!(dots.folded, 0);

    run_command(&root, &["mode", "carousel"]).unwrap();
    run_command(&root, &["carousel", "pinned"]).unwrap();
    let pinned_guide = build_summary(&root, now);
    assert_eq!(pinned_guide.cells[0].mark, GUIDE_MARK);
    run_command(&root, &["pins", "deepseek", "kimi"]).unwrap();
    run_command(&root, &["carousel", "all"]).unwrap();
    run_command(&root, &["carousel-interval", "10"]).unwrap();
    let first = build_summary(&root, 1_000);
    assert_eq!(
        first
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["DS", "KM"]
    );
    let second = build_summary(&root, 1_010);
    assert_eq!(
        second
            .cells
            .iter()
            .map(|cell| cell.mark.as_str())
            .collect::<Vec<_>>(),
        vec!["OR"]
    );
}

#[test]
fn log_authorization_detects_change_within_ten_seconds_expires_and_revokes() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::Deepseek, "一", true),
            account(2, Provider::Kimi, "二", true),
        ],
        3_600,
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"80"}"#,
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        2,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"70"}"#,
    );
    run_command(&root, &["mode", "active"]).unwrap();
    run_command(&root, &["pins", "kimi"]).unwrap();
    let settings = Settings::default();

    let log = tmp.path().join("fictional-deepseek.log");
    fs::write(&log, "fictional log content that must never be read").unwrap();
    set_mtime(&log, 1_000);
    let path = log.to_string_lossy().to_string();
    run_command(&root, &["activity", "authorize", "deepseek", &path]).unwrap();

    // 首次发现只建基线：活跃模式回落智能排序（置顶 KM 优先）。
    let baseline = build_panel_with_settings(&root, 1_001, "", &settings);
    assert_eq!(baseline.summary.cells[0].mark, "KM");
    // 修改时间前进后 1 秒内生效（10 秒内）。
    set_mtime(&log, 1_005);
    let active = build_panel_with_settings(&root, 1_006, "", &settings);
    assert_eq!(active.summary.cells[0].mark, "DS");
    let status = activity::status(&root, &load_preferences(&root), 1_006);
    assert_eq!(status.active, vec![Provider::Deepseek]);
    assert!(status.authorized.contains(&Provider::Deepseek));

    // 重启恢复：新的读取（从状态文件恢复）在 179 秒仍有效，180 秒回落。
    let at_179 = build_panel_with_settings(&root, 1_005 + 179, "", &settings);
    assert_eq!(at_179.summary.cells[0].mark, "DS");
    let at_180 = build_panel_with_settings(&root, 1_005 + 180, "", &settings);
    assert_eq!(at_180.summary.cells[0].mark, "KM");

    // 撤销授权立即清除日志来源活跃状态。
    set_mtime(&log, 1_200);
    let active_again = build_panel_with_settings(&root, 1_201, "", &settings);
    assert_eq!(active_again.summary.cells[0].mark, "DS");
    let old_state = fs::read(root.join("activity_state.json")).unwrap();
    run_command(&root, &["activity", "revoke", "deepseek"]).unwrap();
    // An older state file must not restore revoked log activity.
    fs::write(root.join("activity_state.json"), old_state).unwrap();
    let after_revoke = activity::status(&root, &load_preferences(&root), 1_201);
    assert!(after_revoke.active.is_empty());
    assert!(!after_revoke.authorized.contains(&Provider::Deepseek));
    let revoked_panel = build_panel_with_settings(&root, 1_202, "", &settings);
    assert_eq!(revoked_panel.summary.cells[0].mark, "KM");
}

#[test]
fn quota_decline_repeated_sampling_currency_and_period_reset_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::Deepseek, "一", true),
            account(2, Provider::Kimi, "二", true),
        ],
        10_000,
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        2,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"70"}"#,
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"10"}"#,
    );
    run_command(&root, &["mode", "active"]).unwrap();
    run_command(&root, &["pins", "kimi"]).unwrap();
    let settings = Settings::default();

    // 首次基线不判活。
    let baseline = build_panel_with_settings(&root, 1_000, "", &settings);
    assert_eq!(baseline.summary.cells[0].mark, "KM");

    // 同服务/账号/指标/单位/周期下降 -> 判活。
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_060,
        r#"{"kind":"balance","currency":"CNY","available":"9"}"#,
    );
    let declined = build_panel_with_settings(&root, 1_060, "", &settings);
    assert_eq!(declined.summary.cells[0].mark, "DS");
    assert_eq!(
        activity::status(&root, &load_preferences(&root), 1_060).active,
        vec![Provider::Deepseek]
    );

    // 重复采样同一快照不能续期：179 秒有效，180 秒回落。
    for now in [1_100, 1_200] {
        let repeated = build_panel_with_settings(&root, now, "", &settings);
        assert_eq!(repeated.summary.cells[0].mark, "DS");
    }
    assert_eq!(
        activity::status(&root, &load_preferences(&root), 1_060 + 179).active,
        vec![Provider::Deepseek]
    );
    assert!(
        activity::status(&root, &load_preferences(&root), 1_060 + 180)
            .active
            .is_empty()
    );

    // 不同币种建立独立基线，不比较金额。
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_300,
        r#"{"kind":"balance","currency":"USD","available":"5"}"#,
    );
    let other_currency = build_panel_with_settings(&root, 1_300, "", &settings);
    assert_eq!(other_currency.summary.cells[0].mark, "KM");
    assert!(
        activity::status(&root, &load_preferences(&root), 1_300)
            .active
            .is_empty()
    );

    // 充值回升不判活，并更新同键基线。
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_400,
        r#"{"kind":"balance","currency":"USD","available":"20"}"#,
    );
    let top_up = build_panel_with_settings(&root, 1_400, "", &settings);
    assert_eq!(top_up.summary.cells[0].mark, "KM");

    // 周期重置：Claude 窗口 reset_at 变化时作为新键，不误判。
    let (_, claude_root) = store_with(
        tmp.path().join("claude").as_path(),
        vec![account(7, Provider::ClaudeCode, "七", true)],
        10_000,
    );
    let claude_dir = claude_root.join("quota").join("claude");
    fs::create_dir_all(&claude_dir).unwrap();
    let sample = |observed: i64, reset: i64, used: &str| {
        format!(
            r#"{{"schema_version":1,"account_id":7,"observed_at_unix":{observed},"windows":[{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{reset},"used_percent":"{used}"}}]}}"#
        )
    };
    fs::write(claude_dir.join("7.json"), sample(1_000, 9_000, "10")).unwrap();
    let claude_baseline = build_summary(&claude_root, 1_000);
    assert_eq!(claude_baseline.cells[0].text, "90%");
    // 新周期 reset_at 改变，即使 used 增加也不判活。
    fs::write(claude_dir.join("7.json"), sample(1_100, 9_500, "30")).unwrap();
    let _ = build_summary(&claude_root, 1_100);
    let prefs = load_preferences(&claude_root);
    assert!(
        activity::status(&claude_root, &prefs, 1_100)
            .active
            .is_empty()
    );
    // 同周期继续下降才判活。
    fs::write(claude_dir.join("7.json"), sample(1_160, 9_500, "40")).unwrap();
    let _ = build_summary(&claude_root, 1_160);
    assert_eq!(
        activity::status(&claude_root, &prefs, 1_160).active,
        vec![Provider::ClaudeCode]
    );
}

#[test]
fn activity_corrupt_files_and_export_privacy_are_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, "一", true)],
        10_000,
    );
    let log = tmp.path().join("fictional-private-path.log");
    fs::write(&log, "fictional").unwrap();
    set_mtime(&log, 1_000);
    let path_text = log.to_string_lossy().to_string();
    run_command(&root, &["activity", "authorize", "deepseek", &path_text]).unwrap();
    let _ = build_summary(&root, 1_000);

    // 授权文件与状态文件存在，但导出、设置 JSON 和诊断都不含路径或授权。
    assert!(root.join("activity_sources.json").exists());
    assert!(root.join("activity_state.json").exists());
    let export_path = tmp.path().join("export.json");
    settings_cli::export_to_file(&root, &export_path).unwrap();
    let exported = fs::read_to_string(&export_path).unwrap();
    assert!(!exported.contains("fictional-private-path"));
    assert!(!exported.contains("activity_sources"));
    assert!(!exported.contains("activity_state"));
    assert!(!exported.contains("authorization"));
    let settings_json = settings_cli::settings_view_json(&root).unwrap();
    assert!(!settings_json.contains("fictional-private-path"));
    let output = run_cli(tmp.path(), &["diagnostics", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let diagnostics = String::from_utf8(output.stdout).unwrap();
    assert!(!diagnostics.contains("fictional-private-path"));
    let status_text = run_command(&root, &["activity", "status"]).unwrap();
    assert!(!status_text.contains("fictional-private-path"));

    // 导出仍包含六模式与轮播/活跃窗口偏好。
    let value: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(value["summary"]["mode"], "smart");
    assert_eq!(value["summary"]["carousel_seconds"], 10);
    assert_eq!(value["summary"]["active_window_seconds"], 180);

    // 损坏输入安全降级，不崩溃、不覆盖损坏文件。
    fs::write(root.join("activity_sources.json"), "{broken").unwrap();
    let broken = fs::read(root.join("activity_sources.json")).unwrap();
    let summary = build_summary(&root, 1_000);
    assert!(summary.visible);
    assert!(run_command(&root, &["activity", "authorize", "deepseek", &path_text]).is_err());
    assert_eq!(
        fs::read(root.join("activity_sources.json")).unwrap(),
        broken
    );
    fs::write(root.join("activity_state.json"), "broken").unwrap();
    let summary = build_summary(&root, 1_000);
    assert!(summary.visible);
}

#[test]
fn settings_cli_exposes_and_imports_new_summary_preferences() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, "一", true)],
        180,
    );
    let log = tmp.path().join("fictional-settings-private.log");
    fs::write(&log, "fictional").unwrap();
    let path_text = log.to_string_lossy().to_string();
    run_command(&root, &["activity", "authorize", "deepseek", &path_text]).unwrap();

    let output = run_cli(tmp.path(), &["settings", "set", "summary-mode", "carousel"]);
    assert_eq!(output.status.code(), Some(0));
    let output = run_cli(tmp.path(), &["settings", "set", "carousel-interval", "15"]);
    assert_eq!(output.status.code(), Some(0));
    let output = run_cli(tmp.path(), &["settings", "set", "carousel-scope", "all"]);
    assert_eq!(output.status.code(), Some(0));
    let output = run_cli(tmp.path(), &["settings", "set", "active-window", "240"]);
    assert_eq!(output.status.code(), Some(0));
    let output = run_cli(
        tmp.path(),
        &["settings", "set", "fixed", "deepseek", "kimi", "glm"],
    );
    assert_eq!(output.status.code(), Some(0));
    for bad in [
        vec!["settings", "set", "carousel-interval", "2"],
        vec!["settings", "set", "carousel-interval", "61"],
        vec!["settings", "set", "active-window", "0"],
        vec!["settings", "set", "fixed", "deepseek"],
        vec!["settings", "set", "summary-mode", "bogus"],
    ] {
        let output = run_cli(tmp.path(), &bad);
        assert_eq!(output.status.code(), Some(1), "{bad:?}");
    }
    let view = settings_cli::settings_view(&root).unwrap();
    assert_eq!(view.summary.mode, SummaryMode::Carousel);
    assert_eq!(view.summary.carousel_seconds, 15);
    assert!(view.summary.carousel_all);
    assert_eq!(view.summary.active_window_seconds, 240);
    assert_eq!(
        view.summary.fixed,
        vec![Provider::Deepseek, Provider::Kimi, Provider::Glm]
    );
    let json = settings_cli::settings_view_json(&root).unwrap();
    assert!(!json.contains("fictional-settings-private"));

    // 导出后导入到全新目录：偏好与固定顺序保留，路径与授权不进入导出。
    let export = tmp.path().join("bundle.json");
    settings_cli::export_to_file(&root, &export).unwrap();
    let exported = fs::read_to_string(&export).unwrap();
    assert!(!exported.contains("fictional-settings-private"));
    assert!(exported.contains("\"mode\": \"carousel\""));
    assert!(exported.contains("\"fixed\""));

    let import_tmp = tempfile::tempdir().unwrap();
    let (_, import_root) = store_with(import_tmp.path(), Vec::new(), 180);
    let bytes = fs::read(&export).unwrap();
    let plan = agentmochi_core::transfer::parse_import(&bytes).unwrap();
    settings_cli::apply_import(&import_root, plan, 1_000).unwrap();
    let imported = load_preferences(&import_root);
    assert_eq!(imported.mode, SummaryMode::Carousel);
    assert_eq!(imported.carousel_seconds, 15);
    assert!(imported.carousel_all);
    assert_eq!(imported.active_window_seconds, 240);
    assert_eq!(
        imported.fixed,
        vec![Provider::Deepseek, Provider::Kimi, Provider::Glm]
    );
    assert!(!import_root.join("activity_sources.json").exists());

    // 旧版导出缺少新字段时按智能模式与默认值导入。
    let mut old: serde_json::Value = serde_json::from_str(&exported).unwrap();
    let summary = old["summary"].as_object_mut().unwrap();
    for key in [
        "mode",
        "fixed",
        "carousel_all",
        "carousel_seconds",
        "active_window_seconds",
    ] {
        summary.remove(key);
    }
    let plan = agentmochi_core::transfer::parse_import(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(plan.preferences.mode, SummaryMode::Smart);
    assert_eq!(plan.preferences.carousel_seconds, 10);
    assert_eq!(plan.preferences.active_window_seconds, 180);
    assert!(plan.preferences.fixed.is_empty());
}

#[test]
fn activity_authorization_rejects_relative_directory_and_missing_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), Vec::new(), 180);
    for path in [
        "relative.log",
        tmp.path().to_string_lossy().as_ref(),
        tmp.path().join("missing.log").to_string_lossy().as_ref(),
    ] {
        assert!(
            run_command(&root, &["activity", "authorize", "deepseek", path]).is_err(),
            "{path}"
        );
    }
    let log = tmp.path().join("ok.log");
    fs::write(&log, "fictional").unwrap();
    let path = log.to_string_lossy().to_string();
    run_command(&root, &["activity", "authorize", "deepseek", &path]).unwrap();
    let output = run_command(&root, &["activity", "status", "--json"]).unwrap();
    let value: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(value["authorized"][0], "deepseek");
    assert!(!output.contains("ok.log"));
}

#[test]
fn disabling_account_stops_detection_and_clears_source_activity_immediately() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::Deepseek, "一", true),
            account(2, Provider::Kimi, "二", true),
        ],
        10_000,
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        2,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"70"}"#,
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_000,
        r#"{"kind":"balance","currency":"CNY","available":"10"}"#,
    );
    run_command(&root, &["mode", "active"]).unwrap();
    run_command(&root, &["pins", "kimi"]).unwrap();
    let settings = Settings::default();
    let _ = build_panel_with_settings(&root, 1_000, "", &settings);
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        1_060,
        r#"{"kind":"balance","currency":"CNY","available":"9"}"#,
    );
    let active = build_panel_with_settings(&root, 1_060, "", &settings);
    assert_eq!(active.summary.cells[0].mark, "DS");
    assert_eq!(
        activity::status(&root, &load_preferences(&root), 1_060).active,
        vec![Provider::Deepseek]
    );

    agentmochi_cli::accounts::set_enabled(&root, &store, 1, false).unwrap();
    assert!(
        activity::status(&root, &load_preferences(&root), 1_060)
            .active
            .is_empty()
    );
    // 重新启用不会恢复旧活跃状态；相同旧快照也不得续期。
    agentmochi_cli::accounts::set_enabled(&root, &store, 1, true).unwrap();
    let after_enable = build_panel_with_settings(&root, 1_061, "", &settings);
    assert_eq!(after_enable.summary.cells[0].mark, "KM");
    assert!(
        activity::status(&root, &load_preferences(&root), 1_061)
            .active
            .is_empty()
    );
}
