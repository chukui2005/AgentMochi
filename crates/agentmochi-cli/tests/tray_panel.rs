//! 托盘面板、设置与刷新动作的离线测试：模拟传输与临时目录，不联网、不访问真实数据。

use agentmochi_adapters::{
    Transport, TransportError, TransportRequest, TransportResponse,
    endpoint::{DEEPSEEK_BALANCE_URL, GLM_QUOTA_URL, KIMI_BALANCE_URL, OPENROUTER_KEY_URL},
};
use agentmochi_cli::{
    claude::bridge_sample,
    coordination,
    monitor::MonitorService,
    panel::{build_panel, refresh_confirmation},
    quota::now_unix,
    summary::{load_preferences, run_command},
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
    settings::{Language, Settings, SettingsStore},
};
use agentmochi_windows::{Action, Detail, Panel, RefreshConsent, TrayBackground};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const KIMI_OK: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;

struct Mock {
    replies: Mutex<VecDeque<Result<TransportResponse, TransportError>>>,
    calls: Mutex<Vec<String>>,
    hook: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, Option<u64>, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(
                replies
                    .into_iter()
                    .map(|(status, retry_after_seconds, body)| {
                        Ok(TransportResponse {
                            status,
                            retry_after_seconds,
                            body: body.to_owned(),
                        })
                    })
                    .collect(),
            ),
            calls: Mutex::new(Vec::new()),
            hook: None,
        }
    }

    fn with_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls.lock().unwrap().push(request.url().to_owned());
        if let Some(hook) = &self.hook {
            hook();
        }
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(TransportError::Network))
    }
}

struct Gate {
    released: Mutex<bool>,
    release_cv: Condvar,
    entered: Mutex<bool>,
    entered_cv: Condvar,
}

impl Gate {
    fn new() -> Self {
        Self {
            released: Mutex::new(false),
            release_cv: Condvar::new(),
            entered: Mutex::new(false),
            entered_cv: Condvar::new(),
        }
    }

    fn block(&self) {
        {
            let mut entered = self.entered.lock().unwrap();
            *entered = true;
            self.entered_cv.notify_all();
        }
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.release_cv.wait(released).unwrap();
        }
    }

    fn wait_entered(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut entered = self.entered.lock().unwrap();
        while !*entered {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, _) = self.entered_cv.wait_timeout(entered, remaining).unwrap();
            entered = guard;
        }
        true
    }

    fn release(&self) {
        let mut released = self.released.lock().unwrap();
        *released = true;
        self.release_cv.notify_all();
    }
}

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.to_owned(),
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

