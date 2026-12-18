//! 并发合并与 429 持久等待的离线回归：模拟传输与临时目录，不联网。

use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{
    cache,
    codex::{CodexConnection, CodexConnectionFactory, CodexError},
    refresh::{RefreshExit, run_refresh},
    report::Report,
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        Barrier, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const SECRET: &str = "fictional-test-key";
const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;
const KIMI_OK_2: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":25,"voucher_balance":25,"cash_balance":0}}"#;

type Reply = Result<TransportResponse, TransportError>;

struct Mock {
    replies: Mutex<VecDeque<Reply>>,
    calls: Mutex<Vec<String>>,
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

    fn with_retry_after(self, index: usize, seconds: u64) -> Self {
        self.replies.lock().unwrap()[index]
            .as_mut()
            .unwrap()
            .retry_after_seconds = Some(seconds);
        self
    }

    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls.lock().unwrap().push(request.url().to_owned());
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

fn account(id: u64, provider: Provider) -> Account {
    Account {
        id,
        provider,
        alias: "示例".into(),
        enabled: true,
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

fn refresh(
    root: &Path,
    store: &ConfigStore,
    mock: &Mock,
    id: u64,
    now: &dyn Fn() -> i64,
) -> agentmochi_cli::refresh::RefreshOutcome {
    let confirm = |_: &Account| true;
    let deny_codex = |_: &Account, _: &Path| false;
    run_refresh(
        root,
        store,
        Some(id),
        None,
        mock,
        &confirm,
        &deny_codex,
        &NoopFactory,
        now,
    )
    .unwrap()
}

fn report_value(report: &Report) -> Value {
    serde_json::from_str(&report.to_json().unwrap()).unwrap()
}

fn snapshot_path(root: &Path, id: u64) -> PathBuf {
    root.join("snapshots")
        .join(cache::provider_segment(Provider::Kimi))
        .join(format!("{id}.json"))
}

#[test]
fn six_concurrent_refreshes_share_one_request_and_result() {
    let tmp = tempfile::tempdir().unwrap();
    let a = account(4, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![a.clone()]);
    save_secret(&root, &a);
    let mock =
        Mock::new([(200, KIMI_OK); 8]).with_hook(|| std::thread::sleep(Duration::from_millis(280)));
    let barrier = Barrier::new(6);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                barrier.wait();
                let outcome = refresh(&root, &store, &mock, 4, &|| 1_800_000_000);
                if outcome.exit != RefreshExit::Success {
                    failed.store(true, Ordering::SeqCst);
                }
            });
        }
    });
    assert!(!failed.load(Ordering::SeqCst));
    assert_eq!(mock.calls(), 1);
}

#[test]
fn rate_limit_persists_per_account_across_manual_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let a = account(4, Provider::Kimi);
    let b = account(5, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![a.clone(), b.clone()]);
    save_secret(&root, &a);
    save_secret(&root, &b);
    let mock = Mock::new([
        (200, KIMI_OK),
        (429, "SECRET_LIMIT_91"),
        (200, KIMI_OK_2),
        (200, KIMI_OK),
    ])
    .with_retry_after(1, 600);
    assert_eq!(
        refresh(&root, &store, &mock, 4, &|| 1_800_000_000).exit,
        RefreshExit::Success
    );
    assert_eq!(
        refresh(&root, &store, &mock, 4, &|| 1_800_000_180).exit,
        RefreshExit::AllFailed
    );
    assert_eq!(
        refresh(&root, &store, &mock, 5, &|| 1_800_000_181).exit,
        RefreshExit::Success
    );
    let blocked = refresh(&root, &store, &mock, 4, &|| 1_800_000_779);
    assert_eq!(blocked.exit, RefreshExit::AllFailed);
    assert_eq!(mock.calls(), 3);
    let value = report_value(&blocked.report);
    assert_eq!(value["accounts"][0]["stale"], true);
    assert_eq!(value["accounts"][0]["metrics"][0]["available"], "10");
    assert_eq!(
        refresh(&root, &store, &mock, 4, &|| 1_800_000_780).exit,
        RefreshExit::Success
    );
    assert_eq!(mock.calls(), 4);
    let raw = fs::read_to_string(snapshot_path(&root, 4)).unwrap();
    assert!(!raw.contains(SECRET));
    assert!(!raw.contains("SECRET_LIMIT_91"));
}
