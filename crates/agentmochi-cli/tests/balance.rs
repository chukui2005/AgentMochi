//! 离线集成测试：模拟传输 + 临时目录里的 DPAPI 凭据，不联网、不使用真实密钥。

use agentmochi_adapters::{
    BalanceError, BalanceTarget, Scope, Transport, TransportError, TransportRequest,
    TransportResponse,
};
use agentmochi_cli::balance::{BalanceCommandError, resolve_scope, run_balance, target_notice};
use agentmochi_core::{
    config::ConfigStore,
    credentials::{AuthorizedCredential, CredentialError},
    model::{Account, Provider},
};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    process::Command,
};

const SECRET: &str = "fictional-test-key";

fn account(id: u64, provider: Provider, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: "示例".into(),
        enabled,
    }
}

fn store_with(dir: &Path, accounts: Vec<Account>) -> ConfigStore {
    let store = ConfigStore::new(dir.join("AgentMochi"));
    store.init().unwrap();
    store.update(|config| config.accounts = accounts).unwrap();
    store
}

fn save_secret(root: &Path, account: &Account) {
    AuthorizedCredential::request(root, account, |_| true)
        .unwrap()
        .save(|| Ok(SECRET.into()))
        .unwrap();
}

struct Mock {
    response: Result<TransportResponse, TransportError>,
    calls: RefCell<Vec<(String, Vec<u8>)>>,
}

impl Mock {
    fn ok(status: u16, body: &str) -> Self {
        Self {
            response: Ok(TransportResponse {
                status,
                retry_after_seconds: None,
                body: body.to_owned(),
            }),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<u8>)> {
        self.calls.borrow().clone()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls
            .borrow_mut()
            .push((request.url().to_owned(), request.bearer().to_vec()));
        self.response.clone()
    }
}

#[test]
fn unknown_account_is_rejected_first() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(1, Provider::Kimi, true)]);
    let root = tmp.path().join("AgentMochi");
    let mock = Mock::ok(200, "{}");
    let asked = Cell::new(0);
    let confirm = |_: &Account| {
        asked.set(asked.get() + 1);
        true
    };
    let error = run_balance(&root, &store, 99, false, &mock, &confirm).unwrap_err();
    assert!(matches!(error, BalanceCommandError::AccountNotFound));
    assert_eq!(asked.get(), 0);
    assert!(mock.calls().is_empty());
}

#[test]
fn disabled_account_is_rejected_without_reading_or_requesting() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(1, Provider::Deepseek, false)]);
    let root = tmp.path().join("AgentMochi");
    let mock = Mock::ok(200, "{}");
    let asked = Cell::new(0);
    let confirm = |_: &Account| {
        asked.set(asked.get() + 1);
        true
    };
    let error = run_balance(&root, &store, 1, false, &mock, &confirm).unwrap_err();
    assert!(matches!(error, BalanceCommandError::Disabled));
    assert_eq!(asked.get(), 0);
    assert!(mock.calls().is_empty());
    assert!(!root.join("credentials").exists());
    assert!(error.to_string().contains("未启用"));
}

#[test]
fn cancelled_confirmation_reads_no_credential_and_sends_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(2, Provider::Kimi, true)]);
    let root = tmp.path().join("AgentMochi");
    let mock = Mock::ok(200, "{}");
    let asked = Cell::new(0);
    let confirm = |_: &Account| {
        asked.set(asked.get() + 1);
        false
    };
    let error = run_balance(&root, &store, 2, false, &mock, &confirm).unwrap_err();
    assert!(matches!(
        error,
        BalanceCommandError::Credential(CredentialError::Cancelled)
    ));
    assert_eq!(asked.get(), 1);
    assert!(mock.calls().is_empty());
    // 没有凭据文件时报的是取消而不是读取失败，说明没有打开文件。
    assert!(!root.join("credentials").exists());
    assert!(error.to_string().contains("已取消"));
}

#[test]
fn scope_rules_keep_openrouter_on_key_and_reject_other_account_flags() {
    assert_eq!(
        resolve_scope(Provider::Openrouter, false).unwrap(),
        Scope::Key
    );
    assert_eq!(
        resolve_scope(Provider::Openrouter, true).unwrap(),
        Scope::Account
    );
    assert_eq!(
        resolve_scope(Provider::Deepseek, false).unwrap(),
        Scope::Account
    );
    assert_eq!(
        resolve_scope(Provider::Kimi, false).unwrap(),
        Scope::Account
    );
    for provider in [Provider::Deepseek, Provider::Kimi] {
        assert!(matches!(
            resolve_scope(provider, true),
            Err(BalanceCommandError::AccountFlagUnsupported)
        ));
    }
    for provider in [Provider::Codex, Provider::ClaudeCode, Provider::Siliconflow] {
        assert!(matches!(
            resolve_scope(provider, false),
            Err(BalanceCommandError::UnsupportedProvider)
        ));
    }
}

#[test]
fn account_flag_is_rejected_before_confirmation_and_request() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(3, Provider::Deepseek, true)]);
    let root = tmp.path().join("AgentMochi");
    let mock = Mock::ok(200, "{}");
    let asked = Cell::new(0);
    let confirm = |_: &Account| {
        asked.set(asked.get() + 1);
        true
    };
    let error = run_balance(&root, &store, 3, true, &mock, &confirm).unwrap_err();
    assert!(matches!(error, BalanceCommandError::AccountFlagUnsupported));
    assert_eq!(asked.get(), 0);
    assert!(mock.calls().is_empty());
    assert!(error.to_string().contains("--account"));
}