#[test]
fn first_panel_signals_after_publish_and_respects_existing_preferences() {
    use agentmochi_core::summary::SummaryMode::Ball;
    for (command, visible) in [
        (&[][..], true),
        (&["hide"][..], false),
        (&["show"][..], true),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (_, root) = store_with(tmp.path(), vec![account(1, Provider::Kimi, "本地", true)]);
        if !command.is_empty() {
            run_command(&root, command).unwrap();
        }
        let mock = Arc::new(Mock::new([]));
        let mut service = MonitorService::with_transport(root, mock.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(!service.panel().summary.visible);
        service.start_with_first_panel(Box::new(move || tx.send(()).unwrap()));
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let panel = service.panel();
        assert_eq!(panel.preferences.mode, Ball);
        assert_eq!(panel.preferences.visible, visible);
        assert_eq!(panel.summary.visible, visible);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        service.stop();
        assert!(mock.calls().is_empty());
    }
}

fn save_secret(root: &Path, account: &Account, secret: &str) {
    AuthorizedCredential::request(root, account, |_| true)
        .unwrap()
        .save(|| Ok(secret.to_owned()))
        .unwrap();
}

fn write_snapshot(
    root: &Path,
    provider: Provider,
    id: u64,
    status: &str,
    last_success: Option<i64>,
    metrics: &str,
) {
    let path = root
        .join("snapshots")
        .join(agentmochi_cli::cache::provider_segment(provider))
        .join(format!("{id}.json"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let success = last_success
        .map(|value| value.to_string())
        .unwrap_or_else(|| "null".to_owned());
    fs::write(
        path,
        format!(
            r#"{{"schema_version":1,"provider":"{}","account_id":{id},"status":"{status}","last_success_unix":{success},"last_attempt_unix":1000,"metrics":[{metrics}]}}"#,
            agentmochi_cli::cache::provider_segment(provider)
        ),
    )
    .unwrap();
}

fn write_claude_sample(root: &Path, id: u64, observed: i64, windows: &str) {
    let dir = root.join("quota").join("claude");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{id}.json")),
        format!(
            r#"{{"schema_version":1,"account_id":{id},"observed_at_unix":{observed},"windows":[{windows}]}}"#
        ),
    )
    .unwrap();
}

fn wait_for(mut check: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    check()
}

fn by_id(panel: &Panel, id: u64) -> &Detail {
    panel.rows.iter().find(|row| row.account.id == id).unwrap()
}

fn refresh(service: &MonitorService, account: &Account) -> bool {
    assert!(wait_for(
        || service.menu_privacy() == Some(false) && !service.panel().rows.is_empty(),
        Duration::from_secs(5)
    ));
    let panel = service.panel();
    let row = by_id(&panel, account.id);
    assert_eq!(&row.account, account);
    let consent = RefreshConsent::for_row(row, panel.language).unwrap();
    service.dispatch(Action::Refresh(consent))
}

#[test]
fn panel_reads_summary_and_rows_together_and_keeps_rows_when_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let accounts = vec![
        account(1, Provider::Deepseek, "别名不应出现", true),
        account(2, Provider::ClaudeCode, "claude别名", true),
        account(3, Provider::Kimi, "kimi别名", true),
        account(4, Provider::Glm, "glm别名", true),
        account(5, Provider::Kimi, "禁用别名", false),
    ];
    let (_, root) = store_with(tmp.path(), accounts);
    write_snapshot(
        &root,
        Provider::Deepseek,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"23.456","granted":"3.2","topped_up":"20.256"}"#,
    );
    write_claude_sample(
        &root,
        2,
        now - 5,
        &format!(
            r#"{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"80"}},{{"limit_id":"seven_day","duration_minutes":10080,"reset_at_unix":{},"used_percent":"10"}}"#,
            now + 3_600,
            now + 86_400
        ),
    );
    write_snapshot(
        &root,
        Provider::Kimi,
        3,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"0"}"#,
    );
    write_snapshot(
        &root,
        Provider::Glm,
        4,
        "ok",
        Some(now),
        &format!(
            r#"{{"kind":"time_limit","percentage":"42","unit":3,"number":1,"reset_at_unix":{},"current_value":5,"total":10}}"#,
            now + 1_800
        ),
    );

    let panel = build_panel(&root, now, "提示");
    assert_eq!(panel.notice, "提示");
    assert!(panel.summary.visible);
    assert!(!panel.summary.cells.is_empty());
    let ids: Vec<u64> = panel.rows.iter().map(|row| row.account.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);

    let deepseek = &panel.rows[0];
    assert!(!deepseek.urgent);
    assert_eq!(deepseek.hover.readings.len(), 1);
    let balance = &deepseek.hover.readings[0];
    assert_eq!(balance.label, "余额");
    assert_eq!(balance.value, "¥23.456");
    assert!(balance.reset.is_empty());
    assert!(deepseek.hover.status.is_empty());
    let text = deepseek.lines.join("\n");
    assert!(text.contains("状态：正常"), "{text}");
    assert!(text.contains("采样：距今 0 秒"), "{text}");
    assert!(text.contains("可用余额：¥23.456"), "{text}");
    assert!(text.contains("赠金：¥3.2（已含在可用余额内）"), "{text}");
    assert!(
        text.contains("充值金：¥20.256（已含在可用余额内）"),
        "{text}"
    );
    let confirmation = deepseek.confirmation.as_deref().unwrap();
    assert!(
        confirmation.contains(DEEPSEEK_BALANCE_URL),
        "{confirmation}"
    );
    assert!(confirmation.contains("DPAPI"), "{confirmation}");
    assert!(confirmation.contains("仅本次授权"), "{confirmation}");

    let claude = &panel.rows[1];
    assert!(claude.urgent);
    let windows = &claude.hover.readings;
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].label, "5 小时");
    assert_eq!(windows[0].value, "剩余 20%");
    assert_eq!(windows[0].reset, "1 小时后重置");
    assert_eq!(windows[1].label, "7 天");
    assert_eq!(windows[1].value, "剩余 90%");
    assert_eq!(windows[1].reset, "1 天后重置");
    assert!(!claude.hover.status.is_empty());
    let text = claude.lines.join("\n");
    assert!(text.contains("采样：距今 5 秒"), "{text}");
    assert!(text.contains("5 小时窗口：剩余 20%（已用 80%）"), "{text}");
    assert!(text.contains("5 小时窗口重置倒计时：1 小时"), "{text}");
    assert!(text.contains("7 天窗口：剩余 90%（已用 10%）"), "{text}");
    let confirmation = claude.confirmation.as_deref().unwrap();
    assert!(confirmation.contains("不联网"), "{confirmation}");
    assert!(confirmation.contains("不读取凭据"), "{confirmation}");
    assert!(confirmation.contains("仅本次授权"), "{confirmation}");
    assert!(!confirmation.contains("https://"), "{confirmation}");

    let kimi = &panel.rows[2];
    assert!(kimi.urgent);
    assert_eq!(kimi.hover.status, "耗尽");
    assert_eq!(kimi.hover.readings[0].value, "¥0");
    assert!(kimi.lines.join("\n").contains("可用余额：¥0"));

    let glm = &panel.rows[3];
    assert!(!glm.urgent);
    assert!(glm.hover.readings.is_empty());
    assert_eq!(glm.hover.status, "剩余比例未知");
    let text = glm.lines.join("\n");
    assert!(
        text.contains("原始百分比：42%（服务原始值，方向未实测，不推算剩余）"),
        "{text}"
    );
    assert!(!text.contains("58"), "{text}");
    assert!(text.contains("时间限额重置倒计时：30 分"), "{text}");
    assert!(text.contains("时间限额当前值：5"), "{text}");

    // Saving English must update the actual cached metrics as well as the window chrome.
    let english = agentmochi_cli::panel::build_panel_with_settings(
        &root,
        now,
        "",
        &agentmochi_core::settings::Settings {
            language: agentmochi_core::settings::Language::EnUs,
            ..Default::default()
        },
    );
    let readings: Vec<_> = english.rows.iter().map(|r| r.lines.join("\n")).collect();
    let short = &english.rows[1].hover.readings;
    assert_eq!(short[0].label, "5h");
    assert_eq!(short[0].value, "20% left");
    assert_eq!(short[0].reset, "Resets in 1h");
    assert_eq!(short[1].reset, "Resets in 1d");
    assert!(readings[0].contains("Available balance: ¥23.456"));
    assert!(readings[0].contains("Granted: ¥3.2 (included in available balance)"));
    assert!(readings[1].contains("5-hour window: 20% left (80% used)"));
    assert!(readings[1].contains("5-hour window resets in: 1h"));
    assert!(readings[1].contains("7-day window: 90% left (10% used)"));
    assert!(readings[2].contains("Available balance: ¥0"));
    assert!(readings[3].contains("Time limit raw percentage: 42%"));
    assert!(!readings[3].contains("58%"));
    for line in &readings {
        assert!(
            !line.contains(['：', '余', '窗', '时', '已', '赠']),
            "{line}"
        );
    }

    for row in &panel.rows {
        let text = row.lines.join("\n");
        for alias in [
            "别名不应出现",
            "claude别名",
            "kimi别名",
            "glm别名",
            "禁用别名",
        ] {
            assert!(!text.contains(alias), "{text}");
        }
        assert!(!text.contains("available"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }

    // 隐藏摘要时仍可取全部启用账号明细，且摘要为空。
    run_command(&root, &["hide"]).unwrap();
    let hidden = build_panel(&root, now, "");
    assert!(!hidden.summary.visible);
    assert!(hidden.summary.cells.is_empty());
    assert_eq!(
        hidden
            .rows
            .iter()
            .map(|row| row.account.id)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn hover_suppresses_untrusted_values_but_keeps_the_detail() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(tmp.path(), vec![account(1, Provider::Kimi, "测试", true)]);
    let old = r#"{"kind":"balance","currency":"CNY","available":"14.02"}"#;
    for (status, last, metrics, expected) in [
        ("ok", Some(now - 86400), old, "数据已过期"),
        ("needs_auth", Some(now), old, "授权失效"),
        ("needs_auth", None, "", "需要授权"),
        ("error", None, "", "读取失败"),
    ] {
        write_snapshot(&root, Provider::Kimi, 1, status, last, metrics);
        let row = &build_panel(&root, now, "").rows[0];
        assert_eq!(row.hover.status, expected);
        assert!(row.hover.readings.is_empty());
        if last.is_some() {
            assert!(row.lines.join("\n").contains("¥14.02"));
        }
    }
}

#[test]
fn key_hover_shows_the_exact_allowance_instead_of_a_recurring_fraction() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Openrouter, "测试", true)],
    );
    write_snapshot(
        &root,
        Provider::Openrouter,
        1,
        "ok",
        Some(now),
        r#"{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"3","remaining":"1","used":"2","reset":"monthly"}"#,
    );
    let panel = build_panel(&root, now, "");
    let values = &panel.rows[0].hover.readings;
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].label, "Key 剩余");
    assert_eq!(values[0].value, "$1");
    assert!(values[0].reset.is_empty());
}

