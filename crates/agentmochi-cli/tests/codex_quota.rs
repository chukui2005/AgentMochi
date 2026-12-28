//! Codex app-server 协议、超时、隐私与确认的离线测试。使用模拟连接，不启动真实客户端。

use agentmochi_cli::{
    codex::{
        CODEX_MAX_LINE_BYTES, CodexConnection, CodexConnectionFactory, CodexError, codex_notice,
        query_codex, run_codex_quota,
    },
    quota::QuotaError,
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::Duration,
};

#[derive(Default)]
struct MockState {
    sent: Vec<String>,
    connects: usize,
    shutdowns: usize,
    recv_calls: usize,
}

struct MockFactory {
    state: Rc<RefCell<MockState>>,
    script: Rc<RefCell<VecDeque<Result<String, CodexError>>>>,
    delay: Option<Duration>,
}

impl MockFactory {
    fn new(results: impl IntoIterator<Item = Result<String, CodexError>>) -> Self {
        Self {
            state: Rc::new(RefCell::new(MockState::default())),
            script: Rc::new(RefCell::new(results.into_iter().collect())),
            delay: None,
        }
    }

    fn lines(lines: &[&str]) -> Self {
        Self::new(lines.iter().map(|line| Ok((*line).to_owned())))
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    fn state(&self) -> Rc<RefCell<MockState>> {
        Rc::clone(&self.state)
    }
}

struct MockConnection {
    state: Rc<RefCell<MockState>>,
    script: Rc<RefCell<VecDeque<Result<String, CodexError>>>>,
    delay: Option<Duration>,
}

impl CodexConnectionFactory for MockFactory {
    fn connect(&self, _exe: &Path) -> Result<Box<dyn CodexConnection>, CodexError> {
        self.state.borrow_mut().connects += 1;
        Ok(Box::new(MockConnection {
            state: Rc::clone(&self.state),
            script: Rc::clone(&self.script),
            delay: self.delay,
        }))
    }
}

impl CodexConnection for MockConnection {
    fn send(&mut self, line: &str) -> Result<(), CodexError> {
        self.state.borrow_mut().sent.push(line.to_owned());
        Ok(())
    }

    fn recv(&mut self, _timeout: Duration) -> Result<String, CodexError> {
        self.state.borrow_mut().recv_calls += 1;
        if let Some(delay) = self.delay {
            std::thread::sleep(delay);
        }
        self.script
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(CodexError::Closed))
    }

    fn shutdown(&mut self) {
        self.state.borrow_mut().shutdowns += 1;
    }
}

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.into(),
        enabled,
    }
}

fn store_with(dir: &Path, refresh_seconds: u32, accounts: Vec<Account>) -> ConfigStore {
    let store = ConfigStore::new(dir.join("AgentMochi"));
    store.init().unwrap();
    store
        .update(|config| {
            config.refresh_seconds = refresh_seconds;
            config.accounts = accounts;
        })
        .unwrap();
    store
}

fn fake_codex(dir: &Path) -> PathBuf {
    let path = dir.join("codex.exe");
    fs::write(&path, b"fictional-not-executed").unwrap();
    path
}

fn init_response() -> &'static str {
    r#"{"jsonrpc":"2.0","id":1,"result":{"userAgent":"fictional-app-server"}}"#
}

fn account_response() -> &'static str {
    r#"{"jsonrpc":"2.0","id":2,"result":{"account":{"type":"chatgpt","email":"fake@example.test"}}}"#
}

fn limits_response() -> &'static str {
    r#"{"jsonrpc":"2.0","id":3,"result":{
        "rateLimits":{
            "limitId":"codex",
            "primary":{"usedPercent":63,"windowDurationMins":300,"resetsAt":4000003600},
            "secondary":{"usedPercent":88,"windowDurationMins":10080,"resetsAt":4000600000},
            "credits":{"hasCredits":true,"unlimited":false,"balance":"12.5"}
        },
        "rateLimitsByLimitId":{
            "codex":{
                "limitId":"codex",
                "primary":{"usedPercent":1,"windowDurationMins":300,"resetsAt":4000003600}
            },
            "other-model":{
                "primary":{"usedPercent":10,"windowDurationMins":600,"resetsAt":4000004000},
                "credits":{"hasCredits":true,"unlimited":true,"balance":null}
            }
        }
    }}"#
}

