//! 后台调度真实路径的离线测试：模拟传输与注入时钟，不联网、不启动托盘。

use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{
    claude::bridge_sample,
    coordination,
    monitor::{
        self, MAX_CONCURRENT_ACCOUNTS, MonitorService, run_account_once, run_due_accounts,
        select_round_robin,
    },
    query::{KeyQueryContext, QueryAuthorization, query_key_account},
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
    scheduler::AttemptOutcome,
};
use agentmochi_windows::TrayBackground;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;

type Hook = Box<dyn Fn(&[u8]) + Send + Sync>;

struct Mock {
    replies: Mutex<VecDeque<(u16, Option<u64>, &'static str)>>,
    calls: Mutex<Vec<Vec<u8>>>,
    hook: Option<Hook>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, Option<u64>, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
            hook: None,
        }
    }

    fn with_hook(mut self, hook: impl Fn(&[u8]) + Send + Sync + 'static) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }

    fn push(&self, status: u16, body: &'static str) {
        self.replies.lock().unwrap().push_back((status, None, body));
    }

    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        let bearer = request.bearer().to_vec();
        self.calls.lock().unwrap().push(bearer.clone());
        if let Some(hook) = &self.hook {
            hook(&bearer);
        }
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

fn save_secret(root: &Path, account: &Account, secret: &str) {
    AuthorizedCredential::request(root, account, |_| true)
        .unwrap()
        .save(|| Ok(secret.to_owned()))
        .unwrap();
}

fn enable_at(root: &Path, store: &ConfigStore, id: u64, now: i64) {
    let confirm = |_: &Account, _: &str| true;
    monitor::enable(root, store, id, &confirm, &|| now).unwrap();
}

fn tick(mock: &Mock, root: &Path, now: &(dyn Fn() -> i64 + Sync)) -> Vec<(u64, String)> {
    run_due_accounts(root, now, mock, MAX_CONCURRENT_ACCOUNTS)
        .into_iter()
        .map(|result| (result.account_id, result.status))
        .collect()
}

#[test]
fn empty_root_and_unauthorized_accounts_create_no_data_or_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = Mock::new([]);
    assert!(tick(&mock, tmp.path(), &|| 1_000).is_empty());
    assert!(!tmp.path().join("AgentMochi").exists());

    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi]);
    assert!(tick(&mock, &root, &|| 1_000).is_empty());
    assert_eq!(mock.calls(), 0);
    assert!(!root.join("monitor").exists());
    assert!(!root.join("snapshots").exists());
    assert!(!root.join("credentials").exists());
    let _ = store;
}

fn clock() -> (Arc<std::sync::atomic::AtomicI64>, impl Fn() -> i64 + Sync) {
    let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000));
    let reader = {
        let now = Arc::clone(&now);
        move || now.load(Ordering::SeqCst)
    };
    (now, reader)
}

#[test]
fn background_success_respects_interval_and_config_change() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let mock = Mock::new([
        (200, None, KIMI_OK),
        (200, None, KIMI_OK),
        (200, None, KIMI_OK),
    ]);
    let (now, reader) = clock();
    now.store(1_000, Ordering::SeqCst);
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "ok".to_owned())]);
    assert_eq!(mock.calls(), 1);
    let schedule = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(schedule.last_outcome, Some(AttemptOutcome::Success));
    assert_eq!(schedule.next_attempt_unix, Some(1_180));
    now.store(1_179, Ordering::SeqCst);
    assert!(tick(&mock, &root, &reader).is_empty());
    assert_eq!(mock.calls(), 1);
    store.update(|config| config.refresh_seconds = 60).unwrap();
    now.store(1_059, Ordering::SeqCst);
    assert!(tick(&mock, &root, &reader).is_empty());
    now.store(1_060, Ordering::SeqCst);
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "ok".to_owned())]);
    assert_eq!(mock.calls(), 2);
    assert_eq!(
        coordination::load_schedule(&root, Provider::Kimi, 1)
            .unwrap()
            .next_attempt_unix,
        Some(1_120)
    );
}

