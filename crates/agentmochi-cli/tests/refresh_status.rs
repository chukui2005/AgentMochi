//! refresh/status 的离线测试：模拟传输与临时目录，不联网、不使用真实密钥。

use agentmochi_adapters::{
    BalanceAmount, BalanceMetric, Currency, GlmKind, GlmLimit, Transport, TransportError,
    TransportRequest, TransportResponse,
};
use agentmochi_cli::{
    cache::{self, Snapshot, SnapshotStatus},
    codex::{CodexConnection, CodexConnectionFactory, CodexError},
    refresh::{RefreshExit, run_refresh},
    report::{Report, SafeMetric},
    status::run_status,
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

const SECRET: &str = "fictional-test-key";
const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;
const KIMI_OK_2: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":25,"voucher_balance":25,"cash_balance":0}}"#;
const GLM_URL: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";
const GLM_MULTI: &str = r#"{
    "code": 200,
    "success": true,
    "data": {
        "limits": [
            {"type": "TOKENS_LIMIT", "percentage": 30, "unit": 3,
             "number": 5, "nextResetTime": 1800000000000},
            {"type": "TOKENS_LIMIT", "percentage": 70, "unit": 3,
             "number": 1, "nextResetTime": 1800003600000},
            {"type": "TIME_LIMIT", "currentValue": 2, "usage": 100, "percentage": 2}
        ]
    }
}"#;

type Reply = Result<TransportResponse, TransportError>;

struct Mock {
    replies: Mutex<VecDeque<Reply>>,
    calls: Mutex<Vec<(String, Vec<u8>, bool)>>,
    on_get: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(
                replies
                    .into_iter()
                    .map(|(status, body)| {
                        Ok(TransportResponse {
                            status,
                            retry_after_seconds: None,
                            body: body.to_owned(),
                        })
                    })
                    .collect(),
            ),
            calls: Mutex::new(Vec::new()),
            on_get: None,
        }
    }

    fn with_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_get = Some(Box::new(hook));
        self
    }

    fn push(&self, status: u16, body: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(Ok(TransportResponse {
                status,
                retry_after_seconds: None,
                body: body.to_owned(),
            }));
    }

    fn calls(&self) -> Vec<(String, Vec<u8>, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls.lock().unwrap().push((
            request.url().to_owned(),
            request.bearer().to_vec(),
            request.raw_authorization(),
        ));
        if let Some(hook) = &self.on_get {
            hook();
        }
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(TransportError::Network))
    }
}

struct NoopFactory;

impl CodexConnectionFactory for NoopFactory {
    fn connect(&self, _exe: &Path) -> Result<Box<dyn CodexConnection>, CodexError> {
        Err(CodexError::SpawnFailed)
    }
}

