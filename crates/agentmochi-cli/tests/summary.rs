//! 任务栏摘要命令、偏好与本地摘要构建的离线测试：临时目录、虚构数据。

use agentmochi_cli::{
    cache,
    monitor::MonitorService,
    quota::now_unix,
    summary::{self, build_summary, load_preferences, run_command},
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
    summary::{Cell, Preferences, Summary, Tone},
};
use agentmochi_windows::TrayBackground;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.to_owned(),
        enabled,
    }
}

fn store_with(dir: &Path, accounts: Vec<Account>) -> (ConfigStore, PathBuf) {
    let root = dir.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store.update(|config| config.accounts = accounts).unwrap();
    (store, root)
}

fn snapshot_path(root: &Path, provider: Provider, id: u64) -> PathBuf {
    root.join("snapshots")
        .join(cache::provider_segment(provider))
        .join(format!("{id}.json"))
}

fn write_snapshot(
    root: &Path,
    provider: Provider,
    id: u64,
    status: &str,
    last_success: Option<i64>,
    metrics: &str,
) {
    let path = snapshot_path(root, provider, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let success = last_success
        .map(|value| value.to_string())
        .unwrap_or_else(|| "null".to_owned());
    fs::write(
        path,
        format!(
            r#"{{"schema_version":1,"provider":"{}","account_id":{id},"status":"{status}","last_success_unix":{success},"last_attempt_unix":1000,"metrics":[{metrics}]}}"#,
            cache::provider_segment(provider)
        ),
    )
    .unwrap();
}

fn write_claude_sample(root: &Path, id: u64, observed: i64, windows: &str) {
    let dir = root.join("quota").join("claude");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{id}.json")),
        format!(
            r#"{{"schema_version":1,"account_id":{id},"observed_at_unix":{observed},"windows":[{windows}]}}"#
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

fn wait_for(mut check: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    check()
}

#[test]
fn cli_preferences_default_and_commands_are_independent_and_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, "示例", true)],
    );
    let config_before = fs::read(root.join("config.json")).unwrap();

    // 无偏好文件：默认可见、三格、告急优先、无置顶。
    let defaults = load_preferences(&root);
    assert_eq!(
        defaults,
        Preferences {
            mode: agentmochi_core::summary::SummaryMode::Ball,
            ..Preferences::default()
        }
    );

    let output = run_cli(tmp.path(), &["summary", "hide"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8(output.stdout).unwrap().contains("隐藏"));
    let hidden = load_preferences(&root);
    assert!(!hidden.visible);
    assert_eq!(hidden.slots, 3);
    assert!(hidden.urgent_first);

    let output = run_cli(tmp.path(), &["summary", "pins", "kimi", "deepseek"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        load_preferences(&root).pins,
        vec![Provider::Kimi, Provider::Deepseek]
    );

    let output = run_cli(tmp.path(), &["summary", "urgent", "off"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(!load_preferences(&root).urgent_first);

    let output = run_cli(tmp.path(), &["summary", "pins"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(load_preferences(&root).pins.is_empty());

    let output = run_cli(tmp.path(), &["summary", "show"]);
    assert_eq!(output.status.code(), Some(0));
    let restored = load_preferences(&root);
    assert!(restored.visible);
    assert_eq!(restored.slots, 3);
    assert!(!restored.urgent_first);

    // 偏好写入独立文件，不改动 config.json。
    assert_eq!(fs::read(root.join("config.json")).unwrap(), config_before);
    assert!(root.join("summary.json").exists());
}

#[test]
fn cli_preferences_reject_invalid_values_without_overwriting() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), Vec::new());
    run_command(&root, &["urgent", "off"]).unwrap();
    let saved = fs::read(root.join("summary.json")).unwrap();

    for args in [
        vec!["summary", "slots", "4"],
        vec!["summary", "slots", "two"],
        vec!["summary", "pins", "deepseek", "deepseek"],
        vec!["summary", "pins", "deepseek", "kimi", "glm"],
        vec!["summary", "pins", "unknown"],
        vec!["summary", "urgent", "maybe"],
        vec!["summary", "show", "extra"],
        vec!["summary"],
    ] {
        let output = run_cli(tmp.path(), &args);
        assert_eq!(output.status.code(), Some(1), "args: {args:?}");
        assert!(output.stdout.is_empty(), "args: {args:?}");
    }
    assert_eq!(fs::read(root.join("summary.json")).unwrap(), saved);
    assert!(!load_preferences(&root).urgent_first);
    assert!(load_preferences(&root).visible);
}

#[test]
fn corrupt_or_unreadable_preferences_are_safely_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, "示例", true)],
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now_unix()),
        r#"{"kind":"balance","currency":"CNY","available":"23.456"}"#,
    );

    // 文件缺失：默认可见并显示摘要。
    let visible = build_summary(&root, now_unix());
    assert!(visible.visible);
    assert_eq!(visible.cells.len(), 1);

    for broken in [
        "not json",
        r#"{"schema_version":1,"visible":true}"#,
        r#"{"schema_version":1,"visible":true,"slots":9,"pins":[],"urgent_first":true}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":["deepseek","deepseek"],"urgent_first":true}"#,
        r#"{"schema_version":1,"visible":true,"slots":2,"pins":["deepseek","kimi","glm"],"urgent_first":true}"#,
        r#"{"schema_version":2,"visible":true,"slots":2,"pins":[],"urgent_first":true}"#,
    ] {
        fs::write(root.join("summary.json"), broken).unwrap();
        let preferences = load_preferences(&root);
        assert!(!preferences.visible, "broken: {broken}");
        let summary = build_summary(&root, now_unix());
        assert_eq!(
            summary,
            Summary {
                cells: Vec::new(),
                folded: 0,
                visible: false,
            }
        );
    }

    // 损坏文件上的命令保留安全隐藏，不因写入恢复为可见。
    fs::write(root.join("summary.json"), "broken").unwrap();
    run_command(&root, &["urgent", "off"]).unwrap();
    let preferences = load_preferences(&root);
    assert!(!preferences.visible);
    assert!(!preferences.urgent_first);
}

