//! monitor 授权命令与撤销/重新授权代次的离线测试：临时目录、模拟传输，不联网。

use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{
    codex::{CodexConnection, CodexConnectionFactory, CodexError},
    coordination, monitor,
    query::{KeyQueryContext, QueryAuthorization, query_key_account},
    refresh::{RefreshExit, run_refresh},
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

const SECRET: &str = "fictional-test-key";
const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;

struct Mock {
    replies: Mutex<VecDeque<(u16, Option<u64>, &'static str)>>,
    calls: Mutex<usize>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, Option<u64>, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            calls: Mutex::new(0),
        }
    }

    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl Transport for Mock {
    fn get(&self, _request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        *self.calls.lock().unwrap() += 1;
        match self.replies.lock().unwrap().pop_front() {
            Some((status, retry_after_seconds, body)) => Ok(TransportResponse {
                status,
                retry_after_seconds,
                body: body.to_owned(),
            }),
            None => Err(TransportError::Network),
        }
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

fn enable_at(
    root: &Path,
    store: &ConfigStore,
    id: u64,
    now: i64,
) -> Result<String, monitor::MonitorError> {
    let confirm = |_: &Account, _: &str| true;
    monitor::enable(root, store, id, &confirm, &|| now)
}

fn manual_refresh(root: &Path, store: &ConfigStore, mock: &Mock, id: u64, now: i64) -> RefreshExit {
    let confirm = |_: &Account| true;
    let deny = |_: &Account, _: &Path| false;
    run_refresh(
        root,
        store,
        Some(id),
        None,
        mock,
        &confirm,
        &deny,
        &NoopFactory,
        &|| now,
    )
    .unwrap()
    .exit
}

#[test]
fn enable_requires_confirmation_and_refreshes_unique_generations() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi]);
    let deny = |_: &Account, _: &str| false;
    assert!(matches!(
        monitor::enable(&root, &store, 1, &deny, &|| 1_000),
        Err(monitor::MonitorError::Cancelled)
    ));
    assert!(!root.join("monitor").exists());
    assert!(!root.join("credentials").exists());

    let first = enable_at(&root, &store, 1, 1_000).unwrap();
    assert!(first.contains("已授权"));
    let gen1 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    assert!(gen1 > 0);
    let second = enable_at(&root, &store, 1, 1_000).unwrap();
    assert!(second.contains("代次"));
    let gen2 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    assert!(gen2 > gen1);
    let text = monitor::list(&root, &store, &|| 1_000).unwrap();
    assert!(text.contains(&format!("generation={gen2}")));
    assert!(text.contains("monitor=on"));
}

#[test]
fn noninteractive_enable_cancels_without_creating_monitor_data() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, root) = store_with(tmp.path(), vec![account(1, Provider::Kimi)]);
    let output = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", tmp.path())
        .args(["monitor", "enable", "1"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr).unwrap().contains("已取消"));
    assert!(!root.join("monitor").exists());
    assert!(!root.join("credentials").exists());
}

#[test]
fn disable_removes_all_old_provider_records_and_reopen_gets_new_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi]);
    enable_at(&root, &store, 1, 1_000).unwrap();
    let gen1 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    let mut entries = coordination::load_authorizations_strict(&root).unwrap();
    entries.push(coordination::Authorization {
        provider: Provider::Deepseek,
        account_id: 1,
        generation: 77,
    });
    coordination::save_authorizations(&root, &entries).unwrap();
    let message = monitor::disable(&root, &store, 1).unwrap();
    assert!(message.contains("已撤销"));
    assert!(coordination::load_authorizations(&root).is_empty());
    let message = enable_at(&root, &store, 1, 2_000).unwrap();
    assert!(message.contains("已授权"));
    let gen2 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    assert!(gen2 > gen1);
    assert!(gen2 > 77);
    // 旧代次在读取凭据与联网前被拒绝。
    let mock = Mock::new([(200, None, KIMI_OK)]);
    let config = store.load().unwrap();
    let outcome = query_key_account(KeyQueryContext {
        root: &root,
        store: &store,
        config: &config,
        account: &config.accounts[0],
        transport: &mock,
        authorization: QueryAuthorization::Background { generation: gen1 },
        now: &|| 2_000,
        arrived_ns: coordination::now_ns(),
    });
    assert_eq!(outcome.result.status, "error");
    assert_eq!(mock.calls(), 0);
    assert!(!root.join("snapshots").exists());
}

#[test]
fn disable_and_reenable_do_not_bypass_rate_limit_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    enable_at(&root, &store, 1, 1_000).unwrap();
    let gen1 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    let mock = Mock::new([(429, Some(600), "SECRET_LIMIT_91"), (200, None, KIMI_OK)]);
    assert_eq!(
        manual_refresh(&root, &store, &mock, 1, 1_000),
        RefreshExit::AllFailed
    );
    monitor::disable(&root, &store, 1).unwrap();
    let message = enable_at(&root, &store, 1, 1_100).unwrap();
    let gen2 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    assert!(gen2 > gen1);
    assert!(message.contains("限流等待"));
    assert_eq!(
        manual_refresh(&root, &store, &mock, 1, 1_599),
        RefreshExit::AllFailed
    );
    assert_eq!(mock.calls(), 1);
    assert_eq!(
        manual_refresh(&root, &store, &mock, 1, 1_600),
        RefreshExit::Success
    );
    assert_eq!(mock.calls(), 2);
}

#[test]
fn missing_monitor_data_is_read_only_and_unauthorized_accounts_are_not_queried() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = ConfigStore::new(&root);
    assert_eq!(
        monitor::list(&root, &store, &|| 1_000).unwrap(),
        "没有账号或监控授权"
    );
    assert!(
        monitor::disable(&root, &store, 1)
            .unwrap()
            .contains("无需撤销")
    );
    assert!(!root.exists());
}