fn account(id: u64, provider: Provider, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: "示例".into(),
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

fn save_secret(root: &Path, account: &Account) {
    AuthorizedCredential::request(root, account, |_| true)
        .unwrap()
        .save(|| Ok(SECRET.into()))
        .unwrap();
}

fn snapshot_path(root: &Path, provider: Provider, id: u64) -> PathBuf {
    root.join("snapshots")
        .join(cache::provider_segment(provider))
        .join(format!("{id}.json"))
}

fn write_snapshot_json(root: &Path, provider: Provider, id: u64, json: &str) {
    let path = snapshot_path(root, provider, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, json).unwrap();
}

fn refresh_with(
    root: &Path,
    store: &ConfigStore,
    mock: &Mock,
    target: Option<u64>,
    confirm: &dyn Fn(&Account) -> bool,
    now: &dyn Fn() -> i64,
) -> agentmochi_cli::refresh::RefreshOutcome {
    let confirm_codex = |_: &Account, _: &Path| false;
    let factory = NoopFactory;
    run_refresh(
        root,
        store,
        target,
        None,
        mock,
        confirm,
        &confirm_codex,
        &factory,
        now,
    )
    .unwrap()
}

fn refresh_all(
    root: &Path,
    store: &ConfigStore,
    mock: &Mock,
    target: Option<u64>,
    now: &dyn Fn() -> i64,
) -> agentmochi_cli::refresh::RefreshOutcome {
    let confirm = |_: &Account| true;
    refresh_with(root, store, mock, target, &confirm, now)
}

fn report_value(report: &Report) -> Value {
    serde_json::from_str(&report.to_json().unwrap()).unwrap()
}

fn kimi_metric(available: &str) -> SafeMetric {
    SafeMetric::Balance(BalanceMetric::Balance(BalanceAmount {
        currency: Currency::Cny,
        available: Some(available.parse().unwrap()),
        granted: None,
        topped_up: None,
        usable: None,
        cash: None,
        voucher: None,
    }))
}

fn glm_metric(percentage: &str) -> SafeMetric {
    SafeMetric::Glm(GlmLimit {
        kind: GlmKind::TokensLimit,
        percentage: Some(percentage.parse().unwrap()),
        unit: Some(3),
        number: Some(5),
        reset_at_unix: Some(1_800_000_000),
        current_value: None,
        total: None,
    })
}

#[test]
fn glm_refresh_keeps_multiple_cycles_and_status_reads_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let glm = account(10, Provider::Glm, true);
    let (store, root) = store_with(tmp.path(), vec![glm.clone()]);
    save_secret(&root, &glm);
    let mock = Mock::new([(200, GLM_MULTI)]);
    let now = Cell::new(1_000i64);
    let outcome = refresh_all(&root, &store, &mock, Some(10), &|| now.get());
    assert_eq!(outcome.exit, RefreshExit::Success);

    let value = report_value(&outcome.report);
    let entry = &value["accounts"][0];
    assert_eq!(entry["account_id"], 10);
    assert_eq!(entry["alias"], "示例");
    assert_eq!(entry["provider"], "glm");
    assert_eq!(entry["status"], "ok");
    assert_eq!(entry["stale"], false);
    assert_eq!(entry["last_success_unix"], 1_000);
    let metrics = entry["metrics"].as_array().unwrap();
    assert_eq!(metrics.len(), 3);
    assert_eq!(metrics[0]["kind"], "tokens_limit");
    assert_eq!(metrics[0]["percentage"], "30");
    assert_eq!(metrics[0]["unit"], 3);
    assert_eq!(metrics[0]["number"], 5);
    assert_eq!(metrics[0]["reset_at_unix"], 1_800_000_000);
    assert_eq!(metrics[0]["current_value"], Value::Null);
    assert_eq!(metrics[0]["total"], Value::Null);
    assert_eq!(metrics[1]["kind"], "tokens_limit");
    assert_eq!(metrics[1]["percentage"], "70");
    assert_eq!(metrics[1]["number"], 1);
    assert_eq!(metrics[1]["reset_at_unix"], 1_800_003_600);
    assert_eq!(metrics[2]["kind"], "time_limit");
    assert_eq!(metrics[2]["percentage"], "2");
    assert_eq!(metrics[2]["current_value"], 2);
    assert_eq!(metrics[2]["total"], 100);

    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, GLM_URL);
    assert_eq!(calls[0].1, SECRET.as_bytes());
    assert!(calls[0].2);

    let raw = fs::read_to_string(snapshot_path(&root, Provider::Glm, 10)).unwrap();
    assert!(!raw.contains(SECRET));
    assert!(!raw.contains("alias"));
    assert!(!raw.contains("remaining"));
    assert!(!raw.contains("cash"));
    let text = outcome.report.to_json().unwrap();
    assert!(!text.contains(SECRET));
    assert!(!text.contains("remaining"));
    assert!(!text.contains("cash"));

    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let status_value = report_value(&status);
    assert_eq!(status_value["accounts"][0]["status"], "ok");
    assert_eq!(status_value["accounts"][0]["stale"], false);
    assert_eq!(
        status_value["accounts"][0]["metrics"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        status_value["accounts"][0]["metrics"][1]["percentage"],
        "70"
    );

    now.set(1_000 + 361);
    let stale = run_status(&root, &store, &|| now.get()).unwrap();
    let stale_value = report_value(&stale);
    assert_eq!(stale_value["accounts"][0]["status"], "ok");
    assert_eq!(stale_value["accounts"][0]["stale"], true);
    assert_eq!(stale_value["accounts"][0]["last_success_unix"], 1_000);
}

