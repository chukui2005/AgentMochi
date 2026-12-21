//! GitHub Copilot SDK 查询路径的离线回归：模拟 Runtime/传输，不启动真实 SDK 或联网。

use agentmochi_adapters::{
    CopilotMetricKind, CopilotQuotaLimit, CopilotQuotaReport, Transport, TransportError,
    TransportRequest, TransportResponse, parse_iso8601_unix,
};
use agentmochi_cli::{
    copilot::{CopilotError, CopilotRuntimeFactory, validate_runtime_path},
    refresh::{RefreshExit, run_refresh_ext},
    status::run_status,
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

struct NoTransport;

impl Transport for NoTransport {
    fn get(&self, _request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        Err(TransportError::Network)
    }
}

struct NoCodex;

impl agentmochi_cli::codex::CodexConnectionFactory for NoCodex {
    fn connect(
        &self,
        _exe: &Path,
    ) -> Result<Box<dyn agentmochi_cli::codex::CodexConnection>, agentmochi_cli::codex::CodexError>
    {
        Err(agentmochi_cli::codex::CodexError::SpawnFailed)
    }
}

struct FakeCopilot {
    calls: RefCell<Vec<PathBuf>>,
    results: RefCell<VecDeque<Result<CopilotQuotaReport, CopilotError>>>,
}

impl FakeCopilot {
    fn new(results: impl IntoIterator<Item = Result<CopilotQuotaReport, CopilotError>>) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            results: RefCell::new(results.into_iter().collect()),
        }
    }

    fn calls(&self) -> usize {
        self.calls.borrow().len()
    }
}

impl CopilotRuntimeFactory for FakeCopilot {
    fn fetch_quota(
        &self,
        runtime: &Path,
        _timeout: Duration,
    ) -> Result<CopilotQuotaReport, CopilotError> {
        self.calls.borrow_mut().push(runtime.to_path_buf());
        self.results
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(CopilotError::Unavailable))
    }
}

fn runtime_file(dir: &Path) -> PathBuf {
    let path = dir.join("copilot-runtime.exe");
    fs::write(&path, b"fictional-runtime-not-executed").unwrap();
    path
}

fn setup(dir: &Path) -> (ConfigStore, PathBuf) {
    let root = dir.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store
        .update(|config| {
            config.accounts = vec![Account {
                id: 5,
                provider: Provider::GithubCopilot,
                alias: "工作 Copilot".to_owned(),
                enabled: true,
            }];
        })
        .unwrap();
    (store, root)
}

fn snapshot(
    quota_type: &str,
    entitlement: Option<i64>,
    used: Option<i64>,
    remaining: Option<&str>,
    reset: Option<&str>,
    unlimited: bool,
) -> CopilotQuotaLimit {
    CopilotQuotaLimit {
        kind: CopilotMetricKind::CopilotQuota,
        quota_type: quota_type.to_owned(),
        entitlement_requests: entitlement,
        used_requests: used,
        remaining_percentage: remaining.map(|raw| raw.parse().unwrap()),
        reset_at_unix: reset.and_then(parse_iso8601_unix),
        unlimited,
    }
}

fn report(items: Vec<CopilotQuotaLimit>) -> CopilotQuotaReport {
    CopilotQuotaReport { snapshots: items }
}

fn run_copilot(
    root: &Path,
    store: &ConfigStore,
    runtime: &Path,
    fake: &FakeCopilot,
    confirmed: &Cell<bool>,
    now: &Cell<i64>,
) -> (agentmochi_cli::refresh::RefreshOutcome, Option<String>) {
    let notice = RefCell::new(None);
    let confirm_copilot = |account: &Account, path: &Path| {
        *notice.borrow_mut() = Some(agentmochi_cli::copilot::notice(account, path));
        confirmed.set(true);
        true
    };
    let outcome = run_refresh_ext(
        root,
        store,
        Some(5),
        None,
        Some(runtime.to_str().unwrap()),
        &NoTransport,
        &|_| false,
        &|_, _| false,
        &confirm_copilot,
        &NoCodex,
        fake,
        &|| now.get(),
    )
    .unwrap();
    (outcome, notice.into_inner())
}

fn report_json(report: &impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(report).unwrap()
}