#[test]
fn background_rate_limit_pause_and_reauth_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let mock = Mock::new([
        (429, Some(600), "SECRET_LIMIT_91"),
        (401, None, "{}"),
        (200, None, KIMI_OK),
    ]);
    let (now, reader) = clock();
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "error".to_owned())]);
    assert_eq!(mock.calls(), 1);
    let schedule = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(schedule.next_attempt_unix, Some(1_600));
    now.store(1_599, Ordering::SeqCst);
    assert!(tick(&mock, &root, &reader).is_empty());
    assert_eq!(mock.calls(), 1);
    now.store(1_600, Ordering::SeqCst);
    assert_eq!(
        tick(&mock, &root, &reader),
        vec![(1, "needs_auth".to_owned())]
    );
    assert_eq!(mock.calls(), 2);
    let paused = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert!(paused.paused_until_reauth);
    now.store(99_999, Ordering::SeqCst);
    assert!(tick(&mock, &root, &reader).is_empty());
    assert_eq!(mock.calls(), 2);
    enable_at(&root, &store, 1, 99_999);
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "ok".to_owned())]);
    assert_eq!(mock.calls(), 3);
}

#[test]
fn one_off_key_tests_do_not_resume_monitoring_or_bypass_retry_after() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let mock = Mock::new([
        (401, None, "{}"),
        (200, None, KIMI_OK),
        (500, None, "{}"),
        (429, Some(600), "{}"),
        (200, None, KIMI_OK),
    ]);
    let config = store.load().unwrap();
    let manual = |time| {
        query_key_account(KeyQueryContext {
            root: &root,
            store: &store,
            config: &config,
            account: &kimi,
            transport: &mock,
            authorization: QueryAuthorization::Manual(&|_| true),
            now: &|| time,
            // 每次手动点击均在前一次请求完成后，排除系统时钟精度导致的并发复用。
            arrived_ns: u64::MAX,
        })
        .result
        .status
    };
    let schedule = || coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(
        tick(&mock, &root, &|| 1_000),
        vec![(1, "needs_auth".to_owned())]
    );
    let generation = schedule().generation;
    assert_eq!(manual(1_100), "ok");
    assert_eq!(schedule().last_success_unix, Some(1_100));
    assert!(schedule().paused_until_reauth);
    assert!(tick(&mock, &root, &|| 1_400).is_empty());
    assert_eq!(mock.calls(), 2);

    assert_eq!(manual(1_500), "error");
    assert!(schedule().paused_until_reauth);
    assert!(tick(&mock, &root, &|| 1_900).is_empty());
    assert_eq!(mock.calls(), 3);

    assert_eq!(manual(2_000), "error");
    let limited = schedule();
    assert_eq!(limited.generation, generation);
    assert!(limited.paused_until_reauth);
    assert_eq!(limited.manual_rate_limit_wait(2_010), Some(590));
    assert_eq!(manual(2_010), "error");
    assert_eq!(mock.calls(), 4);
    enable_at(&root, &store, 1, 2_100);
    assert!(schedule().generation > generation);
    assert!(!schedule().paused_until_reauth);
    assert!(tick(&mock, &root, &|| 2_599).is_empty());
    assert_eq!(manual(2_599), "error");
    assert_eq!(mock.calls(), 4);
    assert_eq!(tick(&mock, &root, &|| 2_600), vec![(1, "ok".to_owned())]);
    assert_eq!(mock.calls(), 5);
}

#[test]
fn background_network_failure_backoff_is_bounded_and_resets_on_success() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let mock = Mock::new([]);
    let (now, reader) = clock();
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "error".to_owned())]);
    assert_eq!(mock.calls(), 1);
    let schedule = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(schedule.last_outcome, Some(AttemptOutcome::NetworkFailure));
    assert_eq!(schedule.failures, 1);
    let next = schedule.next_attempt_unix.unwrap();
    assert!((1_180..=1_225).contains(&next));
    now.store(next - 1, Ordering::SeqCst);
    assert!(tick(&mock, &root, &reader).is_empty());
    mock.push(200, KIMI_OK);
    now.store(next, Ordering::SeqCst);
    assert_eq!(tick(&mock, &root, &reader), vec![(1, "ok".to_owned())]);
    assert_eq!(mock.calls(), 2);
    let reset = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(reset.failures, 0);
    assert_eq!(reset.last_outcome, Some(AttemptOutcome::Success));
}