#[test]
fn success_failure_needs_auth_status_and_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(20, Provider::Kimi, true);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([(200, KIMI_OK)]);
    let now = Cell::new(1_000i64);

    let first = refresh_all(&root, &store, &mock, Some(20), &|| now.get());
    assert_eq!(first.exit, RefreshExit::Success);
    let first_value = report_value(&first.report);
    assert_eq!(first_value["accounts"][0]["status"], "ok");
    assert_eq!(first_value["accounts"][0]["metrics"][0]["available"], "10");

    // 失败：保留旧成功值与时间，记录 error 状态，status 持续显示失败与 stale。
    now.set(1_060);
    mock.push(500, r#"{"error":"echo fictional-test-key"}"#);
    let failed = refresh_all(&root, &store, &mock, Some(20), &|| now.get());
    assert_eq!(failed.exit, RefreshExit::AllFailed);
    let failed_value = report_value(&failed.report);
    assert_eq!(failed_value["accounts"][0]["status"], "error");
    assert_eq!(failed_value["accounts"][0]["stale"], true);
    assert_eq!(failed_value["accounts"][0]["last_success_unix"], 1_000);
    assert_eq!(failed_value["accounts"][0]["metrics"][0]["available"], "10");
    assert!(!failed.report.to_json().unwrap().contains(SECRET));
    assert!(!failed.report.to_json().unwrap().contains("echo"));
    let stored: Value = serde_json::from_str(
        &fs::read_to_string(snapshot_path(&root, Provider::Kimi, 20)).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["status"], "error");
    assert_eq!(stored["last_success_unix"], 1_000);
    assert_eq!(stored["last_attempt_unix"], 1_060);
    assert_eq!(stored["metrics"][0]["available"], "10");

    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let status_value = report_value(&status);
    assert_eq!(status_value["accounts"][0]["status"], "error");
    assert_eq!(status_value["accounts"][0]["stale"], true);
    assert_eq!(status_value["accounts"][0]["last_success_unix"], 1_000);
    assert_eq!(status_value["accounts"][0]["metrics"][0]["available"], "10");

    // 401 映射为 needs_auth，仍保留旧成功值与时间。
    now.set(1_120);
    mock.push(401, r#"{"error":"unauthorized fictional-test-key"}"#);
    let unauthorized = refresh_all(&root, &store, &mock, Some(20), &|| now.get());
    assert_eq!(unauthorized.exit, RefreshExit::AllFailed);
    let unauthorized_value = report_value(&unauthorized.report);
    assert_eq!(unauthorized_value["accounts"][0]["status"], "needs_auth");
    assert_eq!(unauthorized_value["accounts"][0]["stale"], true);
    assert_eq!(
        unauthorized_value["accounts"][0]["last_success_unix"],
        1_000
    );
    assert_eq!(
        unauthorized_value["accounts"][0]["metrics"][0]["available"],
        "10"
    );
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let status_value = report_value(&status);
    assert_eq!(status_value["accounts"][0]["status"], "needs_auth");
    assert_eq!(status_value["accounts"][0]["stale"], true);

    // 恢复：成功刷新覆盖失败状态与新值。
    now.set(1_180);
    mock.push(200, KIMI_OK_2);
    let recovered = refresh_all(&root, &store, &mock, Some(20), &|| now.get());
    assert_eq!(recovered.exit, RefreshExit::Success);
    let recovered_value = report_value(&recovered.report);
    assert_eq!(recovered_value["accounts"][0]["status"], "ok");
    assert_eq!(recovered_value["accounts"][0]["stale"], false);
    assert_eq!(recovered_value["accounts"][0]["last_success_unix"], 1_180);
    assert_eq!(
        recovered_value["accounts"][0]["metrics"][0]["available"],
        "25"
    );
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let status_value = report_value(&status);
    assert_eq!(status_value["accounts"][0]["status"], "ok");
    assert_eq!(status_value["accounts"][0]["stale"], false);
    assert_eq!(status_value["accounts"][0]["last_success_unix"], 1_180);
    assert_eq!(status_value["accounts"][0]["metrics"][0]["available"], "25");
}

#[test]
fn cancellation_never_writes_and_preserves_old_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(30, Provider::Kimi, true);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([(200, KIMI_OK)]);
    let now = Cell::new(1_000i64);
    let first = refresh_all(&root, &store, &mock, Some(30), &|| now.get());
    assert_eq!(first.exit, RefreshExit::Success);
    let before = fs::read(snapshot_path(&root, Provider::Kimi, 30)).unwrap();

    let cancelled_mock = Mock::new([(200, KIMI_OK_2)]);
    now.set(1_100);
    let deny = |_: &Account| false;
    let cancelled = refresh_with(&root, &store, &cancelled_mock, Some(30), &deny, &|| {
        now.get()
    });
    assert_eq!(cancelled.exit, RefreshExit::AllFailed);
    assert!(cancelled_mock.calls().is_empty());
    let value = report_value(&cancelled.report);
    assert_eq!(value["accounts"][0]["status"], "cancelled");
    assert_eq!(value["accounts"][0]["stale"], true);
    assert_eq!(value["accounts"][0]["last_success_unix"], 1_000);
    assert_eq!(value["accounts"][0]["metrics"][0]["available"], "10");
    assert_eq!(
        fs::read(snapshot_path(&root, Provider::Kimi, 30)).unwrap(),
        before
    );

    // 无旧快照且无凭据文件：取消证明未解密也未创建快照目录。
    let tmp2 = tempfile::tempdir().unwrap();
    let fresh = account(31, Provider::Deepseek, true);
    let (store2, root2) = store_with(tmp2.path(), vec![fresh]);
    let mock2 = Mock::new([(200, "{}")]);
    let deny = |_: &Account| false;
    let cancelled = refresh_with(&root2, &store2, &mock2, Some(31), &deny, &|| now.get());
    assert_eq!(cancelled.exit, RefreshExit::AllFailed);
    assert!(mock2.calls().is_empty());
    assert!(!root2.join("snapshots").exists());
    assert!(!root2.join("credentials").exists());
    let value = report_value(&cancelled.report);
    assert_eq!(value["accounts"][0]["status"], "cancelled");
    assert_eq!(value["accounts"][0]["last_success_unix"], Value::Null);
}