#[test]
fn successful_query_uses_the_saved_secret_once() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(4, Provider::Kimi, true)]);
    let root = tmp.path().join("AgentMochi");
    let saved = account(4, Provider::Kimi, true);
    save_secret(&root, &saved);
    let body = r#"{"code":0,"status":true,"data":
        {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;
    let mock = Mock::ok(200, body);
    let confirm = |_: &Account| true;
    let output = run_balance(&root, &store, 4, false, &mock, &confirm).unwrap();
    let json = output.to_json().unwrap();
    assert!(json.contains(r#""schema_version": 1"#));
    assert!(json.contains(r#""provider": "kimi""#));
    assert!(json.contains(r#""account_id": 4"#));
    assert!(json.contains(r#""alias": "示例""#));
    assert!(json.contains(r#""scope": "account""#));
    assert!(json.contains(r#""status": "ok""#));
    assert!(json.contains(r#""kind": "balance""#));
    assert!(json.contains(r#""currency": "CNY""#));
    assert!(json.contains(r#""available": "10""#));
    assert!(json.contains(r#""cash": "-2""#));
    assert!(!json.contains(SECRET));
    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "https://api.moonshot.cn/v1/users/me/balance");
    assert_eq!(calls[0].1, SECRET.as_bytes());
}

#[test]
fn openrouter_account_scope_is_separate_and_errors_stay_redacted() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(5, Provider::Openrouter, true)]);
    let root = tmp.path().join("AgentMochi");
    let saved = account(5, Provider::Openrouter, true);
    save_secret(&root, &saved);
    let body = r#"{"error":{"message":"echo fictional-test-key needs management key"}}"#;
    let mock = Mock::ok(403, body);
    let confirm = |_: &Account| true;
    let error = run_balance(&root, &store, 5, true, &mock, &confirm).unwrap_err();
    assert!(matches!(
        error,
        BalanceCommandError::Query(BalanceError::Forbidden)
    ));
    let text = error.to_string();
    assert!(text.contains("权限不足"));
    assert!(!text.contains(SECRET));
    assert!(!text.contains("management key"));
    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "https://openrouter.ai/api/v1/credits");
    assert_eq!(calls[0].1, SECRET.as_bytes());
}

#[test]
fn openrouter_defaults_to_the_key_endpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let store = store_with(tmp.path(), vec![account(6, Provider::Openrouter, true)]);
    let root = tmp.path().join("AgentMochi");
    let saved = account(6, Provider::Openrouter, true);
    save_secret(&root, &saved);
    let body = r#"{"data":{"label":"fictional","limit":null,
        "limit_remaining":null,"limit_reset":null,"usage":3.5}}"#;
    let mock = Mock::ok(200, body);
    let confirm = |_: &Account| true;
    let output = run_balance(&root, &store, 6, false, &mock, &confirm).unwrap();
    let json = output.to_json().unwrap();
    assert!(json.contains(r#""scope": "key""#));
    assert!(json.contains(r#""kind": "key_limit""#));
    assert!(json.contains(r#""limit_state": "unlimited""#));
    assert!(json.contains(r#""limit": null"#));
    assert!(json.contains(r#""used": "3.5""#));
    assert!(!json.contains(SECRET));
    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "https://openrouter.ai/api/v1/key");
}

#[test]
fn notice_states_service_and_fixed_target() {
    let cases = [
        (
            Provider::Deepseek,
            Scope::Account,
            "DeepSeek",
            "https://api.deepseek.com/user/balance",
        ),
        (
            Provider::Kimi,
            Scope::Account,
            "Kimi",
            "https://api.moonshot.cn/v1/users/me/balance",
        ),
        (
            Provider::Openrouter,
            Scope::Key,
            "OpenRouter",
            "https://openrouter.ai/api/v1/key",
        ),
        (
            Provider::Openrouter,
            Scope::Account,
            "OpenRouter",
            "https://openrouter.ai/api/v1/credits",
        ),
    ];
    for (provider, scope, service, url) in cases {
        let notice = target_notice(&BalanceTarget::new(provider, scope));
        assert!(notice.contains(service), "{notice}");
        assert!(notice.contains(url), "{notice}");
    }
}

fn binary(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn binary_announces_target_then_denies_noninteractive_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    store_with(tmp.path(), vec![account(7, Provider::Deepseek, true)]);
    let out = binary(tmp.path(), &["balance", "7"]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("将查询 DeepSeek 的账户余额"));
    assert!(stderr.contains("https://api.deepseek.com/user/balance"));
    assert!(stderr.contains("已取消"));
    assert!(!tmp.path().join("AgentMochi").join("credentials").exists());
}

#[test]
fn binary_rejects_disabled_account_and_account_flag() {
    let tmp = tempfile::tempdir().unwrap();
    store_with(
        tmp.path(),
        vec![
            account(8, Provider::Deepseek, false),
            account(9, Provider::Deepseek, true),
        ],
    );
    let disabled = binary(tmp.path(), &["balance", "8"]);
    assert!(!disabled.status.success());
    let stderr = String::from_utf8(disabled.stderr).unwrap();
    assert!(stderr.contains("未启用"));
    assert!(!stderr.contains("将查询"));

    let flag = binary(tmp.path(), &["balance", "9", "--account"]);
    assert!(!flag.status.success());
    let stderr = String::from_utf8(flag.stderr).unwrap();
    assert!(stderr.contains("--account"));
    assert!(!stderr.contains("将查询"));

    let usage = binary(tmp.path(), &["balance", "9", "--wrong"]);
    assert!(!usage.status.success());
    assert!(
        String::from_utf8(usage.stderr)
            .unwrap()
            .contains("用法：agentmochi balance")
    );
}