#[test]
fn hover_orders_windows_by_duration_and_never_counts_down_past_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "测试", true)],
    );
    write_claude_sample(
        &root,
        1,
        now,
        &format!(
            r#"{{"limit_id":"seven_day","duration_minutes":10080,"reset_at_unix":{},"used_percent":"80"}},{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"0.25"}}"#,
            now + 80,
            now + 30
        ),
    );
    let before = build_panel(&root, now, "");
    let values = &before.rows[0].hover.readings;
    assert_eq!(values[0].label, "5 小时");
    assert_eq!(values[0].value, "剩余 99.75%");
    assert_eq!(values[0].reset, "不到 1 分钟后重置");
    assert_eq!(values[1].label, "7 天");
    assert_eq!(before.rows[0].hover.primary, 1);
    let after = build_panel(&root, now + 30, "");
    assert_eq!(after.rows[0].hover.readings.len(), 1);
    assert_eq!(after.rows[0].hover.primary, 0);
    assert_eq!(after.rows[0].hover.readings[0].label, "7 天");
    let expired = build_panel(&root, now + 80, "");
    assert!(expired.rows[0].hover.readings.is_empty());
    assert_eq!(expired.rows[0].hover.status, "等待新读数");
}

#[test]
fn row_urgency_matches_core_single_account_judgement() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let accounts = vec![
        account(1, Provider::ClaudeCode, "一", true),
        account(2, Provider::ClaudeCode, "二", true),
        account(3, Provider::ClaudeCode, "三", true),
        account(4, Provider::Deepseek, "四", true),
    ];
    let (_, root) = store_with(tmp.path(), accounts);
    write_claude_sample(
        &root,
        1,
        now,
        &format!(
            r#"{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"79.9"}}"#,
            now + 3_600
        ),
    );
    write_claude_sample(
        &root,
        2,
        now,
        &format!(
            r#"{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"80"}}"#,
            now + 3_600
        ),
    );
    write_claude_sample(
        &root,
        3,
        now - 1_000,
        &format!(
            r#"{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"95"}}"#,
            now + 3_600
        ),
    );
    write_snapshot(
        &root,
        Provider::Deepseek,
        4,
        "needs_auth",
        Some(now - 500),
        r#"{"kind":"balance","currency":"CNY","available":"1"}"#,
    );
    let panel = build_panel(&root, now, "");
    let urgent: Vec<bool> = panel.rows.iter().map(|row| row.urgent).collect();
    // 20.1% 不告急；20% 告急；过期样本不告急；曾成功后授权失效告急。
    assert_eq!(urgent, vec![false, true, false, true]);
}

