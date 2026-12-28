//! 新 CLI 命令的离线进程测试：临时 APPDATA，不联网、不使用真实凭据。

use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.into(),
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

fn binary(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", dir)
        .args(args)
        .output()
        .unwrap()
}

fn binary_with_stdin(dir: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

fn write_claude_sample(root: &Path, store: &ConfigStore, id: u64, now: i64) {
    let sample = r#"{"rate_limits":{"five_hour":{"used_percentage":63,"resets_at":4000003600},"seven_day":{"used_percentage":88,"resets_at":4000600000}}}"#;
    let mut input = sample.as_bytes();
    assert!(agentmochi_cli::claude::bridge_sample(
        root, store, id, &mut input, now
    ));
}

#[test]
fn providers_lists_all_nine_without_reading_config() {
    let tmp = tempfile::tempdir().unwrap();
    let out = binary(tmp.path(), &["providers"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    for provider in [
        "claude_code",
        "codex",
        "cursor",
        "github_copilot",
        "deepseek",
        "kimi",
        "glm",
        "siliconflow",
        "openrouter",
    ] {
        assert!(text.contains(provider), "{provider}");
    }
    assert!(text.contains("暂不支持"));
    assert!(text.contains("add-key"));
    assert!(!tmp.path().join("AgentMochi").exists());
}

#[test]
fn missing_or_empty_config_outputs_empty_json_with_providers_hint() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [&["refresh"][..], &["status", "--json"][..]] {
        let out = binary(tmp.path(), args);
        assert_eq!(out.status.code(), Some(0));
        let value = stdout_json(&out);
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["accounts"], Value::Array(Vec::new()));
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("providers"));
        assert!(!String::from_utf8(out.stdout).unwrap().contains("providers"));
    }
    assert!(!tmp.path().join("AgentMochi").exists());
}