#[test]
fn summary_command_does_not_require_config_or_create_it() {
    let tmp = tempfile::tempdir().unwrap();
    let output = run_cli(tmp.path(), &["summary", "show"]);
    assert_eq!(output.status.code(), Some(0));
    let root = tmp.path().join("AgentMochi");
    assert!(root.join("summary.json").exists());
    assert!(!root.join("config.json").exists());
    assert!(!root.join("snapshots").exists());
}

#[test]
fn summary_handles_empty_or_invalid_config_without_crashing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let summary = build_summary(&root, 1_000);
    assert!(summary.cells.is_empty());
    assert_eq!(summary.folded, 0);
    assert!(summary.visible);

    let store = ConfigStore::new(&root);
    store.init().unwrap();
    let empty = build_summary(&root, 1_000);
    assert!(empty.cells.is_empty());
    assert_eq!(empty.folded, 0);
    assert!(empty.visible);

    fs::write(root.join("config.json"), "{broken").unwrap();
    let invalid = build_summary(&root, 1_000);
    assert!(invalid.cells.is_empty());
    assert!(invalid.visible);
}

#[test]
fn manual_success_without_monitor_authorization_is_displayed_without_alias() {
    let tmp = tempfile::tempdir().unwrap();
    let alias = "真实别名不应出现";
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, alias, true)],
    );
    let now = now_unix();
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"23.456"}"#,
    );
    // 没有 monitor 授权文件，也未联网；本地成功快照仍显示。
    assert!(!root.join("monitor").exists());
    let summary = build_summary(&root, now);
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "DS".to_owned(),
            text: "¥23".to_owned(),
            percent: None,
            tone: Tone::Green,
        }]
    );
    assert_eq!(summary.folded, 0);
    let debug = format!("{summary:?}");
    assert!(!debug.contains(alias));
    assert!(!debug.contains("fictional"));
}