#[test]
fn config_change_before_request_blocks_sending() {
    let tmp = tempfile::tempdir().unwrap();
    let account = account(40, Provider::Openrouter, true);
    let (store, root) = store_with(tmp.path(), vec![account]);
    let mock = Mock::new([(200, r#"{"data":{"usage":1}}"#)]);
    let store_ref = &store;
    let confirm = |_: &Account| {
        store_ref
            .update(|config| config.accounts[0].alias = "已改名".into())
            .unwrap();
        true
    };
    let now = Cell::new(1_000i64);
    let outcome = refresh_with(&root, &store, &mock, Some(40), &confirm, &|| now.get());
    assert_eq!(outcome.exit, RefreshExit::AllFailed);
    assert!(mock.calls().is_empty());
    assert!(!snapshot_path(&root, Provider::Openrouter, 40).exists());
    let value = report_value(&outcome.report);
    assert_eq!(value["accounts"][0]["status"], "error");
}

#[test]
fn config_change_during_request_discards_late_result() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(41, Provider::Kimi, true);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let hook_root = root.clone();
    let mock = Mock::new([(200, KIMI_OK)]).with_hook(move || {
        let store = ConfigStore::new(&hook_root);
        store
            .update(|config| config.accounts[0].enabled = false)
            .unwrap();
    });
    let now = Cell::new(1_000i64);
    let outcome = refresh_all(&root, &store, &mock, Some(41), &|| now.get());
    assert_eq!(outcome.exit, RefreshExit::AllFailed);
    assert_eq!(mock.calls().len(), 1);
    assert!(!snapshot_path(&root, Provider::Kimi, 41).exists());
    let value = report_value(&outcome.report);
    assert_eq!(value["accounts"][0]["status"], "error");
    assert_eq!(value["accounts"][0]["stale"], true);
}

#[test]
fn account_lock_serializes_config_check_request_and_write() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(50, Provider::Kimi, true);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([(200, KIMI_OK)]);
    let now = AtomicI64::new(1_000);
    let confirmed = Arc::new(AtomicBool::new(false));
    let main_confirmed = Arc::clone(&confirmed);
    let guard = cache::lock_account(&root, Provider::Kimi, 50).unwrap();
    let outcome = std::thread::scope(|scope| {
        let root_ref = &root;
        let store_ref = &store;
        let mock_ref = &mock;
        let now_ref = &now;
        let handle = scope.spawn(move || {
            let confirm = |_: &Account| {
                confirmed.store(true, Ordering::SeqCst);
                true
            };
            let now_fn = || now_ref.load(Ordering::SeqCst);
            refresh_with(root_ref, store_ref, mock_ref, Some(50), &confirm, &now_fn)
        });
        while !main_confirmed.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(mock.calls().is_empty());
        assert!(!snapshot_path(&root, Provider::Kimi, 50).exists());
        drop(guard);
        handle.join().unwrap()
    });
    assert_eq!(outcome.exit, RefreshExit::Success);
    assert_eq!(mock.calls().len(), 1);
    assert!(snapshot_path(&root, Provider::Kimi, 50).exists());
}

#[test]
fn cache_read_rejects_empty_success_cross_service_and_abnormal_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let cases: Vec<(Provider, &str)> = vec![
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[]}"#,
        ),
        (
            Provider::Openrouter,
            r#"{"schema_version":1,"provider":"openrouter","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
        ),
        (
            Provider::Openrouter,
            r#"{"schema_version":1,"provider":"openrouter","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"credits","currency":"USD","total":"75","used":"4.2","remaining":"70.8"}]}"#,
        ),
        (
            Provider::Openrouter,
            r#"{"schema_version":1,"provider":"openrouter","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"key_limit","currency":"CNY","limit_state":"limited","limit":"10","remaining":"10","used":"0","reset":"monthly"}]}"#,
        ),
        (
            Provider::Openrouter,
            r#"{"schema_version":1,"provider":"openrouter","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"10","used":"0","reset":"see https://evil.example"}]}"#,
        ),
        (
            Provider::Deepseek,
            r#"{"schema_version":1,"provider":"deepseek","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"10","used":"0"}]}"#,
        ),
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"tokens_limit","percentage":"30","unit":3,"number":5,"reset_at_unix":1800000000,"current_value":null,"total":null}]}"#,
        ),
        (
            Provider::Glm,
            r#"{"schema_version":1,"provider":"glm","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"tokens_limit","percentage":"150","unit":3,"number":5,"reset_at_unix":1800000000,"current_value":null,"total":null}]}"#,
        ),
        (
            Provider::Glm,
            r#"{"schema_version":1,"provider":"glm","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"tokens_limit","percentage":"30","unit":3,"number":5,"reset_at_unix":1800000000,"current_value":2,"total":null}]}"#,
        ),
        (
            Provider::Glm,
            r#"{"schema_version":1,"provider":"glm","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"tokens_limit","percentage":null,"unit":3,"number":5,"reset_at_unix":1800000000,"current_value":null,"total":null}]}"#,
        ),
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"glm","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
        ),
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"error","last_success_unix":null,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
        ),
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"error","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[]}"#,
        ),
        (
            Provider::Kimi,
            r#"{"schema_version":1,"provider":"kimi","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"alias":"secret","metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
        ),
    ];
    for (index, (provider, json)) in cases.iter().enumerate() {
        write_snapshot_json(&root, *provider, 1, json);
        assert!(
            cache::read_snapshot(&root, *provider, 1).is_none(),
            "case {index}"
        );
    }

    // 超过上限的指标数量必须整份拒绝，不截断。
    let mut many = Vec::new();
    for _ in 0..33 {
        many.push(r#"{"kind":"balance","currency":"CNY","available":"1"}"#.to_owned());
    }
    let json = format!(
        r#"{{"schema_version":1,"provider":"kimi","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{}]}}"#,
        many.join(",")
    );
    write_snapshot_json(&root, Provider::Kimi, 1, &json);
    assert!(cache::read_snapshot(&root, Provider::Kimi, 1).is_none());
}