#[test]
fn corrupt_config_fails_without_json() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.json"), b"{broken").unwrap();
    for args in [&["status", "--json"][..], &["refresh"][..]] {
        let out = binary(tmp.path(), args);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn refresh_exit_codes_for_success_partial_and_all_failed() {
    // 成功：只有 Claude 样本，只重读本地样本。
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(1, Provider::ClaudeCode, "Claude 测试", true);
    let (store, root) = store_with(tmp.path(), vec![claude]);
    write_claude_sample(&root, &store, 1, agentmochi_cli::quota::now_unix());
    let out = binary(tmp.path(), &["refresh"]);
    assert_eq!(out.status.code(), Some(0));
    let value = stdout_json(&out);
    assert_eq!(value["accounts"][0]["account_id"], 1);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], false);
    assert_eq!(value["accounts"][0]["metrics"][0]["kind"], "quota");
    let out = binary(tmp.path(), &["status", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let value = stdout_json(&out);
    assert_eq!(value["accounts"][0]["status"], "ok");

    // 部分失败：Claude 成功，Kimi 非交互取消。
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::ClaudeCode, "Claude 测试", true),
            account(2, Provider::Kimi, "Kimi 测试", true),
        ],
    );
    write_claude_sample(&root, &store, 1, agentmochi_cli::quota::now_unix());
    let out = binary(tmp.path(), &["refresh"]);
    assert_eq!(out.status.code(), Some(2));
    let value = stdout_json(&out);
    let accounts = value["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0]["status"], "ok");
    assert_eq!(accounts[1]["status"], "cancelled");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("已取消"));
    assert!(stderr.contains("将查询"));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(!stdout.contains("已取消"));
    assert!(!stdout.contains("将查询"));
    assert!(!root.join("credentials").exists());
    assert!(!root.join("snapshots").exists());
    let out = binary(tmp.path(), &["status", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let value = stdout_json(&out);
    assert_eq!(value["accounts"][1]["status"], "waiting");
    assert!(!root.join("snapshots").exists());

    // 全部失败：仅 Kimi，非交互取消。
    let tmp = tempfile::tempdir().unwrap();
    store_with(tmp.path(), vec![account(3, Provider::Kimi, "Kimi", true)]);
    let out = binary(tmp.path(), &["refresh"]);
    assert_eq!(out.status.code(), Some(1));
    let value = stdout_json(&out);
    assert_eq!(value["accounts"][0]["status"], "cancelled");
    assert!(String::from_utf8(out.stderr).unwrap().contains("已取消"));
    assert!(!tmp.path().join("AgentMochi").join("credentials").exists());
}

#[test]
fn refresh_argument_errors_are_rejected_before_any_output() {
    let tmp = tempfile::tempdir().unwrap();
    store_with(tmp.path(), vec![account(1, Provider::Kimi, "Kimi", true)]);
    for (args, expected) in [
        (&["refresh", "abc"][..], "账号 ID 无效"),
        (
            &["refresh", "1", "--codex-exe", r"C:\fake\codex.exe"][..],
            "不是 Codex",
        ),
        (&["refresh", "--codex-exe"][..], "用法：agentmochi refresh"),
        (&["refresh", "1", "extra"][..], "用法：agentmochi refresh"),
        (&["refresh", "99"][..], "找不到该账号"),
        (&["status"][..], "用法：agentmochi status --json"),
        (
            &["status", "--json", "extra"][..],
            "用法：agentmochi status --json",
        ),
    ] {
        let out = binary(tmp.path(), args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
    }
}

#[test]
fn add_key_requires_interactive_input_and_rejects_other_services() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(
        tmp.path(),
        vec![
            account(1, Provider::Deepseek, "DeepSeek", true),
            account(2, Provider::Cursor, "Cursor", true),
            account(3, Provider::Glm, "GLM", false),
        ],
    );
    let out = binary(tmp.path(), &["add-key", "1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr).unwrap().contains("已取消"));
    assert!(!root.join("credentials").exists());

    let out = binary_with_stdin(tmp.path(), &["add-key", "1"], "fictional-secret\n");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("已取消"));
    assert!(!stderr.contains("fictional-secret"));
    assert!(!root.join("credentials").exists());

    for args in [
        &["add-key", "2"][..],
        &["credential", "set", "2"],
        &["credential", "check", "2"],
    ] {
        let out = binary(tmp.path(), args);
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8(out.stderr)
                .unwrap()
                .contains("不使用 API Key")
        );
        assert!(!root.join("credentials").exists());
    }
    let out = binary_with_stdin(
        tmp.path(),
        &["credential", "set", "1"],
        "fictional-secret\n",
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("已取消") && !stderr.contains("fictional-secret"));
    assert!(!root.join("credentials").exists());

    let out = binary(tmp.path(), &["add-key", "3"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr).unwrap().contains("未启用"));

    let out = binary(tmp.path(), &["add-key", "1", "fictional-secret"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!stderr.contains("fictional-secret"));
    assert!(out.stdout.is_empty());
    assert!(!root.join("credentials").exists());
}

#[test]
fn status_json_is_read_only_for_snapshots_and_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi, "Kimi", true);
    let (_store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    agentmochi_core::credentials::AuthorizedCredential::request(&root, &kimi, |_| true)
        .unwrap()
        .save(|| Ok("fictional-test-key".into()))
        .unwrap();
    let snapshot_dir = root.join("snapshots").join("kimi");
    fs::create_dir_all(&snapshot_dir).unwrap();
    let snapshot = snapshot_dir.join("1.json");
    let snapshot_json = r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#;
    fs::write(&snapshot, snapshot_json).unwrap();
    let credentials_before = fs::read(root.join("credentials").join("1.dpapi")).unwrap();
    let out = binary(tmp.path(), &["status", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let value = stdout_json(&out);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["metrics"][0]["available"], "4.20");
    assert_eq!(fs::read(&snapshot).unwrap(), snapshot_json.as_bytes());
    assert_eq!(
        fs::read(root.join("credentials").join("1.dpapi")).unwrap(),
        credentials_before
    );
    let mut entries: Vec<_> = fs::read_dir(&snapshot_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, vec![std::ffi::OsString::from("1.json")]);
}