#[test]
fn snapshot_states_cover_unknown_error_stale_and_auth_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_000i64;
    let accounts = vec![
        account(1, Provider::Deepseek, "一", true),
        account(2, Provider::Kimi, "二", true),
        account(3, Provider::Openrouter, "三", true),
        account(4, Provider::Glm, "四", true),
        account(5, Provider::ClaudeCode, "五", true),
        account(6, Provider::Kimi, "六", false),
    ];
    let (_, root) = store_with(tmp.path(), accounts);

    // 网络错误属未知；首次缺凭据（needs_auth 无成功）属未知。
    write_snapshot(&root, Provider::Deepseek, 1, "error", None, "");
    write_snapshot(&root, Provider::Kimi, 2, "needs_auth", None, "");
    // 曾成功后授权失效属紧急，只显示授权失效提示。
    write_snapshot(
        &root,
        Provider::Openrouter,
        3,
        "needs_auth",
        Some(900),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"2.5","used":"7.5"}"#,
    );
    // GLM 原始 percentage 方向未实测，不推算剩余。
    write_snapshot(
        &root,
        Provider::Glm,
        4,
        "ok",
        Some(now),
        r#"{"kind":"tokens_limit","percentage":"10","unit":3,"number":5,"reset_at_unix":1800000000,"current_value":null,"total":null}"#,
    );
    // 超过两个周期未成功视为过期。
    write_claude_sample(
        &root,
        5,
        now - 500,
        r#"{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":4000,"used_percent":"15"}"#,
    );

    assert_eq!(build_summary(&root, now).cells.len(), 1);
    // The offline aggregate still covers the states of services not selected by the ring.
    let summary = summary::build_summary_with_settings(
        &root,
        now,
        &Preferences::default(),
        &Default::default(),
    );
    assert_eq!(
        summary
            .cells
            .iter()
            .map(|cell| (cell.mark.as_str(), cell.text.as_str(), cell.tone))
            .collect::<Vec<_>>(),
        vec![
            ("OR", "!授权失效", Tone::Red),
            ("CL", "85%?", Tone::Gray),
            ("DS", "未知", Tone::Gray),
        ]
    );
    // 未启用的账号不参与，折叠只计未露出的服务（Kimi、GLM）。
    assert_eq!(summary.folded, 2);
}

#[test]
fn future_observations_are_stale_in_status_and_summary_until_the_clock_catches_up() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::ClaudeCode, "Claude", true),
            account(2, Provider::Deepseek, "DeepSeek", true),
        ],
    );
    write_claude_sample(
        &root,
        1,
        1_000,
        r#"{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":9000,"used_percent":"22"}"#,
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        2,
        "ok",
        Some(1_000),
        r#"{"kind":"balance","currency":"CNY","available":"25"}"#,
    );

    // Roll back one second, catch up, then cross the ordinary two-cycle deadline.
    for (now, stale) in [(999, true), (1_000, false), (1_360, false), (1_361, true)] {
        let report = agentmochi_cli::status::run_status(&root, &store, &|| now).unwrap();
        assert_eq!(report.accounts.len(), 2);
        for account in &report.accounts {
            assert_eq!(account.stale, stale);
            assert_eq!(account.last_success_unix, Some(1_000));
            let values = serde_json::to_value(&account.metrics).unwrap();
            match account.provider {
                Provider::ClaudeCode => assert_eq!(values[0]["remaining_percent"], "78"),
                Provider::Deepseek => assert_eq!(values[0]["available"], "25"),
                _ => unreachable!(),
            }
            let expired = account.provider == Provider::ClaudeCode && stale;
            assert_eq!(account.status, if expired { "expired" } else { "ok" });
        }
        let summary = summary::build_summary_with_settings(
            &root,
            now,
            &Preferences::default(),
            &Default::default(),
        );
        assert_eq!(summary.cells.len(), 2);
        let mut texts = summary
            .cells
            .iter()
            .map(|cell| cell.text.as_str())
            .collect::<Vec<_>>();
        texts.sort_unstable();
        assert_eq!(
            texts,
            if stale {
                ["78%?", "¥25?"]
            } else {
                ["78%", "¥25"]
            }
        );
    }
}

#[test]
fn claude_sample_uses_tightest_fresh_window_and_skips_expired() {
    let now = 10_000i64;
    let single = |sample: Option<&str>| {
        let tmp = tempfile::tempdir().unwrap();
        let (_, root) = store_with(
            tmp.path(),
            vec![account(1, Provider::ClaudeCode, "一", true)],
        );
        if let Some(windows) = sample {
            write_claude_sample(&root, 1, now, windows);
        }
        build_summary(&root, now)
    };

    // 五小时窗口已过重置时间，不参与；七天窗口 50% 正常。
    let expired = single(Some(
        r#"{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":9000,"used_percent":"99"},
           {"limit_id":"seven_day","duration_minutes":10080,"reset_at_unix":90000,"used_percent":"50"}"#,
    ));
    assert_eq!(
        expired.cells,
        vec![Cell {
            mark: "CL".to_owned(),
            text: "50%".to_owned(),
            percent: Some(50),
            tone: Tone::Yellow,
        }]
    );

    // 双窗口取更紧张者：90% 与 15% → 15% 警告。
    let tight = single(Some(
        r#"{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":90000,"used_percent":"10"},
           {"limit_id":"seven_day","duration_minutes":10080,"reset_at_unix":90000,"used_percent":"85"}"#,
    ));
    assert_eq!(
        tight.cells,
        vec![Cell {
            mark: "CL".to_owned(),
            text: "!15%".to_owned(),
            percent: Some(15),
            tone: Tone::Red,
        }]
    );

    // 没有样本：未知。
    let missing = single(None);
    assert_eq!(
        missing.cells,
        vec![Cell {
            mark: "CL".to_owned(),
            text: "未知".to_owned(),
            percent: None,
            tone: Tone::Gray,
        }]
    );
}