#[test]
fn cache_accepts_matching_sources_and_failure_with_old_values() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    // OpenRouter 默认只允许 USD KeyLimit，reset 复用 parse.rs 白名单。
    write_snapshot_json(
        &root,
        Provider::Openrouter,
        1,
        r#"{"schema_version":1,"provider":"openrouter","account_id":1,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"10","remaining":"10","used":"0","reset":"monthly"}]}"#,
    );
    let snapshot = cache::read_snapshot(&root, Provider::Openrouter, 1).unwrap();
    assert_eq!(snapshot.status, SnapshotStatus::Ok);
    assert_eq!(snapshot.metrics.len(), 1);

    // DeepSeek/Kimi 仅 Balance。
    write_snapshot_json(
        &root,
        Provider::Kimi,
        2,
        r#"{"schema_version":1,"provider":"kimi","account_id":2,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
    );
    assert!(cache::read_snapshot(&root, Provider::Kimi, 2).is_some());
    write_snapshot_json(
        &root,
        Provider::Deepseek,
        3,
        r#"{"schema_version":1,"provider":"deepseek","account_id":3,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"USD","available":"4.20"}]}"#,
    );
    assert!(cache::read_snapshot(&root, Provider::Deepseek, 3).is_some());

    // 失败状态保留旧成功时间与指标。
    write_snapshot_json(
        &root,
        Provider::Kimi,
        4,
        r#"{"schema_version":1,"provider":"kimi","account_id":4,"status":"error","last_success_unix":1000,"last_attempt_unix":1060,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
    );
    let snapshot = cache::read_snapshot(&root, Provider::Kimi, 4).unwrap();
    assert_eq!(snapshot.status, SnapshotStatus::Error);
    assert_eq!(snapshot.last_success_unix, Some(1_000));
    assert_eq!(snapshot.last_attempt_unix, 1_060);

    // status 对失败快照显示失败与 stale，而不是把旧值当新。
    let tmp2 = tempfile::tempdir().unwrap();
    let (store, root2) = store_with(tmp2.path(), vec![account(4, Provider::Kimi, true)]);
    write_snapshot_json(
        &root2,
        Provider::Kimi,
        4,
        r#"{"schema_version":1,"provider":"kimi","account_id":4,"status":"error","last_success_unix":1000,"last_attempt_unix":1060,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
    );
    let now = Cell::new(1_000i64);
    let status = run_status(&root2, &store, &|| now.get()).unwrap();
    let value = report_value(&status);
    assert_eq!(value["accounts"][0]["status"], "error");
    assert_eq!(value["accounts"][0]["stale"], true);
    assert_eq!(value["accounts"][0]["last_success_unix"], 1_000);
}