#[test]
fn confirmation_states_fixed_targets_credentials_and_guidance() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let accounts = vec![
        account(1, Provider::Deepseek, "一", true),
        account(2, Provider::Kimi, "二", true),
        account(3, Provider::Openrouter, "三", true),
        account(4, Provider::Glm, "四", true),
        account(5, Provider::ClaudeCode, "五", true),
        account(6, Provider::Codex, "六", true),
        account(7, Provider::Cursor, "七", true),
        account(8, Provider::GithubCopilot, "八", true),
        account(9, Provider::Siliconflow, "九", true),
    ];
    let (_, root) = store_with(tmp.path(), accounts);
    let panel = build_panel(&root, now, "");
    let english = agentmochi_cli::panel::build_panel_with_settings(
        &root,
        now,
        "",
        &Settings {
            language: Language::EnUs,
            ..Default::default()
        },
    );
    for (id, url, scope) in [
        (1, DEEPSEEK_BALANCE_URL, "Account balance"),
        (2, KIMI_BALANCE_URL, "Account balance"),
        (3, OPENROUTER_KEY_URL, "API key limit"),
        (4, GLM_QUOTA_URL, "Coding Plan quota"),
    ] {
        let prompt = by_id(&english, id).confirmation.as_deref().unwrap();
        assert!(
            prompt.contains(url) && prompt.contains(scope) && prompt.contains("one online query")
        );
        let confirmation = by_id(&panel, id).confirmation.as_deref().unwrap();
        assert!(confirmation.contains(url), "{confirmation}");
        assert!(confirmation.contains("DPAPI"), "{confirmation}");
        assert!(confirmation.contains("仅本次授权"), "{confirmation}");
        assert!(
            confirmation.contains("不写入后台监控授权"),
            "{confirmation}"
        );
    }
    let claude = by_id(&panel, 5).confirmation.as_deref().unwrap();
    assert!(claude.contains("不联网"), "{claude}");
    assert!(claude.contains("不读取凭据"), "{claude}");
    assert!(claude.contains("仅本次授权"), "{claude}");
    assert!(by_id(&panel, 6).confirmation.is_none());
    assert!(by_id(&panel, 6).lines.join("\n").contains("连接与授权"));
    assert!(
        !by_id(&panel, 6)
            .lines
            .join("\n")
            .contains("agentmochi refresh")
    );
    assert!(by_id(&panel, 7).confirmation.is_none());
    assert!(by_id(&panel, 7).lines.join("\n").contains("团队 Admin API"));
    assert!(by_id(&panel, 8).confirmation.is_none());
    assert!(
        by_id(&panel, 8)
            .lines
            .join("\n")
            .contains("copilot-runtime.exe")
    );
    assert!(by_id(&panel, 8).lines.join("\n").contains("连接与授权"));
    assert!(by_id(&panel, 9).confirmation.is_none());
    assert!(by_id(&panel, 9).lines.join("\n").contains("2026-08-14"));
    assert!(refresh_confirmation(&by_id(&panel, 1).account).is_some());
    assert!(refresh_confirmation(&by_id(&panel, 6).account).is_none());
}