#[test]
fn openrouter_key_limit_uses_checked_positive_denominator() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_000i64;
    let accounts = (1..=5)
        .map(|id| account(id, Provider::Openrouter, "示例", true))
        .collect();
    let (_, root) = store_with(tmp.path(), accounts);
    // 正常正分母：2.5 / 10 = 25%。
    write_snapshot(
        &root,
        Provider::Openrouter,
        1,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"2.5","used":"7.5"}"#,
    );
    // 正数极小值：不当作耗尽。
    write_snapshot(
        &root,
        Provider::Openrouter,
        2,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"0.00000000000000000001","used":"99.99999999999999999999"}"#,
    );
    // 剩余为零：耗尽。
    write_snapshot(
        &root,
        Provider::Openrouter,
        3,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"0","used":"10"}"#,
    );
    // 没有正分母：显示金额。
    write_snapshot(
        &root,
        Provider::Openrouter,
        4,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"unknown","limit":"0","remaining":"4.26","used":null}"#,
    );
    // 极端值 checked 运算失败不崩溃，正数仍按极小值处理。
    write_snapshot(
        &root,
        Provider::Openrouter,
        5,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"0.00000000000000000001","remaining":"79228162514264337593543950335","used":null}"#,
    );

    assert_eq!(build_summary(&root, now).cells.len(), 1);
    // The offline aggregate still covers the states of services not selected by the ring.
    let summary = summary::build_summary_with_settings(
        &root,
        now,
        &Preferences::default(),
        &Default::default(),
    );
    // 同服务多账号去重后仍有极小正值与耗尽两个告急账号，按账号计数合并。
    assert_eq!(
        summary.cells,
        vec![Cell {
            mark: "!".to_owned(),
            text: "2 个告急".to_owned(),
            percent: None,
            tone: Tone::Red,
        }]
    );
    assert_eq!(summary.folded, 0);

    // 单账号分别验证百分比与金额显示。
    let one = |id: u64| {
        let tmp = tempfile::tempdir().unwrap();
        let (_, root) = store_with(
            tmp.path(),
            vec![account(id, Provider::Openrouter, "示例", true)],
        );
        write_snapshot(
            &root,
            Provider::Openrouter,
            id,
            "ok",
            Some(now),
            match id {
                1 => {
                    r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"2.5","used":"7.5"}"#
                }
                2 => {
                    r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"0.00000000000000000001","used":"99.99999999999999999999"}"#
                }
                3 => {
                    r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"0","used":"10"}"#
                }
                5 => {
                    r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"0.00000000000000000001","remaining":"79228162514264337593543950335","used":null}"#
                }
                _ => {
                    r#"{"kind":"key_limit","currency":"USD","limit_state":"unknown","limit":"0","remaining":"4.26","used":null}"#
                }
            },
        );
        build_summary(&root, now).cells[0].clone()
    };
    assert_eq!(
        one(1),
        Cell {
            mark: "OR".to_owned(),
            text: "25%".to_owned(),
            percent: Some(25),
            tone: Tone::Yellow,
        }
    );
    assert_eq!(
        one(3),
        Cell {
            mark: "OR".to_owned(),
            text: "!0%".to_owned(),
            percent: Some(0),
            tone: Tone::Red,
        }
    );
    assert_eq!(
        one(2),
        Cell {
            mark: "OR".to_owned(),
            text: "!<1%".to_owned(),
            percent: Some(1),
            tone: Tone::Red,
        }
    );
    // 剩余远大于分母：饱和为 100%，不误判为极小正值。
    assert_eq!(
        one(5),
        Cell {
            mark: "OR".to_owned(),
            text: "100%".to_owned(),
            percent: Some(100),
            tone: Tone::Green,
        }
    );
    assert_eq!(
        one(4),
        Cell {
            mark: "OR".to_owned(),
            text: "$4.3".to_owned(),
            percent: None,
            tone: Tone::Green,
        }
    );

    // 1e-28 / 100 的正数中间值舍入为 0，仍按极小正值显示。
    let tiny_tmp = tempfile::tempdir().unwrap();
    let (_, tiny_root) = store_with(
        tiny_tmp.path(),
        vec![account(6, Provider::Openrouter, "示例", true)],
    );
    write_snapshot(
        &tiny_root,
        Provider::Openrouter,
        6,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"0.0000000000000000000000000001","used":null}"#,
    );
    assert_eq!(
        build_summary(&tiny_root, now).cells,
        vec![Cell {
            mark: "OR".to_owned(),
            text: "!<1%".to_owned(),
            percent: Some(1),
            tone: Tone::Red,
        }]
    );
}

