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
};
use agentmochi_windows::{Action, TrayBackground};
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
    replies: Mutex<VecDeque<(u16, Option<u64>, &'static str)>>,
    calls: Mutex<Vec<String>>,
    hook: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Mock {
    fn new(replies: impl IntoIterator<Item = (u16, Option<u64>, &'static str)>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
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
    assert!(kimi.lines.join("\n").contains("可用余额：¥0"));

    let glm = &panel.rows[3];
    assert!(!glm.urgent);
    let text = glm.lines.join("\n");
    assert!(
        text.contains("原始百分比：42%（服务原始值，方向未实测，不推算剩余）"),
        "{text}"
    );
    assert!(!text.contains("58"), "{text}");
    assert!(text.contains("时间限额重置倒计时：30 分"), "{text}");
    assert!(text.contains("时间限额当前值：5"), "{text}");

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
    let by_id = |id: u64| panel.rows.iter().find(|row| row.account.id == id).unwrap();
    for (id, url) in [
        (1, DEEPSEEK_BALANCE_URL),
        (2, KIMI_BALANCE_URL),
        (3, OPENROUTER_KEY_URL),
        (4, GLM_QUOTA_URL),
    ] {
        let confirmation = by_id(id).confirmation.as_deref().unwrap();
        assert!(confirmation.contains(url), "{confirmation}");
        assert!(confirmation.contains("DPAPI"), "{confirmation}");
        assert!(confirmation.contains("仅本次授权"), "{confirmation}");
        assert!(
            confirmation.contains("不写入后台监控授权"),
            "{confirmation}"
        );
    }
    let claude = by_id(5).confirmation.as_deref().unwrap();
    assert!(claude.contains("不联网"), "{claude}");
    assert!(claude.contains("不读取凭据"), "{claude}");
    assert!(claude.contains("仅本次授权"), "{claude}");
    assert!(by_id(6).confirmation.is_none());
    assert!(by_id(6).lines.join("\n").contains("agentmochi refresh"));
    assert!(by_id(7).confirmation.is_none());
    assert!(by_id(7).lines.join("\n").contains("团队 Admin API"));
    assert!(by_id(8).confirmation.is_none());
    assert!(by_id(8).lines.join("\n").contains("--copilot-runtime"));
    assert!(by_id(9).confirmation.is_none());
    assert!(by_id(9).lines.join("\n").contains("2026-08-14"));
    assert!(refresh_confirmation(&by_id(1).account).is_some());
    assert!(refresh_confirmation(&by_id(6).account).is_none());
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

    assert!(TrayBackground::dispatch(
        &service,
        Action::Refresh(kimi.clone())
    ));
    assert!(gate.wait_entered(Duration::from_secs(5)));
    // 连点同一账号被拒绝且给出提示。
    assert!(!TrayBackground::dispatch(
        &service,
        Action::Refresh(kimi.clone())
    ));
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

    // 格数与告急开关即时更新；非法格数不改动偏好。
    assert!(TrayBackground::dispatch(&service, Action::Slots(2)));
    assert!(TrayBackground::dispatch(&service, Action::Urgent(false)));
    assert!(wait_for(
        || {
            let preferences = load_preferences(&root);
            preferences.slots == 2 && !preferences.urgent_first
        },
        Duration::from_secs(2)
    ));
    assert!(TrayBackground::dispatch(&service, Action::Slots(4)));
    assert!(wait_for(
        || TrayBackground::panel(&service)
            .notice
            .contains("格数只能是 2 或 3"),
        Duration::from_secs(2)
    ));
    assert_eq!(load_preferences(&root).slots, 2);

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
    assert!(TrayBackground::dispatch(&service, Action::Refresh(kimi)));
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
    assert!(TrayBackground::dispatch(
        &service,
        Action::Refresh(kimi.clone())
    ));
    assert!(gate.wait_entered(Duration::from_secs(5)));
    assert!(TrayBackground::dispatch(
        &service,
        Action::Refresh(deepseek.clone())
    ));
    assert!(TrayBackground::dispatch(
        &service,
        Action::Refresh(rebind.clone())
    ));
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
    assert!(TrayBackground::dispatch(&service, Action::Refresh(claude)));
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
fn refresh_does_not_bypass_persisted_rate_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let kimi = account(1, Provider::Kimi, "一", true);
    let (_, root) = store_with(tmp.path(), vec![kimi.clone()]);
    save_secret(&root, &kimi, "secret-1");
    let mock = Arc::new(Mock::new([(429, Some(60), ""), (200, None, KIMI_OK)]));
    let mut service = MonitorService::with_transport(root.clone(), mock.clone());
    TrayBackground::start(&mut service);
    assert!(TrayBackground::dispatch(
        &service,
        Action::Refresh(kimi.clone())
    ));
    assert!(wait_for(
        || TrayBackground::panel(&service).notice.contains("刷新失败"),
        Duration::from_secs(5)
    ));
    let schedule = coordination::load_schedule(&root, Provider::Kimi, 1).unwrap();
    assert!(schedule.manual_rate_limit_wait(now_unix()).is_some());
    assert!(TrayBackground::dispatch(&service, Action::Refresh(kimi)));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(mock.calls().len(), 1);
    let stop_start = Instant::now();
    service.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(3));
}