#[test]
fn refresh_revalidates_the_displayed_scope_before_enqueue_and_before_io() {
    let tmp = tempfile::tempdir().unwrap();
    let first = account(1, Provider::Kimi, "A", true);
    let second = account(2, Provider::Deepseek, "B", true);
    let (_, root) = store_with(tmp.path(), vec![first.clone(), second.clone()]);
    save_secret(&root, &first, "test-one");
    save_secret(&root, &second, "test-two");
    let gate = Arc::new(Gate::new());
    let block = gate.clone();
    let mock = Arc::new(Mock::new([(200, None, KIMI_OK)]).with_hook(move || block.block()));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    service.start();
    let timeout = Duration::from_secs(5);
    assert!(wait_for(
        || service.menu_privacy() == Some(false) && service.panel().rows.len() == 2,
        timeout
    ));
    let snapshot = service.snapshot();
    let lang = snapshot.panel.language;
    let one = by_id(&snapshot.panel, first.id);
    let two = by_id(&snapshot.panel, second.id);
    let review = |row| RefreshConsent::for_row(row, lang).unwrap();
    assert!(review(two).verify(&snapshot, None).is_none());
    assert!(review(two).verify(&snapshot, Some(true)).is_none());
    let mut old = two.clone();
    old.confirmation = Some("scope changed".into());
    assert!(!service.dispatch(Action::Refresh(review(&old))));
    let different_language = RefreshConsent::for_row(two, Language::EnUs).unwrap();
    assert!(!service.dispatch(Action::Refresh(different_language)));
    assert!(service.dispatch(Action::Refresh(review(one))));
    assert!(gate.wait_entered(timeout));
    let queued = service.dispatch(Action::Refresh(review(two)));
    SettingsStore::new(&root).set_privacy(true).unwrap();
    gate.release();
    assert!(queued);
    assert!(wait_for(
        || service.panel().notice.contains("重新确认刷新"),
        timeout
    ));
    service.stop();
    assert_eq!(mock.calls().len(), 1);
}

#[test]
fn panel_rechecks_settings_after_waiting_for_the_account_lock() {
    use agentmochi_cli::{
        cache,
        query::{KeyQueryContext, QueryAuthorization, query_key_account},
    };
    use agentmochi_core::scheduler::{AccountSchedule, AttemptOutcome};
    const NOW: i64 = 1000;
    enum OtherRefresh {
        None,
        Shared,
        Limited,
    }
    for (change_language, other) in [
        (false, OtherRefresh::None),
        (true, OtherRefresh::None),
        (false, OtherRefresh::Shared),
        (true, OtherRefresh::Limited),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let item = account(1, Provider::Kimi, "A", true);
        let (store, root) = store_with(tmp.path(), vec![item.clone()]);
        let config = store.load().unwrap();
        save_secret(&root, &item, "fixture-key");
        let mock = Mock::new([(200, None, KIMI_OK)]);
        let settings = SettingsStore::new(&root);
        let (confirmed, waiting) = std::sync::mpsc::channel();
        let arrived_ns = coordination::now_ns();
        let mut expected_schedule = None;
        let outcome = std::thread::scope(|scope| {
            let lock = cache::lock_account(&root, item.provider, item.id).unwrap();
            let worker = scope.spawn(|| {
                query_key_account(KeyQueryContext {
                    root: &root,
                    store: &store,
                    config: &config,
                    account: &item,
                    transport: &mock,
                    authorization: QueryAuthorization::Panel {
                        language: Language::ZhCn,
                        confirm: &|candidate| {
                            confirmed.send(()).unwrap();
                            candidate == &item
                        },
                    },
                    now: &|| NOW,
                    arrived_ns,
                })
            });
            let ready = waiting.recv_timeout(Duration::from_secs(5));
            // The current owner can publish a reusable result or a 429 before it unlocks.
            match other {
                OtherRefresh::None => {}
                OtherRefresh::Shared => {
                    let result = coordination::QueryResult {
                        status: "ok".into(),
                        stale: false,
                        last_success_unix: Some(NOW),
                        metrics: vec![
                            serde_json::from_str(
                                r#"{"kind":"balance","currency":"CNY","available":"8"}"#,
                            )
                            .unwrap(),
                        ],
                    };
                    let fingerprint = coordination::config_fingerprint(&config);
                    coordination::write_result(
                        &root,
                        item.provider,
                        item.id,
                        0,
                        &fingerprint,
                        &result,
                    )
                    .unwrap();
                    assert_eq!(
                        coordination::reusable_result(
                            &root,
                            item.provider,
                            item.id,
                            0,
                            &fingerprint,
                            arrived_ns
                        ),
                        Some(result)
                    );
                }
                OtherRefresh::Limited => {
                    let mut schedule = AccountSchedule::new(0, config.refresh_seconds, NOW);
                    schedule.record(
                        NOW,
                        AttemptOutcome::RateLimited {
                            retry_after_seconds: Some(60),
                        },
                        0,
                    );
                    assert!(schedule.manual_rate_limit_wait(NOW).is_some());
                    coordination::save_schedule(&root, item.provider, item.id, &schedule).unwrap();
                    expected_schedule = Some(schedule);
                }
            }
            let updated = if change_language {
                settings.save(&Settings {
                    language: Language::EnUs,
                    ..Default::default()
                })
            } else {
                settings.set_privacy(true)
            };
            drop(lock);
            ready.unwrap();
            updated.unwrap();
            worker.join().unwrap()
        });
        assert!(waiting.try_recv().is_err());
        assert_eq!(outcome.result.status, "cancelled");
        assert!(mock.calls().is_empty());
        assert!(cache::read_snapshot(&root, item.provider, item.id).is_none());
        assert_eq!(
            coordination::load_schedule(&root, item.provider, item.id),
            expected_schedule
        );
    }
}