#[test]
fn preferences_control_pins_urgent_and_visibility_in_built_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let now = 1_000i64;
    let accounts = vec![
        account(1, Provider::Deepseek, "一", true),
        account(2, Provider::Kimi, "二", true),
        account(3, Provider::Openrouter, "三", true),
        account(4, Provider::Codex, "四", true),
    ];
    let (_, root) = store_with(tmp.path(), accounts);
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"80"}"#,
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        2,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"70"}"#,
    );
    write_snapshot(
        &root,
        Provider::Openrouter,
        3,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"10","used":"90"}"#,
    );

    // 单球聚焦最紧急账号，转回智能后保留多格语义。
    let ball = agentmochi_cli::panel::build_panel(&root, now, "");
    assert_eq!(ball.account_at(0), Some(3));
    assert_eq!(ball.summary.cells.len(), 1);
    assert_eq!(ball.summary.cells[0].percent, Some(10));
    assert_eq!(ball.summary.folded, 0);
    run_command(&root, &["pins", "deepseek", "kimi"]).unwrap();
    let pinned = build_summary(&root, now);
    assert_eq!(pinned.cells.len(), 1);
    assert_eq!(pinned.cells[0].mark, "OR");
    assert_eq!(pinned.folded, 0);
    run_command(&root, &["urgent", "off"]).unwrap();
    let no_urgent = build_summary(&root, now);
    assert_eq!(no_urgent.cells.len(), 1);
    assert_eq!(no_urgent.cells[0].mark, "DS");
    assert_eq!(no_urgent.folded, 0);

    run_command(&root, &["hide"]).unwrap();
    let hidden = build_summary(&root, now);
    assert_eq!(
        hidden,
        Summary {
            cells: Vec::new(),
            folded: 0,
            visible: false,
        }
    );
    assert!(!summary::load_preferences(&root).visible);
}

#[test]
fn monitor_service_summary_reads_memory_updates_and_stops_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Deepseek, "别名不应出现", true)],
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"23.456"}"#,
    );

    let mut service = MonitorService::new(root.clone());
    TrayBackground::start(&mut service);
    assert!(
        wait_for(
            || {
                let summary = TrayBackground::summary(&service);
                summary.visible && summary.cells.len() == 1 && summary.cells[0].text == "¥23"
            },
            Duration::from_secs(5)
        ),
        "摘要后台未在限时内读取本地快照"
    );

    // UI 取内存，不阻塞。
    let read_start = Instant::now();
    let snapshot = TrayBackground::summary(&service);
    assert!(read_start.elapsed() < Duration::from_millis(100));
    assert!(!format!("{snapshot:?}").contains("别名不应出现"));

    // 偏好变化自动生效。
    run_command(&root, &["hide"]).unwrap();
    assert!(wait_for(
        || !TrayBackground::summary(&service).visible,
        Duration::from_secs(5)
    ));
    run_command(&root, &["show"]).unwrap();
    assert!(wait_for(
        || TrayBackground::summary(&service).visible,
        Duration::from_secs(5)
    ));

    // 新快照自动更新。
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"0"}"#,
    );
    assert!(wait_for(
        || {
            let summary = TrayBackground::summary(&service);
            summary.cells.len() == 1 && summary.cells[0].text == "!¥0"
        },
        Duration::from_secs(5)
    ));

    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn monitor_service_on_empty_root_keeps_empty_summary_and_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let mut service = MonitorService::new(root.clone());
    TrayBackground::start(&mut service);
    std::thread::sleep(Duration::from_millis(250));
    let summary = TrayBackground::summary(&service);
    assert!(summary.cells.is_empty());
    assert_eq!(summary.folded, 0);
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
    assert!(!root.exists());
}

