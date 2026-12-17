//! Claude Code 桥接与只读额度查询的离线测试。不调用真实客户端、不联网。

use agentmochi_cli::{
    claude::{bridge_sample, load_claude_sample, read_claude_quota},
    quota::QuotaError,
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.into(),
        enabled,
    }
}

fn store_with(dir: &Path, accounts: Vec<Account>) -> ConfigStore {
    let store = ConfigStore::new(dir.join("AgentMochi"));
    store.init().unwrap();
    store.update(|config| config.accounts = accounts).unwrap();
    store
}

fn feed(root: &Path, store: &ConfigStore, id: u64, json: &str, now: i64) -> bool {
    let mut input = json.as_bytes();
    bridge_sample(root, store, id, &mut input, now)
}

fn sample_file(dir: &Path, id: u64) -> std::path::PathBuf {
    dir.join("AgentMochi")
        .join("quota")
        .join("claude")
        .join(format!("{id}.json"))
}

const FULL: &str = r#"{
    "session_id": "private-session",
    "context_window": {"used_percentage": 99, "secret": "context-secret"},
    "rate_limits": {
        "five_hour": {"used_percentage": 63, "resets_at": 2000, "extra": "raw-secret"},
        "seven_day": {"used_percentage": 88, "resets_at": 9000}
    }
}"#;

#[test]
fn bridge_stores_only_whitelisted_fields_by_account() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    assert!(feed(&root, &store, 1, FULL, 1_000));
    let raw = fs::read_to_string(sample_file(tmp.path(), 1)).unwrap();
    assert!(raw.contains("five_hour"));
    assert!(raw.contains("seven_day"));
    assert!(raw.contains("1000"));
    for forbidden in [
        "private-session",
        "context-secret",
        "context_window",
        "raw-secret",
        "session_id",
        "used_percentage\": 99",
    ] {
        assert!(!raw.contains(forbidden), "{forbidden}");
    }
    let sample = load_claude_sample(&root, 1).unwrap();
    assert_eq!(sample.observed_at_unix, 1_000);
    assert_eq!(sample.windows.len(), 2);
    assert_eq!(sample.windows[0].limit_id, "five_hour");
    assert_eq!(sample.windows[1].limit_id, "seven_day");
    assert!(!sample_file(tmp.path(), 2).exists());
    assert!(
        tmp.path()
            .join("AgentMochi")
            .join("quota")
            .join("claude")
            .join("1.lock")
            .exists()
    );
}

#[test]
fn bridge_ignores_disabled_unknown_and_other_providers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![
            account(1, Provider::ClaudeCode, "Claude", false),
            account(2, Provider::Codex, "Codex", true),
        ],
    );
    assert!(!feed(&root, &store, 1, FULL, 1_000));
    assert!(!feed(&root, &store, 2, FULL, 1_000));
    assert!(!feed(&root, &store, 99, FULL, 1_000));
    assert!(!root.join("quota").exists());
}

#[test]
fn partial_event_replaces_windows_and_invalid_event_does_not_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    assert!(feed(&root, &store, 1, FULL, 1_000));

    // 只收到 5h：本次 7d 缺失，显示未知，不继承旧周窗口。
    let only_five = r#"{"rate_limits":{"five_hour":{"used_percentage":70,"resets_at":2000}}}"#;
    assert!(feed(&root, &store, 1, only_five, 1_010));
    let sample = load_claude_sample(&root, 1).unwrap();
    assert_eq!(sample.observed_at_unix, 1_010);
    assert_eq!(sample.windows.len(), 1);
    assert_eq!(sample.windows[0].limit_id, "five_hour");
    assert_eq!(sample.windows[0].used_percent.unwrap().to_string(), "70");

    let before = fs::read(sample_file(tmp.path(), 1)).unwrap();
    let invalid =
        r#"{"rate_limits":{"five_hour":{"resets_at":2000},"seven_day":{"used_percentage":-1}}}"#;
    assert!(!feed(&root, &store, 1, invalid, 1_020));
    assert!(!feed(&root, &store, 1, "{}", 1_030));
    assert!(!feed(&root, &store, 1, "not json", 1_040));
    assert_eq!(fs::read(sample_file(tmp.path(), 1)).unwrap(), before);

    let output = read_claude_quota(&root, &store, 1, 1_020).unwrap();
    assert_eq!(output.status, "ok");
    assert_eq!(output.details.len(), 2);
    assert_eq!(output.details[0].window.limit_id, "five_hour");
    assert_eq!(
        output.details[0].remaining_percent.unwrap().to_string(),
        "30"
    );
    assert_eq!(output.details[1].window.limit_id, "seven_day");
    assert_eq!(output.details[1].window.used_percent, None);
    assert_eq!(output.details[1].remaining_percent, None);
    assert_eq!(
        output.summary.as_ref().unwrap().window.limit_id,
        "five_hour"
    );
}