#[test]
fn slow_account_does_not_block_other_account_with_bounded_concurrency() {
    let tmp = tempfile::tempdir().unwrap();
    let slow = account(1, Provider::Kimi);
    let fast = account(2, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![slow.clone(), fast.clone()]);
    save_secret(&root, &slow, "secret-slow");
    save_secret(&root, &fast, "secret-fast");
    enable_at(&root, &store, 1, 1_000);
    enable_at(&root, &store, 2, 1_000);
    // Require overlap in either worker order. A fast request finishing before
    // the slow one even starts must not make a serial implementation pass.
    let (started, receiver) = mpsc::channel();
    let slow_started = Mutex::new(receiver);
    let fast_snapshot = root.join("snapshots/kimi/2.json");
    let mock = Mock::new([(200, None, KIMI_OK), (200, None, KIMI_OK)]).with_hook(move |bearer| {
        // Bound a deadlock without timing unrelated startup and final disk writes.
        let timeout = Duration::from_secs(10);
        match bearer {
            b"secret-fast" => slow_started
                .lock()
                .unwrap()
                .recv_timeout(timeout)
                .expect("slow account did not start while the fast request was pending"),
            b"secret-slow" => {
                started.send(()).unwrap();
                let deadline = Instant::now() + timeout;
                while !fast_snapshot.exists() {
                    assert!(
                        Instant::now() < deadline,
                        "fast account was blocked by the slow request"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            _ => panic!("unexpected test account"),
        }
    });
    let results = tick(&mock, &root, &|| 1_000);
    assert_eq!(results, vec![(1, "ok".to_owned()), (2, "ok".to_owned())]);
    assert_eq!(mock.calls(), 2);
}

#[test]
fn revoke_or_config_change_during_request_discards_all_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let hook_root = root.clone();
    let mock = Mock::new([(200, None, KIMI_OK)]).with_hook(move |_| {
        let store = ConfigStore::new(&hook_root);
        monitor::disable(&hook_root, &store, 1).unwrap();
    });
    let results = tick(&mock, &root, &|| 1_000);
    assert_eq!(results, vec![(1, "error".to_owned())]);
    assert_eq!(mock.calls(), 1);
    assert!(!root.join("snapshots").join("kimi").join("1.json").exists());
    assert!(coordination::load_authorizations(&root).is_empty());
    assert!(!root.join("history.sqlite3").exists());

    let tmp2 = tempfile::tempdir().unwrap();
    let kimi2 = account(2, Provider::Kimi);
    let (store2, root2) = store_with(tmp2.path(), vec![kimi2.clone()]);
    save_secret(&root2, &kimi2, "secret-2");
    enable_at(&root2, &store2, 2, 1_000);
    let hook_root2 = root2.clone();
    let mock2 = Mock::new([(200, None, KIMI_OK)]).with_hook(move |_| {
        ConfigStore::new(&hook_root2)
            .update(|config| config.accounts[0].alias = "已改名".into())
            .unwrap();
    });
    let results = tick(&mock2, &root2, &|| 1_000);
    assert_eq!(results, vec![(2, "error".to_owned())]);
    assert!(!root2.join("snapshots").join("kimi").join("2.json").exists());
}

fn bridge_claude(root: &Path, store: &ConfigStore, at: i64) {
    let mut sample =
        br#"{"rate_limits":{"five_hour":{"used_percentage":50,"resets_at":4000003600}}}"#
            .as_slice();
    assert!(bridge_sample(root, store, 3, &mut sample, at));
}

#[test]
fn claude_stale_and_corrupt_samples_back_off_without_becoming_fresh() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(3, Provider::ClaudeCode);
    let (store, root) = store_with(tmp.path(), vec![claude]);
    enable_at(&root, &store, 3, 1_000);
    bridge_claude(&root, &store, 1_000);
    let mock = Mock::new([]);
    let (now, reader) = clock();
    assert_eq!(tick(&mock, &root, &reader), vec![(3, "ok".to_owned())]);
    let snapshot_path = root.join("snapshots").join("claude_code").join("3.json");
    let fresh: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&snapshot_path).unwrap()).unwrap();
    assert_eq!(fresh["status"], "ok");
    assert_eq!(fresh["last_success_unix"], 1_000);

    now.store(2_000, Ordering::SeqCst);
    assert_eq!(tick(&mock, &root, &reader), vec![(3, "error".to_owned())]);
    let stale: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&snapshot_path).unwrap()).unwrap();
    assert_eq!(stale["status"], "error");
    assert_eq!(stale["last_success_unix"], 1_000);
    let schedule = coordination::load_schedule(&root, Provider::ClaudeCode, 3).unwrap();
    assert_eq!(schedule.last_outcome, Some(AttemptOutcome::OtherFailure));
    assert_eq!(schedule.failures, 1);
    assert!(schedule.next_attempt_unix.unwrap() >= 2_180);

    std::fs::write(root.join("quota").join("claude").join("3.json"), b"{broken").unwrap();
    now.store(5_000, Ordering::SeqCst);
    assert_eq!(tick(&mock, &root, &reader), vec![(3, "error".to_owned())]);
    let corrupt = coordination::load_schedule(&root, Provider::ClaudeCode, 3).unwrap();
    assert_eq!(corrupt.failures, 2);
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&snapshot_path).unwrap()).unwrap();
    assert_eq!(kept["status"], "error");
    assert_eq!(kept["last_success_unix"], 1_000);
    assert_eq!(mock.calls(), 0);
}