// The explicit Codex session is process-global, even across temporary roots.
static CODEX_SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn sample_codex(root: &Path, now: i64) -> std::sync::MutexGuard<'static, ()> {
    let guard = CODEX_SESSION.lock().unwrap_or_else(|err| err.into_inner());
    use agentmochi_cli::quota::{CODEX_SOURCE, QuotaDetail, QuotaOutput};
    use agentmochi_core::model::QuotaWindow;
    let windows = [(10080, 95, 900), (300, 24, 60)].map(|(duration, used, reset)| {
        QuotaDetail::new(QuotaWindow {
            limit_id: "codex".into(),
            duration_minutes: Some(duration),
            used_percent: Some(used.into()),
            reset_at_unix: Some(now + reset),
        })
    });
    summary::set_session_quota(
        root,
        QuotaOutput::new(
            Provider::Codex,
            7,
            "Demo",
            "ok",
            CODEX_SOURCE,
            false,
            Some(now),
            180,
            Some(now + 360),
            windows.into(),
            vec![],
        ),
    )
    .unwrap();
    guard
}

#[test]
fn taskbar_layout_selects_one_account_per_provider_without_filtering_dashboard() {
    use agentmochi_cli::panel::{build_panel, build_panel_with_settings};
    use agentmochi_core::{
        settings::Settings,
        summary::{IndicatorStyle, ProviderMode},
    };
    use agentmochi_windows::RingStyle;
    let dir = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        dir.path(),
        vec![
            account(2, Provider::Deepseek, "secondary", true),
            account(1, Provider::Deepseek, "main", true),
            account(7, Provider::Codex, "Demo", true),
            account(5, Provider::Kimi, "urgent", true),
            account(8, Provider::Glm, "disabled", false),
        ],
    );
    let now = now_unix();
    let _session = sample_codex(&root, now);
    for (provider, id, value) in [(Provider::Kimi, 5, "0"), (Provider::Deepseek, 1, "23.45")] {
        write_snapshot(
            &root,
            provider,
            id,
            "ok",
            Some(now),
            &format!(r#"{{"kind":"balance","currency":"CNY","available":"{value}"}}"#),
        );
    }
    let mut prefs = load_preferences(&root);
    prefs.indicator_style = IndicatorStyle::Progress;
    assert_eq!(build_panel(&root, now, "").account_at(0), Some(5));
    prefs.provider_layout.providers = vec![Provider::Deepseek, Provider::Codex];
    for mode in [ProviderMode::Rotate, ProviderMode::Parallel] {
        prefs.provider_layout.mode = mode;
        summary::save_preferences(&root, &prefs).unwrap();
        let panel = build_panel(&root, now, "");
        assert_eq!(panel.rows.len(), 4);
        assert_eq!(panel.indicators.len(), 2);
        assert_eq!(panel.summary.cells.len(), 2);
        assert_eq!(panel.account_at(0), Some(7));
        assert_eq!(
            panel.indicators[0].ring_style,
            RingStyle::Split([(76, Tone::Green), (5, Tone::Red)])
        );
        assert_eq!(panel.summary.cells[0].percent, Some(5));
        assert_eq!(panel.account_at(1), Some(1));
        assert_eq!(panel.indicators[1].amount.as_deref(), Some("¥23.45"));
        assert_eq!(panel.indicators[1].ring_style, RingStyle::Balance);
        assert_eq!(panel.summary.cells[1].percent, None);
        let private = build_panel_with_settings(
            &root,
            now,
            "",
            &Settings {
                privacy: true,
                ..Default::default()
            },
        );
        assert!(private.indicators.iter().all(|item| item.amount.is_none()));
        assert_eq!(private.summary.cells[1].text, "•••");
    }
    prefs.provider_layout.mode = ProviderMode::Auto;
    prefs.provider_layout.providers = vec![Provider::Deepseek];
    summary::save_preferences(&root, &prefs).unwrap();
    assert_eq!(build_panel(&root, now, "").account_at(0), Some(1));
    prefs.provider_layout.providers = vec![Provider::Glm];
    for mode in [
        ProviderMode::Auto,
        ProviderMode::Parallel,
        ProviderMode::Rotate,
    ] {
        prefs.provider_layout.mode = mode;
        summary::save_preferences(&root, &prefs).unwrap();
        let empty = build_panel(&root, now, "");
        assert!(empty.summary.cells.is_empty());
        assert!(empty.indicators.is_empty());
        assert_eq!(empty.rows.len(), 4);
    }
}