#[test]
fn protocol_sequence_filters_notifications_and_server_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![account(1, Provider::Codex, "工作 Codex", true)],
    );
    let factory = MockFactory::lines(&[
        r#"{"jsonrpc":"2.0","method":"account/rateLimits/updated","params":{"secret":"do-not-echo"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"server/request","params":{"secret":"do-not-echo"}}"#,
        init_response(),
        r#"{"jsonrpc":"2.0","id":99,"result":{"secret":"do-not-echo"}}"#,
        account_response(),
        r#"{"jsonrpc":"2.0","method":"account/updated","params":{"secret":"do-not-echo"}}"#,
        limits_response(),
    ]);
    let output = run_codex_quota(
        &store,
        1,
        exe.to_str().unwrap(),
        &factory,
        &|_, _| true,
        &|| 2_000,
    )
    .unwrap();
    assert_eq!(output.status, "ok");
    assert_eq!(output.source, "codex_app_server");
    assert_eq!(output.observed_at_unix, Some(2_000));
    assert_eq!(output.expires_at_unix, Some(2_360));
    assert_eq!(output.details.len(), 3);
    assert_eq!(output.summary.as_ref().unwrap().window.limit_id, "codex");
    assert_eq!(
        output
            .summary
            .as_ref()
            .unwrap()
            .remaining_percent
            .unwrap()
            .to_string(),
        "12"
    );
    assert_eq!(output.credits.len(), 2);
    let json = output.to_json().unwrap();
    assert!(json.contains(r#""remaining_percent": "37""#));
    assert!(json.contains(r#""remaining_percent": "12""#));
    assert!(json.contains(r#""duration_minutes": 10080"#));
    assert!(json.contains(r#""state": "available""#));
    assert!(json.contains(r#""state": "unlimited""#));
    assert!(!json.contains("do-not-echo"));
    assert!(!json.contains("fake@example.test"));

    let state = factory.state();
    let state = state.borrow();
    assert_eq!(state.connects, 1);
    assert_eq!(state.shutdowns, 1);
    assert_eq!(state.sent.len(), 4);
    let init: serde_json::Value = serde_json::from_str(&state.sent[0]).unwrap();
    assert_eq!(init["id"], 1);
    assert_eq!(init["method"], "initialize");
    assert_eq!(init["params"]["clientInfo"]["name"], "agentmochi");
    let initialized: serde_json::Value = serde_json::from_str(&state.sent[1]).unwrap();
    assert_eq!(initialized["method"], "initialized");
    assert!(initialized.get("id").is_none());
    let read: serde_json::Value = serde_json::from_str(&state.sent[2]).unwrap();
    assert_eq!(read["id"], 2);
    assert_eq!(read["method"], "account/read");
    assert_eq!(read["params"]["refreshToken"], false);
    let limits: serde_json::Value = serde_json::from_str(&state.sent[3]).unwrap();
    assert_eq!(limits["id"], 3);
    assert_eq!(limits["method"], "account/rateLimits/read");
    for line in &state.sent {
        assert!(!line.contains("do-not-echo"));
    }
}

#[test]
fn account_states_needs_auth_and_api_key_are_distinct() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![account(1, Provider::Codex, "Codex", true)],
    );
    for (account_line, expected_status) in [
        (
            r#"{"jsonrpc":"2.0","id":2,"result":{"account":null}}"#,
            "needs_auth",
        ),
        (
            r#"{"jsonrpc":"2.0","id":2,"result":{"account":{"type":"apiKey"}}}"#,
            "unsupported",
        ),
    ] {
        let factory = MockFactory::lines(&[init_response(), account_line]);
        let calls = Cell::new(0);
        let output = run_codex_quota(
            &store,
            1,
            exe.to_str().unwrap(),
            &factory,
            &|_, _| true,
            &|| {
                calls.set(calls.get() + 1);
                2_000
            },
        )
        .unwrap();
        assert_eq!(output.status, expected_status);
        assert!(output.details.is_empty());
        assert!(output.summary.is_none());
        assert_eq!(calls.get(), 0);
        let state = factory.state();
        let state = state.borrow();
        assert_eq!(state.sent.len(), 3);
        assert!(
            !state
                .sent
                .iter()
                .any(|line| line.contains("rateLimits/read"))
        );
        assert_eq!(state.shutdowns, 1);
    }
}

#[test]
fn clock_is_read_after_confirmation_and_response() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        3,
        vec![account(1, Provider::Codex, "Codex", true)],
    );
    let factory = MockFactory::lines(&[init_response(), account_response(), limits_response()]);
    let fake_time = Rc::new(Cell::new(1_000));
    let clock_calls = Rc::new(Cell::new(0));
    let clock = {
        let fake_time = Rc::clone(&fake_time);
        let clock_calls = Rc::clone(&clock_calls);
        move || {
            clock_calls.set(clock_calls.get() + 1);
            fake_time.get()
        }
    };
    let confirm = |_: &Account, _: &Path| {
        assert_eq!(clock_calls.get(), 0);
        fake_time.set(1_010);
        true
    };
    let output =
        run_codex_quota(&store, 1, exe.to_str().unwrap(), &factory, &confirm, &clock).unwrap();
    assert_eq!(clock_calls.get(), 1);
    assert_eq!(output.observed_at_unix, Some(1_010));
    assert_eq!(output.expires_at_unix, Some(1_016));
    assert_eq!(output.status, "ok");
}

#[test]
fn protocol_errors_timeouts_and_oversized_lines_are_redacted_and_cleaned_up() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![account(1, Provider::Codex, "Codex", true)],
    );
    let error_cases = [
        (
            MockFactory::new([Ok(
                r#"{"jsonrpc":"2.0","id":1,"error":{"code":-1,"message":"echo do-not-echo"}}"#
                    .to_owned(),
            )]),
            CodexError::Protocol,
        ),
        (
            MockFactory::new([Ok("not json do-not-echo".to_owned())]),
            CodexError::Protocol,
        ),
        (
            MockFactory::new([Err(CodexError::Timeout)]),
            CodexError::Timeout,
        ),
        (
            MockFactory::new([Ok("x".repeat(CODEX_MAX_LINE_BYTES + 1))]),
            CodexError::ResponseTooLarge,
        ),
    ];
    for (factory, expected) in error_cases {
        let error = run_codex_quota(
            &store,
            1,
            exe.to_str().unwrap(),
            &factory,
            &|_, _| true,
            &|| 2_000,
        )
        .unwrap_err();
        assert!(matches!(error, QuotaError::Codex(ref inner) if *inner == expected));
        let text = error.to_string();
        assert!(!text.contains("do-not-echo"));
        let state = factory.state();
        assert_eq!(state.borrow().shutdowns, 1);
    }

    let factory = MockFactory::lines(&[init_response()]).with_delay(Duration::from_millis(20));
    let mut connection = factory.connect(&exe).unwrap();
    let result = query_codex(&mut *connection, Duration::from_millis(1));
    assert!(matches!(result, Err(CodexError::Timeout)));
    assert_eq!(factory.state().borrow().shutdowns, 1);
}

#[test]
fn cancelled_or_invalid_requests_never_connect_or_clock() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![
            account(1, Provider::Codex, "Codex", true),
            account(2, Provider::Codex, "Disabled", false),
            account(3, Provider::ClaudeCode, "Claude", true),
        ],
    );
    let factory = MockFactory::lines(&[init_response()]);
    let clock_calls = Cell::new(0);
    let clock = || {
        clock_calls.set(clock_calls.get() + 1);
        2_000
    };
    let confirm_calls = Cell::new(0);
    let confirm = |_: &Account, _: &Path| {
        confirm_calls.set(confirm_calls.get() + 1);
        false
    };
    let error =
        run_codex_quota(&store, 1, exe.to_str().unwrap(), &factory, &confirm, &clock).unwrap_err();
    assert!(matches!(error, QuotaError::Cancelled));
    assert_eq!(confirm_calls.get(), 1);
    assert_eq!(factory.state().borrow().connects, 0);
    assert_eq!(clock_calls.get(), 0);

    for (id, path, expected) in [
        (2, exe.to_str().unwrap(), "disabled"),
        (3, exe.to_str().unwrap(), "provider"),
        (1, "codex.exe", "relative"),
        (1, r"\\server\share\codex.exe", "invalid"),
        (1, r"\\?\C:\tmp\codex.exe", "invalid"),
        (1, r"C:\does-not-exist\codex.exe", "missing"),
    ] {
        let confirm_calls = Cell::new(0);
        let confirm = |_: &Account, _: &Path| {
            confirm_calls.set(confirm_calls.get() + 1);
            true
        };
        let error = run_codex_quota(&store, id, path, &factory, &confirm, &clock).unwrap_err();
        assert_eq!(confirm_calls.get(), 0);
        assert_eq!(factory.state().borrow().connects, 0);
        assert_eq!(clock_calls.get(), 0);
        let text = error.to_string();
        match expected {
            "disabled" => assert!(text.contains("未启用"), "{text}"),
            "provider" => assert!(text.contains("暂不支持"), "{text}"),
            "relative" => assert!(text.contains("绝对路径"), "{text}"),
            "invalid" => assert!(text.contains("路径无效"), "{text}"),
            "missing" => assert!(text.contains("不存在"), "{text}"),
            _ => unreachable!(),
        }
    }
}

#[test]
fn notice_and_single_run_do_not_persist_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![account(1, Provider::Codex, "工作 Codex", true)],
    );
    let account = account(1, Provider::Codex, "工作 Codex", true);
    let notice = codex_notice(&account, &exe);
    assert!(notice.contains("工作 Codex"));
    assert!(notice.contains(exe.to_str().unwrap()));
    assert!(notice.contains("仅本次"));
    assert!(notice.contains("不读取凭据或日志"));
    assert!(notice.contains("不猜测账号身份"));
    assert!(notice.contains("当前登录"));

    let root = tmp.path().join("AgentMochi");
    let before = list_names(&root);
    let factory = MockFactory::lines(&[init_response(), account_response(), limits_response()]);
    run_codex_quota(
        &store,
        1,
        exe.to_str().unwrap(),
        &factory,
        &|_, _| true,
        &|| 2_000,
    )
    .unwrap();
    assert_eq!(list_names(&root), before);
    assert!(!root.join("credentials").exists());
}