#[test]
fn cache_write_rejects_invalid_snapshots_without_truncation() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = store_with(tmp.path(), vec![account(1, Provider::Kimi, true)]);
    let config = store.load().unwrap();
    let invalid = [
        Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(1_000),
            last_attempt_unix: 1_000,
            metrics: Vec::new(),
        },
        Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(1_000),
            last_attempt_unix: 1_000,
            metrics: vec![glm_metric("30")],
        },
        Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(1_000),
            last_attempt_unix: 1_000,
            metrics: vec![kimi_metric("1"); 33],
        },
        Snapshot {
            status: SnapshotStatus::Error,
            last_success_unix: None,
            last_attempt_unix: 1_000,
            metrics: vec![kimi_metric("1")],
        },
    ];
    for snapshot in invalid {
        assert!(
            cache::write_snapshot_locked(&store, &root, &config, Provider::Kimi, 1, snapshot)
                .is_err()
        );
        assert!(!snapshot_path(&root, Provider::Kimi, 1).exists());
    }
}

#[test]
fn refresh_defaults_to_enabled_accounts_and_marks_unsupported_explicitly() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi, true);
    let (store, root) = store_with(
        tmp.path(),
        vec![
            kimi.clone(),
            account(2, Provider::ClaudeCode, false),
            account(3, Provider::Cursor, true),
            account(4, Provider::Deepseek, true),
        ],
    );
    save_secret(&root, &kimi);
    save_secret(&root, &account(4, Provider::Deepseek, true));
    let mock = Mock::new([(200, KIMI_OK), (500, "{}")]);
    let now = Cell::new(1_000i64);
    let outcome = refresh_all(&root, &store, &mock, None, &|| now.get());
    assert_eq!(outcome.exit, RefreshExit::Partial);
    let value = report_value(&outcome.report);
    let accounts = value["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 3);
    assert_eq!(accounts[0]["account_id"], 1);
    assert_eq!(accounts[0]["status"], "ok");
    assert_eq!(accounts[1]["account_id"], 3);
    assert_eq!(accounts[1]["status"], "unsupported");
    assert_eq!(accounts[2]["account_id"], 4);
    assert_eq!(accounts[2]["status"], "error");
    assert_eq!(accounts[2]["stale"], true);
    assert_eq!(accounts[2]["last_success_unix"], Value::Null);

    let fresh_mock = Mock::new([]);
    let disabled = refresh_all(&root, &store, &fresh_mock, Some(2), &|| now.get());
    assert_eq!(disabled.exit, RefreshExit::AllFailed);
    assert!(fresh_mock.calls().is_empty());
    assert_eq!(
        report_value(&disabled.report)["accounts"][0]["status"],
        "disabled"
    );
    let unsupported = refresh_all(&root, &store, &fresh_mock, Some(3), &|| now.get());
    assert_eq!(unsupported.exit, RefreshExit::AllFailed);
    assert!(fresh_mock.calls().is_empty());
    assert_eq!(
        report_value(&unsupported.report)["accounts"][0]["status"],
        "unsupported"
    );
}