#[test]
fn copilot_refresh_persists_snapshot_and_feeds_status_summary_and_panel() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = setup(tmp.path());
    let runtime = runtime_file(tmp.path());
    let fake = FakeCopilot::new([Ok(report(vec![
        snapshot(
            "premium_interactions",
            Some(300),
            Some(297),
            Some("1"),
            Some("2027-01-01T00:00:00Z"),
            false,
        ),
        snapshot("chat", Some(-1), Some(12), Some("100"), None, true),
        snapshot(
            "completions",
            Some(0),
            Some(0),
            Some("0"),
            Some("bad"),
            false,
        ),
        snapshot("partial", None, Some(3), None, None, false),
    ]))]);
    let confirmed = Cell::new(false);
    let now = Cell::new(1_000_000i64);
    let (outcome, notice) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(outcome.exit, RefreshExit::Success);
    assert!(confirmed.get());
    let notice = notice.unwrap();
    assert!(notice.contains("account.getQuota"));
    assert!(notice.contains("工作 Copilot"));
    assert!(notice.contains("runtime"));
    assert_eq!(fake.calls(), 1);
    let report = report_json(&outcome.report);
    assert_eq!(report["accounts"][0]["status"], "ok");
    assert_eq!(report["accounts"][0]["metrics"][0]["kind"], "copilot_quota");
    assert_eq!(
        report["accounts"][0]["metrics"][0]["quota_type"],
        "premium_interactions"
    );
    assert_eq!(report["accounts"][0]["metrics"][1]["unlimited"], true);

    // 快照不含运行路径或上游正文。
    let snapshot_path = root.join("snapshots").join("github_copilot").join("5.json");
    let stored = fs::read_to_string(&snapshot_path).unwrap();
    assert!(!stored.contains("copilot-runtime.exe"));
    assert!(!stored.contains(tmp.path().to_str().unwrap()));
    assert!(!stored.contains("secret"));

    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = report_json(&status);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], false);
    assert_eq!(value["accounts"][0]["metrics"].as_array().unwrap().len(), 4);

    let summary = agentmochi_cli::summary::build_summary(&root, now.get());
    assert_eq!(summary.cells[0].mark, "GH");
    assert_eq!(summary.cells[0].text, "!0%");
    assert_eq!(summary.cells[0].tone, agentmochi_core::summary::Tone::Red);

    let panel = agentmochi_cli::panel::build_panel(&root, now.get(), "");
    let lines = panel.rows[0].lines.join("\n");
    assert!(
        lines.contains("Copilot 权益：premium_interactions"),
        "{lines}"
    );
    assert!(lines.contains("已用请求：297 / 权益 300"), "{lines}");
    assert!(lines.contains("剩余：1%"), "{lines}");
    assert!(lines.contains("重置倒计时"), "{lines}");
    assert!(lines.contains("权益：无限量"), "{lines}");
    assert!(lines.contains("已用请求：0 / 权益 0"), "{lines}");
    assert!(lines.contains("已用请求：3（权益未知）"), "{lines}");
    assert!(lines.contains("剩余：未知"), "{lines}");
    assert!(lines.contains("重置时间：未知"), "{lines}");
    assert!(!lines.contains(tmp.path().to_str().unwrap()));
    assert!(!lines.contains("C:\\"));

    let history = agentmochi_cli::settings::history_store(&root)
        .latest_samples(Provider::GithubCopilot, 5, 10, now.get())
        .unwrap();
    assert_eq!(history.len(), 1);
}