#[test]
fn manual_check_rejects_expired_windows_even_with_credits() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    let store = store_with(
        tmp.path(),
        180,
        vec![account(1, Provider::Codex, "Work", true)],
    );
    let check = |now| {
        run_codex_quota(
            &store,
            1,
            exe.to_str().unwrap(),
            &MockFactory::lines(&[init_response(), account_response(), limits_response()]),
            &|_, _| true,
            &|| now,
        )
    };
    assert!(check(4_000_599_999).is_ok());
    assert!(matches!(
        check(4_000_600_000),
        Err(QuotaError::Codex(CodexError::NoUsableData))
    ));
}

fn list_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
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
fn cli_requires_flag_valid_path_and_interactive_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = fake_codex(tmp.path());
    store_with(
        tmp.path(),
        180,
        vec![
            account(1, Provider::Codex, "工作 Codex", true),
            account(2, Provider::Codex, "Disabled", false),
            account(3, Provider::ClaudeCode, "Claude", true),
            account(4, Provider::Kimi, "Kimi", true),
        ],
    );
    let missing_flag = binary(tmp.path(), &["quota", "1"], None);
    assert!(!missing_flag.status.success());
    assert!(missing_flag.stdout.is_empty());
    assert!(
        String::from_utf8(missing_flag.stderr)
            .unwrap()
            .contains("--codex-exe")
    );

    let relative = binary(
        tmp.path(),
        &["quota", "1", "--codex-exe", "codex.exe"],
        None,
    );
    assert!(!relative.status.success());
    assert!(
        String::from_utf8(relative.stderr)
            .unwrap()
            .contains("绝对路径")
    );

    let unc = binary(
        tmp.path(),
        &["quota", "1", "--codex-exe", r"\\server\share\codex.exe"],
        None,
    );
    assert!(!unc.status.success());
    assert!(String::from_utf8(unc.stderr).unwrap().contains("路径无效"));

    let disabled = binary(
        tmp.path(),
        &["quota", "2", "--codex-exe", exe.to_str().unwrap()],
        None,
    );
    assert!(!disabled.status.success());
    assert!(
        String::from_utf8(disabled.stderr)
            .unwrap()
            .contains("未启用")
    );

    let claude = binary(
        tmp.path(),
        &["quota", "3", "--codex-exe", exe.to_str().unwrap()],
        None,
    );
    assert!(!claude.status.success());
    assert!(
        String::from_utf8(claude.stderr)
            .unwrap()
            .contains("不接受 --codex-exe")
    );

    let kimi = binary(tmp.path(), &["quota", "4"], None);
    assert!(!kimi.status.success());
    assert!(
        String::from_utf8(kimi.stderr)
            .unwrap()
            .contains("暂不支持额度查询")
    );

    for stdin in [None, Some("y\n")] {
        let out = binary(
            tmp.path(),
            &["quota", "1", "--codex-exe", exe.to_str().unwrap()],
            stdin,
        );
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("工作 Codex"), "{stderr}");
        assert!(stderr.contains(exe.to_str().unwrap()), "{stderr}");
        assert!(stderr.contains("仅本次"), "{stderr}");
        assert!(stderr.contains("不读取凭据或日志"), "{stderr}");
        assert!(stderr.contains("已取消"), "{stderr}");
        assert!(!stderr.contains("无法启动 Codex app-server"), "{stderr}");
    }
}

#[test]
fn cli_usage_lists_quota_and_bridge() {
    let out = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("claude-bridge"));
    assert!(text.contains("quota"));
    assert!(text.contains("--codex-exe"));
}
