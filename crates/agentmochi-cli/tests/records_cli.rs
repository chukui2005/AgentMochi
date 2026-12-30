//! 历史与诊断接线测试：模拟传输、临时目录与临时 SQLite，不联网、不使用真实凭据。

use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{
    cache,
    claude::bridge_sample,
    codex::{CodexConnection, CodexConnectionFactory, CodexError},
    records,
    refresh::{RefreshExit, run_refresh},
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    history::{DiagnosticOutcome, HistoryStore},
    model::{Account, Provider},
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Command,
    sync::{Barrier, Mutex, atomic::AtomicBool},
    time::Duration,
};

const SECRET: &str = "fictional-test-key";
const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;

struct Mock {
    replies: Mutex<VecDeque<(u16, Option<u64>, &'static str)>>,
    calls: Mutex<usize>,
    hook: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, Option<u64>, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            calls: Mutex::new(0),
            hook: None,
        }
    }

    fn with_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }

    fn calls(&self) -> usize {
        *self.calls.lock().unwrap()
    }
}

impl Transport for Mock {
    fn get(&self, _request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        *self.calls.lock().unwrap() += 1;
        if let Some(hook) = &self.hook {
            hook();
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
    now: i64,
) -> agentmochi_cli::refresh::RefreshOutcome {
    refresh_during(root, store, mock, id, now, now)
}

fn refresh_during(
    root: &Path,
    store: &ConfigStore,
    mock: &Mock,
    id: u64,
    start: i64,
    end: i64,
) -> agentmochi_cli::refresh::RefreshOutcome {
    let time = std::cell::Cell::new(start);
    run_refresh(
        root,
        store,
        Some(id),
        None,
        mock,
        &|_| true,
        &|_, _| false,
        &NoopFactory,
        &|| time.replace(end),
    )
    .unwrap()
}

fn history(root: &Path, provider: Provider, id: u64) -> records::HistoryReport {
    records::query_history(
        root,
        provider,
        id,
        100,
        agentmochi_cli::quota::now_unix() + 10_000,
    )
    .unwrap()
}

fn diagnostics(root: &Path, accounts: &[(Provider, u64)]) -> records::DiagnosticsReport {
    records::query_diagnostics(
        root,
        accounts,
        500,
        agentmochi_cli::quota::now_unix() + 10_000,
    )
    .unwrap()
}

fn base() -> i64 {
    agentmochi_cli::quota::now_unix() - 10_000
}

#[test]
fn key_success_writes_history_and_diagnostic_without_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([(200, None, KIMI_OK), (200, None, KIMI_OK)]);
    let base = base();
    assert_eq!(
        refresh(&root, &store, &mock, 1, base).exit,
        RefreshExit::Success
    );
    assert_eq!(
        refresh(&root, &store, &mock, 1, base + 1).exit,
        RefreshExit::Success
    );
    let report = history(&root, Provider::Kimi, 1);
    assert_eq!(report.samples.len(), 2);
    assert_eq!(report.samples[0].sampled_unix, base + 1);
    assert_eq!(report.samples[1].sampled_unix, base);
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains("\"available\":\"10\""));
    assert!(!json.contains(SECRET));
    let diags = diagnostics(&root, &[(Provider::Kimi, 1)]);
    assert_eq!(diags.records.len(), 2);
    assert!(diags.records.iter().all(|r| r.outcome.as_str() == "ok"));