#[test]
fn english_panel_refresh_localizes_the_result_and_safe_remedy() {
    use agentmochi_windows::connections::State;
    let tmp = tempfile::tempdir().unwrap();
    let ok = account(1, Provider::Kimi, "A", true);
    let denied = account(2, Provider::Deepseek, "B", true);
    let (_, root) = store_with(tmp.path(), vec![ok.clone(), denied.clone()]);
    save_secret(&root, &ok, "fixture-one");
    save_secret(&root, &denied, "fixture-two");
    SettingsStore::new(&root)
        .save(&Settings {
            language: Language::EnUs,
            ..Default::default()
        })
        .unwrap();
    let mock = Arc::new(Mock::new([
        (200, None, KIMI_OK),
        (403, None, "private-response"),
    ]));
    let mut service = MonitorService::with_transport(root, mock);
    service.start();
    let timeout = Duration::from_secs(5);
    assert!(refresh(&service, &ok));
    assert!(wait_for(
        || service.panel().notice == "Account #1 · Refresh complete",
        timeout
    ));
    assert!(refresh(&service, &denied));
    let failure = format!(
        "Account #2 · Refresh failed. {}",
        State::Forbidden.label(true)
    );
    assert!(wait_for(|| service.panel().notice == failure, timeout));
    service.stop();
}