struct ScriptFactory {
    lines: Rc<RefCell<VecDeque<String>>>,
    connects: Rc<Cell<usize>>,
}

struct ScriptConnection {
    lines: Rc<RefCell<VecDeque<String>>>,
}

impl CodexConnectionFactory for ScriptFactory {
    fn connect(&self, _exe: &Path) -> Result<Box<dyn CodexConnection>, CodexError> {
        self.connects.set(self.connects.get() + 1);
        Ok(Box::new(ScriptConnection {
            lines: Rc::clone(&self.lines),
        }))
    }
}

impl CodexConnection for ScriptConnection {
    fn send(&mut self, _line: &str) -> Result<(), CodexError> {
        Ok(())
    }

    fn recv(&mut self, _timeout: Duration) -> Result<String, CodexError> {
        self.lines
            .borrow_mut()
            .pop_front()
            .ok_or(CodexError::Closed)
    }

    fn shutdown(&mut self) {}
}

fn codex_lines() -> VecDeque<String> {
    [
        r#"{"jsonrpc":"2.0","id":1,"result":{"userAgent":"fictional"}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"account":{"type":"chatgpt"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":63,"windowDurationMins":300,"resetsAt":4000003600},"credits":{"hasCredits":true,"unlimited":false,"balance":"12.5"}}}}"#,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[test]
fn codex_refresh_requires_path_confirmation_and_never_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let codex = account(60, Provider::Codex, true);
    let (store, root) = store_with(tmp.path(), vec![codex]);
    let exe = tmp.path().join("codex.exe");
    fs::write(&exe, b"fictional-not-executed").unwrap();
    let exe_text = exe.to_str().unwrap();
    let now = Cell::new(1_000i64);
    let mock = Mock::new([]);
    let factory = ScriptFactory {
        lines: Rc::new(RefCell::new(codex_lines())),
        connects: Rc::new(Cell::new(0)),
    };
    let deny = |_: &Account, _: &Path| false;
    let no_confirm = |_: &Account| true;
    let missing = run_refresh(
        &root,
        &store,
        Some(60),
        None,
        &mock,
        &no_confirm,
        &deny,
        &factory,
        &|| now.get(),
    )
    .unwrap();
    assert_eq!(missing.exit, RefreshExit::AllFailed);
    assert_eq!(factory.connects.get(), 0);
    assert_eq!(
        report_value(&missing.report)["accounts"][0]["status"],
        "error"
    );

    let cancelled = run_refresh(
        &root,
        &store,
        Some(60),
        Some(exe_text),
        &mock,
        &no_confirm,
        &deny,
        &factory,
        &|| now.get(),
    )
    .unwrap();
    assert_eq!(cancelled.exit, RefreshExit::AllFailed);
    assert_eq!(factory.connects.get(), 0);
    assert_eq!(
        report_value(&cancelled.report)["accounts"][0]["status"],
        "cancelled"
    );

    let allow = |_: &Account, _: &Path| true;
    let success = run_refresh(
        &root,
        &store,
        Some(60),
        Some(exe_text),
        &mock,
        &no_confirm,
        &allow,
        &factory,
        &|| now.get(),
    )
    .unwrap();
    assert_eq!(success.exit, RefreshExit::Success);
    assert_eq!(factory.connects.get(), 1);
    let value = report_value(&success.report);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], false);
    let metrics = value["accounts"][0]["metrics"].as_array().unwrap();
    assert!(metrics.iter().any(|metric| metric["kind"] == "quota"));
    assert!(
        metrics
            .iter()
            .any(|metric| metric["kind"] == "codex_credits")
    );
    assert!(!root.join("snapshots").exists());
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let status_value = report_value(&status);
    assert_eq!(status_value["accounts"][0]["status"], "waiting");
    assert_eq!(
        status_value["accounts"][0]["last_success_unix"],
        Value::Null
    );
    assert!(
        status_value["accounts"][0]["metrics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn status_reads_claude_in_real_time_and_never_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(70, Provider::ClaudeCode, true);
    let (store, root) = store_with(
        tmp.path(),
        vec![
            claude.clone(),
            account(71, Provider::Kimi, true),
            account(72, Provider::Codex, true),
            account(73, Provider::Cursor, true),
            account(74, Provider::Kimi, false),
        ],
    );
    let sample = r#"{"rate_limits":{"five_hour":{"used_percentage":63,"resets_at":4000003600},"seven_day":{"used_percentage":88,"resets_at":4000600000}}}"#;
    let mut input = sample.as_bytes();
    let observed = 1_000i64;
    assert!(agentmochi_cli::claude::bridge_sample(
        &root, &store, 70, &mut input, observed
    ));
    let sample_path = root.join("quota").join("claude").join("70.json");
    let before = fs::read(&sample_path).ok();
    let now = Cell::new(observed);
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = report_value(&status);
    let accounts = value["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 5);
    assert_eq!(accounts[0]["account_id"], 70);
    assert_eq!(accounts[0]["status"], "ok");
    assert_eq!(accounts[0]["stale"], false);
    assert_eq!(accounts[0]["last_success_unix"], observed);
    assert_eq!(accounts[0]["metrics"][0]["kind"], "quota");
    assert_eq!(accounts[0]["metrics"][0]["duration_minutes"], 300);
    assert_eq!(accounts[0]["metrics"][0]["used_percent"], "63");
    assert_eq!(accounts[0]["metrics"][0]["remaining_percent"], "37");
    assert_eq!(accounts[1]["status"], "waiting");
    assert_eq!(accounts[2]["status"], "waiting");
    assert_eq!(accounts[3]["status"], "unsupported");
    assert_eq!(accounts[4]["status"], "disabled");
    assert!(!root.join("snapshots").exists());
    assert_eq!(fs::read(&sample_path).ok(), before);

    // 新事件到达后 status 立即反映，而不是读取旧缓存。
    let updated = r#"{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":4000003600},"seven_day":{"used_percentage":20,"resets_at":4000600000}}}"#;
    let mut input = updated.as_bytes();
    assert!(agentmochi_cli::claude::bridge_sample(
        &root,
        &store,
        70,
        &mut input,
        observed + 30
    ));
    now.set(observed + 30);
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = report_value(&status);
    assert_eq!(value["accounts"][0]["last_success_unix"], observed + 30);
    assert_eq!(value["accounts"][0]["metrics"][0]["used_percent"], "10");
    assert_eq!(
        value["accounts"][0]["metrics"][0]["remaining_percent"],
        "90"
    );
}

#[test]
fn status_requires_no_credentials_and_keeps_stale_snapshot_until_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(80, Provider::Kimi, true);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    // 没有保存任何 DPAPI 凭据，status 也能读取已有快照。
    write_snapshot_json(
        &root,
        Provider::Kimi,
        80,
        r#"{"schema_version":1,"provider":"kimi","account_id":80,"status":"ok","last_success_unix":1000,"last_attempt_unix":1000,"metrics":[{"kind":"balance","currency":"CNY","available":"4.20"}]}"#,
    );
    let before = fs::read(snapshot_path(&root, Provider::Kimi, 80)).unwrap();
    let now = Cell::new(1_000i64);
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = report_value(&status);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], false);
    assert_eq!(value["accounts"][0]["metrics"][0]["available"], "4.20");
    assert!(!root.join("credentials").exists());
    assert_eq!(
        fs::read(snapshot_path(&root, Provider::Kimi, 80)).unwrap(),
        before
    );

    now.set(1_361);
    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = report_value(&status);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], true);
    assert_eq!(value["accounts"][0]["last_success_unix"], 1_000);
    assert_eq!(value["accounts"][0]["metrics"][0]["available"], "4.20");
}