#[test]
fn taskbar_account_selection_keeps_siblings_separate_and_does_not_expand_on_removal() {
    use agentmochi_cli::panel::build_panel;
    use agentmochi_core::summary::{IndicatorStyle, ProviderMode};
    let dir = tempfile::tempdir().unwrap();
    let (store, root) = store_with(
        dir.path(),
        vec![
            account(7, Provider::Deepseek, "Work", true),
            account(3, Provider::Deepseek, "Home", true),
            account(5, Provider::Deepseek, "Old", false),
        ],
    );
    let now = now_unix();
    for (id, value) in [(7, "0"), (3, "22")] {
        write_snapshot(
            &root,
            Provider::Deepseek,
            id,
            "ok",
            Some(now),
            &format!(r#"{{"kind":"balance","currency":"CNY","available":"{value}"}}"#),
        );
    }
    let mut prefs = load_preferences(&root);
    prefs.indicator_style = IndicatorStyle::Inline;
    for mode in [ProviderMode::Rotate, ProviderMode::Parallel] {
        prefs.provider_layout.mode = mode;
        for scope in [None, Some(vec![7, 3])] {
            prefs.provider_layout.account_ids = scope;
            summary::save_preferences(&root, &prefs).unwrap();
            let panel = build_panel(&root, now, "");
            assert_eq!(panel.summary.cells.len(), 2);
            assert_eq!(
                [panel.account_at(0), panel.account_at(1)],
                [Some(3), Some(7)]
            );
            assert_ne!(panel.indicators[0].amount, panel.indicators[1].amount);
        }
    }
    for mode in [
        ProviderMode::Auto,
        ProviderMode::Rotate,
        ProviderMode::Parallel,
    ] {
        prefs.provider_layout.mode = mode;
        prefs.provider_layout.account_ids = Some(vec![3, 5]);
        summary::save_preferences(&root, &prefs).unwrap();
        let panel = build_panel(&root, now, "");
        assert_eq!(panel.rows.len(), 2);
        assert_eq!(panel.indicators.len(), 1);
        assert_eq!(panel.account_at(0), Some(3));
    }
    store.update(|c| c.accounts.retain(|a| a.id != 3)).unwrap();
    assert!(build_panel(&root, now, "").indicators.is_empty());
    for invalid in [vec![0], vec![3, 3]] {
        prefs.provider_layout.account_ids = Some(invalid);
        assert!(summary::save_preferences(&root, &prefs).is_err());
    }
    assert_eq!(
        load_preferences(&root).provider_layout.account_ids,
        Some(vec![3, 5])
    );
}

#[test]
fn codex_session_is_ephemeral_and_resets_independently() {
    use agentmochi_cli::panel::build_panel;
    use agentmochi_windows::RingStyle;
    let dir = tempfile::tempdir().unwrap();
    let (_, root) = store_with(dir.path(), vec![account(7, Provider::Codex, "Demo", true)]);
    let now = now_unix();
    let _session = sample_codex(&root, now);
    let panel = build_panel(&root, now, "");
    assert_eq!(
        panel.indicators[0].ring_style,
        RingStyle::Split([(76, Tone::Green), (5, Tone::Red)])
    );
    assert_eq!(panel.summary.cells[0].percent, Some(5));
    assert_eq!(
        build_panel(&root, now + 60, "").indicators[0].ring_style,
        RingStyle::Standard
    );
    assert_eq!(
        build_panel(&root, now + 360, "").summary.cells[0].percent,
        None
    );
    assert!(!snapshot_path(&root, Provider::Codex, 7).exists());
}

#[test]
#[ignore = "manual Windows taskbar review, close the temporary tray to finish"]
fn codex_split_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let (_, root) = store_with(dir.path(), vec![account(7, Provider::Codex, "Demo", true)]);
    let _session = sample_codex(&root, now_unix());
    agentmochi_windows::run_tray_with(Some(Box::new(MonitorService::new(root)))).unwrap();
}