#[test]
fn settings_apply_while_refresh_is_slow_and_duplicate_clicks_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let kimi = account(1, Provider::Kimi, "一", true);
    let deepseek = account(2, Provider::Deepseek, "二", true);
    let (_, root) = store_with(tmp.path(), vec![kimi.clone(), deepseek]);
    save_secret(&root, &kimi, "secret-1");
    write_snapshot(
        &root,
        Provider::Kimi,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"8"}"#,
    );

    let gate = Arc::new(Gate::new());
    let hook_gate = Arc::clone(&gate);
    let mock = Arc::new(Mock::new([(200, None, KIMI_OK)]).with_hook(move || hook_gate.block()));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(wait_for(
        || TrayBackground::panel(&service).rows.len() == 2,
        Duration::from_secs(5)
    ));
    assert!(TrayBackground::panel(&service).summary.visible);

    assert!(refresh(&service, &kimi));
    assert!(gate.wait_entered(Duration::from_secs(5)));
    // 连点同一账号被拒绝且给出提示。
    assert!(!refresh(&service, &kimi));
    assert!(wait_for(
        || TrayBackground::panel(&service).notice.contains("正在刷新"),
        Duration::from_secs(2)
    ));

    // 慢请求期间设置（尤其隐藏）立即生效，不被刷新阻塞。
    let start = Instant::now();
    assert!(TrayBackground::dispatch(&service, Action::Visible(false)));
    assert!(wait_for(
        || !TrayBackground::panel(&service).summary.visible,
        Duration::from_secs(2)
    ));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!load_preferences(&root).visible);
    assert_eq!(TrayBackground::panel(&service).rows.len(), 2);

    // 置顶最多两家且不替换现有置顶。
    assert!(TrayBackground::dispatch(
        &service,
        Action::Pin(Provider::Kimi, true)
    ));
    assert!(TrayBackground::dispatch(
        &service,
        Action::Pin(Provider::Deepseek, true)
    ));
    assert!(TrayBackground::dispatch(
        &service,
        Action::Pin(Provider::Glm, true)
    ));
    assert!(wait_for(
        || TrayBackground::panel(&service)
            .notice
            .contains("最多置顶两家服务"),
        Duration::from_secs(2)
    ));
    assert_eq!(
        load_preferences(&root).pins,
        vec![Provider::Kimi, Provider::Deepseek]
    );
    assert!(TrayBackground::dispatch(
        &service,
        Action::Pin(Provider::Kimi, false)
    ));
    assert!(wait_for(
        || load_preferences(&root).pins == vec![Provider::Deepseek],
        Duration::from_secs(2)
    ));

    // 修改告急优先不会覆盖现有置顶偏好。
    assert!(TrayBackground::dispatch(&service, Action::Urgent(false)));
    assert!(wait_for(
        || {
            let preferences = load_preferences(&root);
            preferences.pins == [Provider::Deepseek] && !preferences.urgent_first
        },
        Duration::from_secs(2)
    ));

    // 释放慢请求：只发生一次网络调用，刷新完成。
    gate.release();
    assert!(wait_for(
        || TrayBackground::panel(&service).notice.contains("刷新完成"),
        Duration::from_secs(5)
    ));
    assert_eq!(mock.calls().len(), 1);
    assert!(root.join("snapshots").join("kimi").join("1.json").exists());

    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn refresh_dispatches_single_account_and_writes_no_monitor_authorization() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi, "一", true);
    let deepseek = account(2, Provider::Deepseek, "二", true);
    let (_, root) = store_with(tmp.path(), vec![kimi.clone(), deepseek]);
    save_secret(&root, &kimi, "secret-1");
    let mock = Arc::new(Mock::new([(200, None, KIMI_OK)]));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(refresh(&service, &kimi));
    assert!(wait_for(
        || TrayBackground::panel(&service).notice.contains("刷新完成"),
        Duration::from_secs(5)
    ));
    let calls = mock.calls();
    assert_eq!(calls, vec![KIMI_BALANCE_URL.to_owned()]);
    assert!(root.join("snapshots").join("kimi").join("1.json").exists());
    assert!(
        !root
            .join("snapshots")
            .join("deepseek")
            .join("2.json")
            .exists()
    );
    assert!(!root.join("monitor").join("authorizations.json").exists());
    assert!(coordination::load_authorizations(&root).is_empty());
    assert!(wait_for(
        || TrayBackground::panel(&service).rows[0]
            .lines
            .join("\n")
            .contains("可用余额：¥10"),
        Duration::from_secs(5)
    ));
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn refresh_rechecks_full_account_and_rejects_rebinding_before_access() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let kimi = account(1, Provider::Kimi, "一", true);
    let deepseek = account(2, Provider::Deepseek, "旧名", true);
    let rebind = account(3, Provider::Kimi, "三", true);
    let (store, root) = store_with(
        tmp.path(),
        vec![kimi.clone(), deepseek.clone(), rebind.clone()],
    );
    save_secret(&root, &kimi, "secret-1");
    write_snapshot(
        &root,
        Provider::Kimi,
        1,
        "ok",
        Some(now),
        r#"{"kind":"balance","currency":"CNY","available":"8"}"#,
    );
    let gate = Arc::new(Gate::new());
    let hook_gate = Arc::clone(&gate);
    let mock = Arc::new(Mock::new([(200, None, KIMI_OK)]).with_hook(move || hook_gate.block()));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(wait_for(
        || TrayBackground::panel(&service).rows.len() == 3,
        Duration::from_secs(5)
    ));
    assert!(refresh(&service, &kimi));
    assert!(gate.wait_entered(Duration::from_secs(5)));
    assert!(refresh(&service, &deepseek));
    assert!(refresh(&service, &rebind));
    // 排队期间：账号 #2 改名，账号 #3 的 ID 改绑为 Claude。
    store
        .update(|config| {
            config.accounts[1].alias = "新名".into();
            config.accounts[2].provider = Provider::ClaudeCode;
        })
        .unwrap();
    gate.release();
    assert!(wait_for(
        || TrayBackground::panel(&service)
            .notice
            .contains("账号 #3 已变更或未启用"),
        Duration::from_secs(5)
    ));
    assert_eq!(mock.calls().len(), 1);
    assert!(
        !root
            .join("snapshots")
            .join("deepseek")
            .join("2.json")
            .exists()
    );
    assert!(
        !root
            .join("snapshots")
            .join("claude_code")
            .join("3.json")
            .exists()
    );
    assert!(!root.join("quota").join("claude").join("3.json").exists());
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn claude_refresh_reads_local_sample_without_transport() {
    let tmp = tempfile::tempdir().unwrap();
    let claude = account(1, Provider::ClaudeCode, "一", true);
    let (store, root) = store_with(tmp.path(), vec![claude.clone()]);
    let sample = r#"{"rate_limits":{"five_hour":{"used_percentage":50,"resets_at":4000003600}}}"#;
    let mut input = sample.as_bytes();
    assert!(bridge_sample(&root, &store, 1, &mut input, now_unix()));
    let mock = Arc::new(Mock::new([]));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(refresh(&service, &claude));
    assert!(wait_for(
        || TrayBackground::panel(&service).notice.contains("刷新完成"),
        Duration::from_secs(5)
    ));
    assert!(mock.calls().is_empty());
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn key_refresh_notices_show_safe_remedies_without_changing_cli_json() {
    use agentmochi_windows::connections::State;

    let tmp = tempfile::tempdir().unwrap();
    let accounts = [
        account(1, Provider::Deepseek, "private-1", true),
        account(2, Provider::Openrouter, "private-2", true),
        account(3, Provider::Kimi, "private-3", true),
        account(4, Provider::Glm, "private-4", true),
    ];
    let (store, root) = store_with(tmp.path(), accounts.to_vec());
    for item in &accounts {
        save_secret(&root, item, "fictional-secret");
    }
    let mock = Arc::new(Mock::new([
        (401, None, "private-response"),
        (403, None, "private-response"),
        (
            200,
            None,
            r#"{"status":false,"message":"private-response"}"#,
        ),
        (200, None, "private-response"),
    ]));
    mock.replies
        .lock()
        .unwrap()
        .push_back(Err(TransportError::Timeout));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    for (item, prefix, state) in [
        (&accounts[0], "需要重新授权", State::Auth),
        (&accounts[1], "刷新失败", State::Forbidden),
        (&accounts[2], "刷新失败", State::Rejected),
        (&accounts[3], "刷新失败", State::NoReading),
        (&accounts[3], "刷新失败", State::Timeout),
        (&accounts[3], "刷新失败", State::Network),
    ] {
        assert!(refresh(&service, item));
        let expected = format!("账号 #{} {prefix}。{}", item.id, state.label(false));
        assert!(wait_for(
            || service.panel().notice == expected,
            Duration::from_secs(5)
        ));
    }
    service.stop();
    assert_eq!(mock.calls().len(), 6);
    assert!(coordination::load_authorizations(&root).is_empty());

    let outcome = agentmochi_cli::refresh::run_refresh(
        &root,
        &store,
        Some(2),
        None,
        &Mock::new([(403, None, "private-response")]),
        &|_| true,
        &|_, _| false,
        &agentmochi_cli::codex::StdCodexFactory,
        &now_unix,
    )
    .unwrap();
    let report = serde_json::to_value(&outcome.report).unwrap();
    let row = &report["accounts"][0];
    assert_eq!(row["status"], "error");
    assert!(row.get("reason").is_none());
    assert!(row.get("issue").is_none());
}

#[test]
fn refresh_does_not_bypass_persisted_rate_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi, "一", true);
    let (_, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    let mock = Arc::new(Mock::new([(429, Some(60), ""), (200, None, KIMI_OK)]));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(refresh(&service, &kimi));
    assert!(wait_for(
        || {
            let notice = TrayBackground::panel(&service).notice;
            notice.contains("刷新失败") && notice.contains("限流")
        },
        Duration::from_secs(5)
    ));
    let schedule = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert!(schedule.manual_rate_limit_wait(now_unix()).is_some());
    assert!(refresh(&service, &kimi));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(mock.calls().len(), 1);
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}