#[test]
fn monitor_service_starts_and_stops_without_creating_data() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let mut service = MonitorService::new(root.clone());
    service.start();
    std::thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    service.stop();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(!root.exists());
}

#[test]
fn round_robin_selection_does_not_starve_accounts_beyond_concurrency() {
    let due: Vec<(Account, u64)> = (1..=8)
        .map(|id| (account(id, Provider::ClaudeCode), 1))
        .collect();
    let inflight = std::collections::HashSet::new();
    let mut cursor = 0;
    let first = select_round_robin(&due, &inflight, &mut cursor, 4);
    assert_eq!(
        first.iter().map(|(a, _)| a.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let second = select_round_robin(&due, &inflight, &mut cursor, 4);
    assert_eq!(
        second.iter().map(|(a, _)| a.id).collect::<Vec<_>>(),
        vec![5, 6, 7, 8]
    );
    let third = select_round_robin(&due, &inflight, &mut cursor, 4);
    assert_eq!(
        third.iter().map(|(a, _)| a.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let busy: std::collections::HashSet<u64> = [1, 2, 3, 4].into_iter().collect();
    let fourth = select_round_robin(&due, &busy, &mut cursor, 4);
    assert_eq!(
        fourth.iter().map(|(a, _)| a.id).collect::<Vec<_>>(),
        vec![5, 6, 7, 8]
    );
}

#[test]
fn stale_account_or_generation_is_rejected_before_any_access_or_write() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    enable_at(&root, &store, 1, 1_000);
    let gen1 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    // 配置禁用后，旧派发账号与当前配置不一致：入口直接拒绝，零请求零写。
    store
        .update(|config| config.accounts[0].enabled = false)
        .unwrap();
    let mock = Mock::new([(200, None, KIMI_OK)]);
    let config = store.load().unwrap();
    let outcome = query_key_account(KeyQueryContext {
        root: &root,
        store: &store,
        config: &config,
        account: &kimi,
        transport: &mock,
        authorization: QueryAuthorization::Background { generation: gen1 },
        now: &|| 1_000,
        arrived_ns: coordination::now_ns(),
    });
    assert_eq!(outcome.result.status, "error");
    assert_eq!(mock.calls(), 0);
    assert!(!root.join("snapshots").exists());
    assert!(!root.join("history.sqlite3").exists());

    // 派发后账号被禁用，run_account_once 复查配置不匹配直接跳过。
    let skipped = run_account_once(&root, &kimi, gen1, &|| 1_000, &mock);
    assert_eq!(skipped.status, "skipped");
    assert_eq!(mock.calls(), 0);
    assert!(!root.join("snapshots").exists());
    assert!(!root.join("history.sqlite3").exists());

    // 重新启用配置并重新授权后，旧代次仍被拒绝。
    store
        .update(|config| config.accounts[0].enabled = true)
        .unwrap();
    enable_at(&root, &store, 1, 2_000);
    let gen2 = coordination::generation_for(&root, Provider::Kimi, 1).unwrap();
    assert!(gen2 > gen1);
    let stale = run_account_once(&root, &kimi, gen1, &|| 2_000, &mock);
    assert_eq!(stale.status, "skipped");
    assert_eq!(mock.calls(), 0);
    assert!(!root.join("snapshots").exists());

    // Claude 同样在配置禁用后跳过，不写历史或快照。
    let tmp2 = tempfile::tempdir().unwrap();
    let claude = account(3, Provider::ClaudeCode);
    let (store2, root2) = store_with(tmp2.path(), vec![claude.clone()]);
    enable_at(&root2, &store2, 3, 1_000);
    let claude_gen = coordination::generation_for(&root2, Provider::ClaudeCode, 3).unwrap();
    bridge_claude(&root2, &store2, 1_000);
    store2
        .update(|config| config.accounts[0].enabled = false)
        .unwrap();
    let claude_mock = Mock::new([]);
    let skipped = run_account_once(&root2, &claude, claude_gen, &|| 1_000, &claude_mock);
    assert_eq!(skipped.status, "skipped");
    assert!(!root2.join("snapshots").exists());
    assert!(!root2.join("history.sqlite3").exists());
}

#[test]
fn claude_clock_rollback_waits_without_counting_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let provider = Provider::ClaudeCode;
    let (store, root) = store_with(tmp.path(), vec![account(3, provider)]);
    enable_at(&root, &store, 3, 999);
    bridge_claude(&root, &store, 1_000);
    let mock = Mock::new([]);
    assert_eq!(tick(&mock, &root, &|| 999), vec![(3, "waiting".to_owned())]);
    let schedule = coordination::load_schedule(&root, provider, 3).unwrap();
    assert_eq!(schedule.failures, 0);
    assert_eq!(schedule.last_success_unix, None);
    let due = schedule.next_attempt_unix.unwrap();
    assert_eq!(due, 999 + i64::from(store.load().unwrap().refresh_seconds));
    assert!(!root.join("snapshots/claude_code/3.json").exists());
    assert!(!root.join("history.sqlite3").exists());

    let report = agentmochi_cli::status::run_status(&root, &store, &|| 1_000).unwrap();
    assert_eq!(report.accounts[0].status, "ok");
    assert!(tick(&mock, &root, &|| 1_000).is_empty());
    assert_eq!(tick(&mock, &root, &|| due), vec![(3, "ok".to_owned())]);
    let schedule = coordination::load_schedule(&root, provider, 3).unwrap();
    assert_eq!(schedule.failures, 0);
    assert_eq!(schedule.last_success_unix, Some(due));
    assert_eq!(mock.calls(), 0);
}

#[test]
fn clock_change_during_claude_read_preserves_the_existing_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(3, Provider::ClaudeCode);
    let (store, root) = store_with(tmp.path(), vec![claude.clone()]);
    enable_at(&root, &store, 3, 1_000);
    let mock = Mock::new([]);
    bridge_claude(&root, &store, 1_000);
    assert_eq!(tick(&mock, &root, &|| 1_000), vec![(3, "ok".to_owned())]);
    let snapshot = root.join("snapshots/claude_code/3.json");
    let generation = coordination::generation_for(&root, claude.provider, claude.id).unwrap();
    // An actual expiry during a read is still a failure. A subsequent clock
    // rollback must neither clear nor increment this existing failure count.
    let run = |start, end| {
        let time = std::sync::atomic::AtomicI64::new(start);
        run_account_once(
            &root,
            &claude,
            generation,
            &|| time.swap(end, Ordering::SeqCst),
            &mock,
        )
        .status
    };
    assert_eq!(run(1_360, 1_361), "error");
    let before = std::fs::read(&snapshot).unwrap();
    for (start, end) in [(2_000, 1_999), (2_999, 3_000)] {
        bridge_claude(&root, &store, start.max(end));
        assert_eq!(run(start, end), "waiting");
        let schedule = coordination::load_schedule(&root, claude.provider, claude.id).unwrap();
        assert_eq!(schedule.failures, 1);
        assert_eq!(schedule.last_success_unix, Some(1_000));
        assert_eq!(std::fs::read(&snapshot).unwrap(), before);
    }
    assert_eq!(mock.calls(), 0);
}