#[test]
fn out_of_order_now_is_rejected_but_usage_may_drop_with_new_time() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    assert!(feed(&root, &store, 1, FULL, 1_000));
    let before = fs::read(sample_file(tmp.path(), 1)).unwrap();
    assert!(!feed(&root, &store, 1, FULL, 999));
    assert_eq!(fs::read(sample_file(tmp.path(), 1)).unwrap(), before);

    // 无 reset 时也不按用量单调性拒绝较新事件，避免卡死。
    let no_reset_high = r#"{"rate_limits":{"five_hour":{"used_percentage":80}}}"#;
    let no_reset_low = r#"{"rate_limits":{"five_hour":{"used_percentage":50}}}"#;
    assert!(feed(&root, &store, 1, no_reset_high, 1_100));
    assert!(feed(&root, &store, 1, no_reset_low, 1_110));
    let sample = load_claude_sample(&root, 1).unwrap();
    assert_eq!(sample.observed_at_unix, 1_110);
    assert_eq!(sample.windows[0].used_percent.unwrap().to_string(), "50");
    assert_eq!(sample.windows[0].reset_at_unix, None);
}

#[test]
fn oversized_or_invalid_input_is_ignored_and_cache_read_is_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    let padding = "x".repeat(70 * 1024);
    let huge =
        format!(r#"{{"rate_limits":{{"five_hour":{{"used_percentage":10}}}},"pad":"{padding}"}}"#);
    assert!(!feed(&root, &store, 1, &huge, 1_000));
    assert!(!sample_file(tmp.path(), 1).exists());

    fs::create_dir_all(sample_file(tmp.path(), 1).parent().unwrap()).unwrap();
    fs::write(sample_file(tmp.path(), 1), huge.as_bytes()).unwrap();
    assert!(load_claude_sample(&root, 1).is_none());
    let output = read_claude_quota(&root, &store, 1, 1_000).unwrap();
    assert_eq!(output.status, "waiting");
}

#[test]
fn concurrent_bridges_serialize_with_the_file_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    std::thread::scope(|scope| {
        for index in 0..8 {
            let root = &root;
            let store = &store;
            scope.spawn(move || {
                let json = format!(
                    r#"{{"rate_limits":{{"five_hour":{{"used_percentage":{},"resets_at":2000}}}}}}"#,
                    10 + index
                );
                assert!(feed(root, store, 1, &json, 1_000));
            });
        }
    });
    let sample = load_claude_sample(&root, 1).unwrap();
    assert_eq!(sample.windows.len(), 1);
    let dir = root.join("quota").join("claude");
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["1.json", "1.lock"]);
}

#[test]
fn quota_waits_and_marks_expired_without_changing_sample_time() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "Claude", true)],
    );
    let waiting = read_claude_quota(&root, &store, 1, 1_000).unwrap();
    assert_eq!(waiting.status, "waiting");
    assert_eq!(waiting.observed_at_unix, None);
    assert_eq!(waiting.summary, None);
    assert_eq!(waiting.details.len(), 2);
    assert!(
        waiting
            .details
            .iter()
            .all(|detail| detail.remaining_percent.is_none())
    );

    assert!(feed(&root, &store, 1, FULL, 1_000));
    let before = fs::read(sample_file(tmp.path(), 1)).unwrap();
    let fresh = read_claude_quota(&root, &store, 1, 1_360).unwrap();
    assert_eq!(fresh.status, "ok");
    assert_eq!(fresh.observed_at_unix, Some(1_000));
    assert_eq!(fresh.expires_at_unix, Some(1_360));
    assert_eq!(
        fresh.details[0].remaining_percent.unwrap().to_string(),
        "37"
    );
    assert_eq!(
        fresh.details[1].remaining_percent.unwrap().to_string(),
        "12"
    );
    assert_eq!(fresh.summary.as_ref().unwrap().window.limit_id, "seven_day");
    assert_eq!(
        fresh
            .summary
            .as_ref()
            .unwrap()
            .remaining_percent
            .unwrap()
            .to_string(),
        "12"
    );
    assert_eq!(fs::read(sample_file(tmp.path(), 1)).unwrap(), before);

    let stale = read_claude_quota(&root, &store, 1, 1_361).unwrap();
    assert_eq!(stale.status, "expired");
    assert!(stale.stale);
    assert_eq!(stale.observed_at_unix, Some(1_000));
    assert_eq!(
        stale.details[0].remaining_percent.unwrap().to_string(),
        "37"
    );
    assert_eq!(fs::read(sample_file(tmp.path(), 1)).unwrap(), before);

    // 重置时间已过也视为过期，时间戳保持不变。
    let reset_passed = r#"{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":1100}}}"#;
    assert!(feed(&root, &store, 1, reset_passed, 1_000));
    let before = fs::read(sample_file(tmp.path(), 1)).unwrap();
    let expired = read_claude_quota(&root, &store, 1, 1_200).unwrap();
    assert_eq!(expired.status, "expired");
    assert_eq!(expired.details[0].expired, Some(true));
    assert_eq!(expired.observed_at_unix, Some(1_000));
    assert_eq!(fs::read(sample_file(tmp.path(), 1)).unwrap(), before);
}