#[test]
fn copilot_timeout_auth_failure_and_rate_limit_keep_old_values_and_respect_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = setup(tmp.path());
    let runtime = runtime_file(tmp.path());
    let old_reset = parse_iso8601_unix("2027-01-01T00:00:00Z");
    let fake = FakeCopilot::new([
        Ok(report(vec![snapshot(
            "premium_interactions",
            Some(300),
            Some(60),
            Some("80"),
            Some("2027-01-01T00:00:00Z"),
            false,
        )])),
        Err(CopilotError::TimedOut),
        Err(CopilotError::AuthRequired),
        Err(CopilotError::RateLimited {
            retry_after_seconds: Some(60),
        }),
        Ok(report(vec![snapshot(
            "premium_interactions",
            Some(300),
            Some(90),
            Some("70"),
            Some("2027-01-01T00:00:00Z"),
            false,
        )])),
    ]);
    let confirmed = Cell::new(false);
    let now = Cell::new(1_000_000i64);
    let (first, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(first.exit, RefreshExit::Success);
    assert_eq!(fake.calls(), 1);

    // 超时：保留旧指标与时间，状态 error + stale，历史/诊断只写安全类别。
    now.set(1_000_100);
    let (timeout, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(timeout.exit, RefreshExit::AllFailed);
    let value = report_json(&timeout.report);
    assert_eq!(value["accounts"][0]["status"], "error");
    assert_eq!(value["accounts"][0]["stale"], true);
    assert_eq!(value["accounts"][0]["last_success_unix"], 1_000_000);
    assert_eq!(
        value["accounts"][0]["metrics"][0]["remaining_percentage"],
        "80"
    );

    // 鉴权失败：needs_auth + stale，旧成功指标仍保留但摘要显示授权失效。
    now.set(1_000_200);
    let (auth, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(auth.exit, RefreshExit::AllFailed);
    let value = report_json(&auth.report);
    assert_eq!(value["accounts"][0]["status"], "needs_auth");
    assert_eq!(value["accounts"][0]["last_success_unix"], 1_000_000);
    let panel = agentmochi_cli::panel::build_panel(&root, now.get(), "");
    assert!(panel.rows[0].urgent);
    let summary = agentmochi_cli::summary::build_summary(&root, now.get());
    assert_eq!(summary.cells[0].text, "!授权失效");

    // 429：记录等待，手动刷新在等待期内不调用 runtime。
    now.set(1_000_300);
    let (limited, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(limited.exit, RefreshExit::AllFailed);
    assert_eq!(fake.calls(), 4);
    let (blocked, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(blocked.exit, RefreshExit::AllFailed);
    assert_eq!(fake.calls(), 4, "429 wait must block runtime launch");
    let schedule =
        agentmochi_cli::coordination::load_schedule(&root, Provider::GithubCopilot, 5).unwrap();
    assert!(schedule.manual_rate_limit_wait(now.get()).is_some());

    // 等待结束后恢复，成功覆盖失败状态与旧值。
    now.set(1_000_361);
    let (recovered, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(recovered.exit, RefreshExit::Success);
    let value = report_json(&recovered.report);
    assert_eq!(value["accounts"][0]["status"], "ok");
    assert_eq!(value["accounts"][0]["stale"], false);
    assert_eq!(
        value["accounts"][0]["metrics"][0]["remaining_percentage"],
        "70"
    );
    let _ = old_reset;
}

#[test]
fn copilot_missing_fields_are_not_zero_filled_and_path_is_validated_before_confirm() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = setup(tmp.path());
    let runtime = runtime_file(tmp.path());
    let fake = FakeCopilot::new([Ok(report(vec![snapshot(
        "premium_interactions",
        None,
        Some(3),
        None,
        None,
        false,
    )]))]);
    let confirmed = Cell::new(false);
    let now = Cell::new(1_000_000i64);
    let (outcome, _) = run_copilot(&root, &store, &runtime, &fake, &confirmed, &now);
    assert_eq!(outcome.exit, RefreshExit::Success);
    let value = report_json(&outcome.report);
    let metric = &value["accounts"][0]["metrics"][0];
    assert_eq!(metric["used_requests"], 3);
    assert!(metric["entitlement_requests"].is_null());
    assert!(metric["remaining_percentage"].is_null());
    assert!(metric["reset_at_unix"].is_null());
    assert_eq!(metric["unlimited"], false);
    let summary = agentmochi_cli::summary::build_summary(&root, now.get());
    assert_eq!(summary.cells[0].text, "未知");
    assert_eq!(summary.cells[0].tone, agentmochi_core::summary::Tone::Gray);

    // 错误文件名、相对路径、目录在确认与启动前拒绝。
    for bad in ["copilot-runtime.exe", tmp.path().to_str().unwrap()] {
        let fake = FakeCopilot::new([]);
        let confirmed = Cell::new(false);
        let outcome = run_refresh_ext(
            &root,
            &store,
            Some(5),
            None,
            Some(bad),
            &NoTransport,
            &|_| false,
            &|_, _| false,
            &|_, _| {
                confirmed.set(true);
                true
            },
            &NoCodex,
            &fake,
            &|| 1_000_000,
        )
        .unwrap();
        assert_eq!(outcome.exit, RefreshExit::AllFailed);
        assert_eq!(fake.calls(), 0);
        assert!(!confirmed.get());
    }
    assert!(matches!(
        validate_runtime_path("relative/copilot-runtime.exe"),
        Err(CopilotError::RelativePath)
    ));
}

#[test]
fn copilot_cli_noninteractive_refresh_denies_before_launching_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let appdata = tmp.path();
    let root = appdata.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store
        .update(|config| {
            config.accounts = vec![Account {
                id: 5,
                provider: Provider::GithubCopilot,
                alias: "工作".to_owned(),
                enabled: true,
            }];
        })
        .unwrap();
    let runtime = tmp.path().join("copilot-runtime.exe");
    fs::write(&runtime, b"not-executed").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", appdata)
        .args([
            "refresh",
            "5",
            "--copilot-runtime",
            runtime.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["accounts"][0]["status"], "cancelled");
    assert!(
        !root
            .join("snapshots")
            .join("github_copilot")
            .join("5.json")
            .exists()
    );
}