#[test]
fn wide_balance_uses_only_the_trusted_selected_account_and_honors_privacy() {
    use agentmochi_core::summary::IndicatorStyle;
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::Kimi, "never-on-taskbar", true)],
    );
    let mut preferences = agentmochi_cli::summary::load_preferences(&root);
    preferences.indicator_style = IndicatorStyle::Progress;
    agentmochi_cli::summary::save_preferences(&root, &preferences).unwrap();
    for (value, expected) in [("12.3", "¥12.30"), ("0", "¥0.00"), ("23.456", "¥23.46")] {
        let metric = format!(r#"{{"kind":"balance","currency":"CNY","available":"{value}"}}"#);
        write_snapshot(&root, Provider::Kimi, 1, "ok", Some(now), &metric);
        let panel = build_panel(&root, now, "");
        assert_eq!(panel.indicators[0].amount.as_deref(), Some(expected));
        assert_eq!(panel.summary.cells[0].percent, None);
        let private = agentmochi_core::settings::Settings {
            privacy: true,
            ..Default::default()
        };
        assert!(
            agentmochi_cli::panel::build_panel_with_settings(&root, now, "", &private).indicators
                [0]
            .amount
            .is_none()
        );
        assert!(
            build_panel(&root, now + 86400, "").indicators[0]
                .amount
                .is_none()
        );
        write_snapshot(&root, Provider::Kimi, 1, "needs_auth", Some(now), &metric);
        assert!(build_panel(&root, now, "").indicators[0].amount.is_none());
    }
}

#[test]
fn private_percentage_distinguishes_low_remaining_from_zero_and_one() {
    let tmp = tempfile::tempdir().unwrap();
    let now = now_unix();
    let (_, root) = store_with(
        tmp.path(),
        vec![account(1, Provider::ClaudeCode, "private-alias", true)],
    );
    let private = agentmochi_core::settings::Settings {
        privacy: true,
        ..Default::default()
    };
    for (used, label) in [("99.8", "<1%"), ("99", "1%"), ("100", "0%")] {
        write_claude_sample(
            &root,
            1,
            now,
            &format!(
                r#"{{"limit_id":"five_hour","duration_minutes":300,"reset_at_unix":{},"used_percent":"{used}"}}"#,
                now + 3600,
            ),
        );
        let panel = agentmochi_cli::panel::build_panel_with_settings(&root, now, "", &private);
        assert_eq!(panel.summary.cells[0].text, label);
        assert!(panel.indicators[0].amount.is_none());
    }
}