#[test]
fn quota_rejects_disabled_and_non_claude_accounts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = store_with(
        tmp.path(),
        vec![
            account(1, Provider::ClaudeCode, "Claude", false),
            account(2, Provider::Codex, "Codex", true),
        ],
    );
    assert!(matches!(
        read_claude_quota(&root, &store, 1, 1_000),
        Err(QuotaError::Disabled)
    ));
    assert!(matches!(
        read_claude_quota(&root, &store, 2, 1_000),
        Err(QuotaError::UnsupportedProvider)
    ));
    assert!(matches!(
        read_claude_quota(&root, &store, 99, 1_000),
        Err(QuotaError::AccountNotFound)
    ));
}

fn binary(dir: &Path, args: &[&str], stdin: Option<&str>) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentmochi"));
    command
        .env("APPDATA", dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = command.spawn().unwrap();
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

#[test]
fn cli_bridge_is_silent_and_quota_reports_waiting_or_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    store_with(
        tmp.path(),
        vec![
            account(1, Provider::ClaudeCode, "Claude", true),
            account(2, Provider::ClaudeCode, "Disabled", false),
            account(4, Provider::ClaudeCode, "Waiting", true),
        ],
    );
    let future = r#"{
        "session_id": "private-session",
        "context_window": {"used_percentage": 99},
        "rate_limits": {
            "five_hour": {"used_percentage": 63, "resets_at": 4000003600},
            "seven_day": {"used_percentage": 88, "resets_at": 4000600000}
        }
    }"#;
    let bridge = binary(tmp.path(), &["claude-bridge", "1"], Some(future));
    assert!(bridge.status.success());
    assert!(bridge.stdout.is_empty());
    assert!(bridge.stderr.is_empty());
    assert!(sample_file(tmp.path(), 1).exists());

    let disabled = binary(tmp.path(), &["claude-bridge", "2"], Some(FULL));
    assert!(disabled.status.success());
    assert!(disabled.stdout.is_empty());
    assert!(disabled.stderr.is_empty());
    assert!(!sample_file(tmp.path(), 2).exists());

    let waiting = binary(tmp.path(), &["quota", "3"], None);
    assert!(!waiting.status.success());
    assert!(
        String::from_utf8(waiting.stderr)
            .unwrap()
            .contains("找不到该账号")
    );

    let waiting = binary(tmp.path(), &["quota", "4"], None);
    assert!(waiting.status.success());
    let waiting_json = String::from_utf8(waiting.stdout).unwrap();
    assert!(waiting_json.contains(r#""status": "waiting""#));

    let disabled_quota = binary(tmp.path(), &["quota", "2"], None);
    assert!(!disabled_quota.status.success());
    assert!(disabled_quota.stdout.is_empty());
    assert!(
        String::from_utf8(disabled_quota.stderr)
            .unwrap()
            .contains("未启用")
    );

    let waiting = binary(tmp.path(), &["quota", "1"], None);
    assert!(waiting.status.success());
    let json = String::from_utf8(waiting.stdout).unwrap();
    assert!(json.contains(r#""status": "ok""#));
    assert!(json.contains(r#""source": "statusline_sample""#));
    assert!(!json.contains("private-session"));

    let flag = binary(
        tmp.path(),
        &["quota", "1", "--codex-exe", r"C:\tmp\codex.exe"],
        None,
    );
    assert!(!flag.status.success());
    assert!(
        String::from_utf8(flag.stderr)
            .unwrap()
            .contains("不接受 --codex-exe")
    );
    assert!(root.join("quota").exists());
}