    let db = root.join("history.sqlite3");
    let before = std::fs::read(&db).unwrap();
    assert!(!String::from_utf8_lossy(&before).contains(SECRET));
    let out = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", tmp.path())
        .args(["history", "1", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["samples"].as_array().unwrap().len(), 2);
    assert!(!String::from_utf8_lossy(&out.stdout).contains(SECRET));
    let out = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", tmp.path())
        .args(["diagnostics", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains(SECRET));
    assert!(!text.contains("示例"));
    assert!(text.contains("\"outcome\": \"ok\""));
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn key_failure_records_only_safe_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([
        (429, Some(600), "SECRET_LIMIT_91"),
        (401, None, "echo fictional-test-key"),
        (200, None, KIMI_OK),
    ]);
    let base = base();
    assert_eq!(
        refresh(&root, &store, &mock, 1, base).exit,
        RefreshExit::AllFailed
    );
    assert!(history(&root, Provider::Kimi, 1).samples.is_empty());
    let diags = diagnostics(&root, &[(Provider::Kimi, 1)]);
    assert_eq!(diags.records.len(), 1);
    assert_eq!(diags.records[0].outcome.as_str(), "rate_limited");
    assert_eq!(
        refresh(&root, &store, &mock, 1, base + 600).exit,
        RefreshExit::AllFailed
    );
    assert_eq!(
        refresh(&root, &store, &mock, 1, base + 1_200).exit,
        RefreshExit::Success
    );
    let report = history(&root, Provider::Kimi, 1);
    assert_eq!(report.samples.len(), 1);
    assert_eq!(report.samples[0].sampled_unix, base + 1_200);
    let diags = diagnostics(&root, &[(Provider::Kimi, 1)]);
    let outcomes: Vec<_> = diags.records.iter().map(|r| r.outcome.as_str()).collect();
    assert_eq!(outcomes, vec!["ok", "needs_auth", "rate_limited"]);
    let text = serde_json::to_string(&diags).unwrap();
    assert!(!text.contains(SECRET));
    assert!(!text.contains("SECRET_LIMIT_91"));
    assert!(!text.contains("echo"));
}

#[test]
fn merged_concurrent_copies_write_history_once() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let mock = Mock::new([(200, None, KIMI_OK); 4])
        .with_hook(|| std::thread::sleep(Duration::from_millis(250)));
    let barrier = Barrier::new(4);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                barrier.wait();
                if refresh(&root, &store, &mock, 1, base()).exit != RefreshExit::Success {
                    failed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    assert!(!failed.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(mock.calls(), 1);
    assert_eq!(history(&root, Provider::Kimi, 1).samples.len(), 1);
    let diags = diagnostics(&root, &[(Provider::Kimi, 1)]);
    assert_eq!(diags.records.len(), 1);
    assert_eq!(diags.records[0].outcome.as_str(), "ok");
}

#[test]
fn sqlite_failure_never_breaks_snapshot_or_refresh_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (store, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi);
    let db = root.join("history.sqlite3");
    std::fs::write(&db, b"not sqlite SECRET_DB_LEAK").unwrap();
    let before = std::fs::read(&db).unwrap();
    let mock = Mock::new([(200, None, KIMI_OK)]);
    let outcome = refresh(&root, &store, &mock, 1, 1_000);
    assert_eq!(outcome.exit, RefreshExit::Success);
    let snapshot = cache::read_snapshot(&root, Provider::Kimi, 1).unwrap();
    assert_eq!(snapshot.last_success_unix, Some(1_000));
    assert_eq!(std::fs::read(&db).unwrap(), before);
    for args in [
        &["history", "1", "--json"][..],
        &["diagnostics", "--json"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
            .env("APPDATA", tmp.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("历史数据库"));
        assert!(!stderr.contains("SECRET_DB_LEAK"));
    }
}

#[test]
fn untrusted_metrics_json_is_reparsed_validated_and_normalized() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Kimi), account(2, Provider::ClaudeCode)],
    );
    let _ = store;
    let history_store = HistoryStore::new(&root);
    let base = base();
    history_store
        .record_sample(
            Provider::Kimi,
            1,
            base,
            r#"[{"kind":"balance","currency":"CNY","available":"4.20","secret":"LEAK_ME"}]"#,
        )
        .unwrap();
    history_store
        .record_sample(
            Provider::ClaudeCode,
            2,
            base,
            r#"[{"kind":"quota","limit_id":"evil_limit","duration_minutes":300,"reset_at_unix":null,"used_percent":"10","remaining_percent":"90"}]"#,
        )
        .unwrap();
    history_store
        .record_sample(
            Provider::ClaudeCode,
            2,
            base + 1,
            r#"[{"kind":"quota","limit_id":"five_hour","duration_minutes":300,"reset_at_unix":null,"used_percent":"63","remaining_percent":"37","secret":"LEAK_ME"}]"#,
        )
        .unwrap();
    let now = agentmochi_cli::quota::now_unix() + 10_000;
    let kimi = records::query_history(&root, Provider::Kimi, 1, 100, now).unwrap();
    let kimi_json = serde_json::to_string(&kimi).unwrap();
    assert!(kimi_json.contains("\"available\":\"4.20\""));
    assert!(!kimi_json.contains("LEAK_ME"));
    assert!(!kimi_json.contains("secret"));
    let claude = records::query_history(&root, Provider::ClaudeCode, 2, 100, now).unwrap();
    assert_eq!(claude.samples.len(), 1);
    assert_eq!(claude.samples[0].sampled_unix, base + 1);
    let claude_json = serde_json::to_string(&claude).unwrap();
    assert!(!claude_json.contains("evil_limit"));
    assert!(!claude_json.contains("LEAK_ME"));
    let out = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", tmp.path())
        .args(["history", "1", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("LEAK_ME"));
}

fn assert_expired_claude_records(root: &Path, id: u64) {
    assert!(history(root, Provider::ClaudeCode, id).samples.is_empty());
    let diags = diagnostics(root, &[(Provider::ClaudeCode, id)]);
    assert_eq!(diags.records.len(), 1);
    assert_eq!(diags.records[0].outcome.as_str(), "error");
}

#[test]
fn claude_manual_refresh_expires_at_completion_without_recording_success() {
    let base = base();
    for (elapsed, reset) in [(361, 3600), (60, 60)] {
        let tmp = tempfile::tempdir().unwrap();
        let (store, root) = store_with(tmp.path(), vec![account(2, Provider::ClaudeCode)]);
        let sample = serde_json::json!({
            "rate_limits": {"five_hour": {"used_percentage": 63, "resets_at": base + reset}}
        })
        .to_string();
        assert!(bridge_sample(
            &root,
            &store,
            2,
            &mut sample.as_bytes(),
            base
        ));
        let end = base + elapsed;
        let read = refresh_during(&root, &store, &Mock::new([]), 2, end - 1, end);
        assert_eq!(read.report.accounts[0].status, "expired");
        assert!(read.report.accounts[0].stale);
        assert_expired_claude_records(&root, 2);
    }
}

#[test]
fn claude_history_dedups_by_sample_time_and_never_writes_stale_as_success() {
    let tmp = tempfile::tempdir().unwrap();
    let claude2 = account(2, Provider::ClaudeCode);
    let claude4 = account(4, Provider::ClaudeCode);
    let (store, root) = store_with(tmp.path(), vec![claude2, claude4]);
    let base = base();
    let sample2 = r#"{"rate_limits":{"five_hour":{"used_percentage":63,"resets_at":4000003600},"seven_day":{"used_percentage":88,"resets_at":4000600000}}}"#;
    let sample4 = r#"{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":4000003600}}}"#;
    let mut input = sample2.as_bytes();
    assert!(bridge_sample(&root, &store, 2, &mut input, base));
    let mut input = sample4.as_bytes();
    assert!(bridge_sample(&root, &store, 4, &mut input, base));
    let mock = Mock::new([]);
    let future = refresh(&root, &store, &mock, 2, base - 1);
    assert!(future.report.accounts[0].stale);
    assert_eq!(future.report.accounts[0].status, "expired");
    let during = refresh_during(&root, &store, &mock, 2, base, base - 1);
    assert_eq!(during.report.accounts, future.report.accounts);
    assert!(!root.join("history.sqlite3").exists());
    let stale = refresh(&root, &store, &mock, 2, base + 1_000);
    let stale_json = stale.report.to_json().unwrap();
    assert!(stale_json.contains("\"stale\": true"));
    assert!(stale_json.contains("\"status\": \"expired\""));
    assert_expired_claude_records(&root, 2);

    assert_eq!(
        refresh(&root, &store, &mock, 2, base).exit,
        RefreshExit::Success
    );
    let report = history(&root, Provider::ClaudeCode, 2);
    assert_eq!(report.samples.len(), 1);
    assert_eq!(report.samples[0].sampled_unix, base);
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains("\"duration_minutes\":300"));
    assert!(json.contains("\"duration_minutes\":10080"));
    assert!(json.contains("\"used_percent\":\"63\""));
    assert!(json.contains("\"remaining_percent\":\"37\""));
    // 重复读取同一采样时间不重复写历史，也不额外写成功诊断。
    assert_eq!(
        refresh(&root, &store, &mock, 2, base).exit,
        RefreshExit::Success
    );
    assert_eq!(history(&root, Provider::ClaudeCode, 2).samples.len(), 1);
    assert_eq!(
        diagnostics(&root, &[(Provider::ClaudeCode, 2)])
            .records
            .len(),
        2
    );

    assert_eq!(
        refresh(&root, &store, &mock, 4, base).exit,
        RefreshExit::Success
    );
    let other = history(&root, Provider::ClaudeCode, 4);
    assert_eq!(other.samples.len(), 1);
    let other_json = serde_json::to_string(&other).unwrap();
    assert!(other_json.contains("\"used_percent\":\"10\""));
    let still = history(&root, Provider::ClaudeCode, 2);
    assert_eq!(still.samples.len(), 1);
    assert!(
        !serde_json::to_string(&still)
            .unwrap()
            .contains("\"used_percent\":\"10\"")
    );
}

#[test]
fn default_retention_cleans_history_30_days_and_diagnostics_7_days() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi);
    let (_, root) = store_with(tmp.path(), vec![kimi]);
    let store = HistoryStore::new(&root);
    let metrics = r#"[{"kind":"balance","currency":"CNY","available":"4.20"}]"#;
    store.record_sample(Provider::Kimi, 1, 0, metrics).unwrap();
    store
        .record_diagnostic(Provider::Kimi, 1, 0, DiagnosticOutcome::Ok)
        .unwrap();
    let day = 86_400;
    assert!(
        records::query_history(&root, Provider::Kimi, 1, 100, 31 * day)
            .unwrap()
            .samples
            .is_empty()
    );
    assert!(
        records::query_diagnostics(&root, &[(Provider::Kimi, 1)], 500, 8 * day)
            .unwrap()
            .records
            .is_empty()
    );
    // 新写入触发清理，旧样本与旧诊断不再保留。
    store
        .record_sample(Provider::Kimi, 1, 31 * day, metrics)
        .unwrap();
    let kept = records::query_history(&root, Provider::Kimi, 1, 100, 31 * day).unwrap();
    assert_eq!(kept.samples.len(), 1);
    assert_eq!(kept.samples[0].sampled_unix, 31 * day);
    assert!(
        records::query_diagnostics(&root, &[(Provider::Kimi, 1)], 500, 31 * day)
            .unwrap()
            .records
            .is_empty()
    );
}
