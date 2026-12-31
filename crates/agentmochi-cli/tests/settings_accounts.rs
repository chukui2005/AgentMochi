//! v0.0.10 设置、导入导出与多账号管理的离线回归：临时目录、虚构数据。

use agentmochi_cli::{
    accounts,
    cache::{self, Snapshot, SnapshotStatus, WriteOutcome},
    claude,
    coordination::{self, Authorization},
    monitor, records,
    settings::{self, apply_import, apply_settings_form, export_to_file},
};
use agentmochi_core::summary::Preferences;
use agentmochi_core::{
    accounts::AccountIdStore,
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
    settings::{Language, Settings, SettingsForm, SettingsStore, SkinChoice},
};
use std::{fs, path::Path, process::Command};

fn account(id: u64, provider: Provider, alias: &str, enabled: bool) -> Account {
    Account {
        id,
        provider,
        alias: alias.to_owned(),
        enabled,
    }
}

fn run_cli(appdata: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", appdata)
        .args(args)
        .output()
        .unwrap()
}

fn init_store(root: &Path, accounts: Vec<Account>) -> ConfigStore {
    let store = ConfigStore::new(root);
    store.init().unwrap();
    store.update(|config| config.accounts = accounts).unwrap();
    store
}

fn save_secret(root: &Path, account: &Account, secret: &str) {
    AuthorizedCredential::request(root, account, |_| true)
        .unwrap()
        .save(|| Ok(secret.to_owned()))
        .unwrap();
}

fn write_snapshot(root: &Path, store: &ConfigStore, account: &Account, metrics: &str, now: i64) {
    let config = store.load().unwrap();
    let parsed: Vec<agentmochi_cli::report::SafeMetric> = serde_json::from_str(metrics).unwrap();
    let outcome = cache::write_snapshot_locked(
        store,
        root,
        &config,
        account.provider,
        account.id,
        Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(now),
            last_attempt_unix: now,
            metrics: parsed,
        },
    )
    .unwrap();
    assert_eq!(outcome, WriteOutcome::Written);
}

#[test]
fn settings_commands_persist_language_retention_and_cleanup_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let appdata = tmp.path();
    let root = appdata.join("AgentMochi");
    let store = init_store(&root, vec![]);
    // 一条 40 天前和一条 1 天前的记录，用于验证保留期与重启清理。
    let now = 4_000_000_000i64;
    let history = settings::history_store(&root);
    history
        .record_sample(
            Provider::Kimi,
            1,
            now - 86_400,
            r#"[{"kind":"balance","currency":"CNY","available":"9"}]"#,
        )
        .unwrap();
    history
        .record_sample(
            Provider::Kimi,
            1,
            now - 40 * 86_400,
            r#"[{"kind":"balance","currency":"CNY","available":"10"}]"#,
        )
        .unwrap();

    let output = run_cli(appdata, &["settings", "set", "language", "en-US"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let output = run_cli(appdata, &["settings", "set", "history-retention", "7"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    // 新进程重新读取设置，语言与保留期仍然生效。
    let output = run_cli(appdata, &["settings", "show", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let view: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["language"], "en-US");
    assert_eq!(view["history_retention_days"], 7);
    assert_eq!(view["refresh_seconds"], 180);
    assert_eq!(
        SettingsStore::new(&root).load().unwrap().language,
        Language::EnUs
    );

    // 重启后的清理按新保留期删除超期样本，保留期内样本仍在。
    let deleted = settings::cleanup_history(&root, now).unwrap();
    assert_eq!(deleted, 1);
    let kept = settings::history_store(&root)
        .latest_samples(Provider::Kimi, 1, 10, now)
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].sampled_unix, now - 86_400);

    // 阈值倒置、未知皮肤和非法值保持上次设置不变。
    let before = fs::read(root.join("settings.json")).unwrap();
    assert_eq!(
        run_cli(appdata, &["settings", "set", "warning", "3"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        run_cli(appdata, &["settings", "set", "skin", "external"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read(root.join("settings.json")).unwrap(), before);
    let _ = store;
}

#[test]
fn export_import_excludes_credentials_and_authorizations_and_imports_disabled_accounts() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    let store = init_store(
        &source,
        vec![
            account(7, Provider::Kimi, "工作", true),
            account(8, Provider::ClaudeCode, "个人", true),
        ],
    );
    save_secret(
        &source,
        &store.load().unwrap().accounts[0],
        "fictional-secret",
    );
    coordination::save_authorizations(
        &source,
        &[Authorization {
            provider: Provider::Kimi,
            account_id: 7,
            generation: 11,
        }],
    )
    .unwrap();
    SettingsStore::new(&source)
        .update(|s| {
            s.language = Language::EnUs;
            s.history_retention_days = 14;
            s.skin = SkinChoice::BuiltinAiCharacters;
            s.set_default_account(Provider::Kimi, 7);
        })
        .unwrap();
    store.update(|c| c.refresh_seconds = 137).unwrap();
    let export_path = tmp.path().join("export.json");
    export_to_file(&source, &export_path).unwrap();
    let exported = fs::read_to_string(&export_path).unwrap();
    for forbidden in [
        "fictional-secret",
        "dpapi",
        "authorization",
        "generation",
        "default_accounts",
        "\"id\"",
    ] {
        assert!(
            !exported.contains(forbidden),
            "leaked {forbidden}: {exported}"
        );
    }
    let parsed: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["settings"]["language"], "en-US");
    assert_eq!(parsed["settings"]["history_retention_days"], 14);
    assert_eq!(parsed["accounts"][0]["provider"], "kimi");
    assert!(parsed["accounts"][0].get("id").is_none());
    assert!(parsed["accounts"][0].get("enabled").is_none());

    // 导入到已有其他账号的目录：新账号得到新 ID、默认禁用，不复制凭据或授权。
    let target = tmp.path().join("target");
    let target_store = init_store(&target, vec![account(7, Provider::Kimi, "现有", true)]);
    save_secret(
        &target,
        &target_store.load().unwrap().accounts[0],
        "existing-secret",
    );
    SettingsStore::new(&target)
        .update(|s| {
            s.set_default_account(Provider::Kimi, 7);
        })
        .unwrap();
    let bytes = fs::read(&export_path).unwrap();
    let plan = agentmochi_core::transfer::parse_import(&bytes).unwrap();
    let report = apply_import(&target, plan, 1_000).unwrap();
    assert_eq!(report.accounts_added, 2);
    let cfg = target_store.load().unwrap();
    assert_eq!(cfg.refresh_seconds, 137);
    let imported: Vec<_> = cfg
        .accounts
        .iter()
        .filter(|a| a.alias == "工作" || a.alias == "个人")
        .collect();
    assert_eq!(imported.len(), 2);
    for account in &imported {
        assert!(!account.enabled);
        assert_ne!(account.id, 7);
        assert!(
            !target
                .join("credentials")
                .join(format!("{}.dpapi", account.id))
                .exists()
        );
    }
    let loaded = SettingsStore::new(&target).load().unwrap();
    assert_eq!(loaded.default_account(Provider::Kimi), Some(7));
    assert_eq!(loaded.language, Language::EnUs);
    assert_eq!(loaded.history_retention_days, 14);
    assert!(!loaded.autostart);
    assert!(coordination::load_authorizations(&target).is_empty());
    assert!(target.join("credentials").join("7.dpapi").exists());
}

#[test]
fn taskbar_filter_round_trips_by_alias_without_copying_local_ids() {
    use agentmochi_core::transfer::{ExportBundle, parse_import};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    init_store(
        root,
        vec![
            account(7, Provider::Kimi, "Home", true),
            account(8, Provider::Kimi, "Work", true),
        ],
    );
    let mut prefs = Preferences::default();
    prefs.provider_layout.account_ids = Some(vec![7]);
    let source = agentmochi_core::config::Config {
        accounts: vec![account(7, Provider::Kimi, "Work", true)],
        ..Default::default()
    };
    let mut bundle = ExportBundle::from_parts(&Settings::default(), &prefs, &source);
    let json = bundle.to_json().unwrap();
    assert!(!json.contains("account_id"));
    apply_import(root, parse_import(json.as_bytes()).unwrap(), 0).unwrap();
    assert_eq!(
        agentmochi_cli::summary::load_preferences(root)
            .provider_layout
            .account_ids,
        Some(vec![8])
    );
    bundle.summary.provider_layout.account_ids = Some(vec![7]);
    assert!(parse_import(bundle.to_json().unwrap().as_bytes()).is_err());
}

#[test]
fn import_preserves_a_rename_queued_during_account_allocation() {
    use std::{
        fs::File,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    #[derive(Clone, Copy, PartialEq)]
    enum Outcome {
        Imported,
        AtCapacity,
        LastWriteFails,
    }
    for outcome in [
        Outcome::Imported,
        Outcome::AtCapacity,
        Outcome::LastWriteFails,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AgentMochi");
        let mut existing = vec![account(1, Provider::Kimi, "before", true)];
        if outcome == Outcome::AtCapacity {
            for id in 2..agentmochi_core::accounts::MAX_ACCOUNTS as u64 {
                existing.push(account(id, Provider::Kimi, &format!("fixture-{id}"), false));
            }
        }
        let original_count = existing.len();
        let store = init_store(&root, existing);
        let mut plan = agentmochi_core::transfer::ImportPlan {
            display_accounts: None,
            refresh_seconds: 100,
            settings: Settings::default(),
            preferences: Preferences::default(),
            accounts: vec![agentmochi_core::transfer::ImportedAccount {
                provider: Provider::Kimi,
                alias: "imported".into(),
            }],
        };
        if outcome == Outcome::AtCapacity {
            plan.accounts
                .push(agentmochi_core::transfer::ImportedAccount {
                    provider: Provider::Kimi,
                    alias: "past-limit".into(),
                });
        }
        if outcome == Outcome::LastWriteFails {
            fs::create_dir(root.join("summary.json")).unwrap();
        }
        // Hold ID allocation so the importer cannot finish until the test lets it proceed.
        let allocator = File::create(root.join("account_ids.lock")).unwrap();
        allocator.lock().unwrap();
        let probe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join("config.lock"))
            .unwrap();
        let dir = root.clone();
        let import = thread::spawn(move || apply_import(&dir, plan, 1_000));

        // Probe the same OS writer lock (no guessed delay). Without the fix the
        // importer waits for the allocator AFTER reading config but BEFORE locking it.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match probe.try_lock() {
                Err(fs::TryLockError::WouldBlock) => break,
                Ok(()) => probe.unlock().unwrap(),
                Err(e) => panic!("could not probe config writer: {e}"),
            }
            assert!(
                Instant::now() < deadline,
                "import didn't serialize account changes before ID allocation"
            );
            thread::sleep(Duration::from_millis(5));
        }

        let dir = root.clone();
        let (ready, rx) = mpsc::channel();
        let rename = thread::spawn(move || {
            ready.send(()).unwrap();
            accounts::rename(&ConfigStore::new(dir), 1, "renamed").unwrap()
        });
        rx.recv().unwrap();
        drop(allocator);
        let result = import.join().unwrap();
        match outcome {
            Outcome::Imported => assert_eq!(result.unwrap().accounts_added, 1),
            Outcome::AtCapacity => assert!(matches!(
                result,
                Err(settings::SettingsCommandError::Invalid(
                    "账号数量超过上限，未导入"
                ))
            )),
            Outcome::LastWriteFails => {
                assert!(matches!(result, Err(settings::SettingsCommandError::Io)))
            }
        }
        rename.join().unwrap();
        let cfg = store.load().unwrap();
        assert_eq!(
            cfg.accounts.len(),
            original_count + usize::from(outcome == Outcome::Imported)
        );
        assert!(
            cfg.accounts
                .iter()
                .any(|a| a.id == 1 && a.alias == "renamed")
        );
        assert_eq!(
            cfg.accounts
                .iter()
                .any(|a| a.alias == "imported" && !a.enabled),
            outcome == Outcome::Imported
        );
        if outcome != Outcome::Imported {
            assert_eq!(
                cfg.refresh_seconds,
                agentmochi_core::config::Config::default().refresh_seconds
            );
            assert!(!root.join("settings.json").exists());
        }
    }
}

#[test]
fn bad_import_keeps_original_files_and_write_failure_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = init_store(&root, vec![account(7, Provider::Kimi, "原账号", true)]);
    SettingsStore::new(&root)
        .update(|s| s.language = Language::EnUs)
        .unwrap();
    let config_before = fs::read(root.join("config.json")).unwrap();
    let settings_before = fs::read(root.join("settings.json")).unwrap();
    let config_backup_before = fs::read(root.join("config.json.bak")).ok();
    let settings_backup_before = fs::read(root.join("settings.json.bak")).ok();

    for body in [
        b"not json".as_slice(),
        br#"{"schema_version":2,"format":"agentmochi-export","settings":{},"summary":{},"accounts":[]}"#,
        br#"{"schema_version":1,"format":"agentmochi-export","settings":{"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":false},"skin":"builtin_mochi","history_retention_days":30,"diagnostic_retention_days":7,"refresh_seconds":180},"summary":{"visible":true,"slots":3,"pins":[],"urgent_first":true},"accounts":[],"secret":"x"}"#.as_slice(),
    ] {
        assert!(agentmochi_core::transfer::parse_import(body).is_err());
        assert_eq!(fs::read(root.join("config.json")).unwrap(), config_before);
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), settings_before);
    }

    // 生成合法计划，但把 summary.json 变成目录让写入失败，配置与设置必须回滚。
    let bundle = agentmochi_core::transfer::ExportBundle::from_parts(
        &Settings::default(),
        &Preferences::default(),
        &store.load().unwrap(),
    );
    let mut value = serde_json::to_value(&bundle).unwrap();
    value["settings"]["language"] = serde_json::json!("en-US");
    value["accounts"] = serde_json::json!([{"provider":"deepseek","alias":"导入账号"}]);
    let plan =
        agentmochi_core::transfer::parse_import(serde_json::to_vec(&value).unwrap().as_slice())
            .unwrap();
    fs::create_dir(root.join("summary.json")).unwrap();
    assert!(apply_import(&root, plan, 1_000).is_err());
    assert_eq!(fs::read(root.join("config.json")).unwrap(), config_before);
    assert_eq!(
        fs::read(root.join("settings.json")).unwrap(),
        settings_before
    );
    assert_eq!(
        fs::read(root.join("config.json.bak")).ok(),
        config_backup_before
    );
    assert_eq!(
        fs::read(root.join("settings.json.bak")).ok(),
        settings_backup_before
    );
    assert!(root.join("summary.json").is_dir());
}

#[test]
fn account_lifecycle_default_summary_and_delete_isolate_other_accounts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = init_store(&root, vec![]);
    let now = 1_800_000_000i64;
    let a = accounts::add(&root, &store, Provider::Openrouter, "工作", true).unwrap();
    let b = accounts::add(&root, &store, Provider::Openrouter, "个人", true).unwrap();
    assert_eq!(a.id, 1);
    assert_eq!(b.id, 2);
    assert_eq!(
        accounts::rename(&store, a.id, "工作号").unwrap().alias,
        "工作号"
    );
    let a = store.load().unwrap().accounts[0].clone();

    let message = accounts::set_default(&root, &store, Provider::Openrouter, b.id).unwrap();
    assert!(message.contains("切换查看账号"));
    assert!(message.contains("不改变第三方登录"));
    assert_eq!(
        SettingsStore::new(&root)
            .load()
            .unwrap()
            .default_account(Provider::Openrouter),
        Some(b.id)
    );

    // 两个账号都有效；摘要默认展示个人，非默认账号告急时能识别标签。
    save_secret(&root, &a, "secret-a");
    save_secret(&root, &b, "secret-b");
    write_snapshot(
        &root,
        &store,
        &b,
        r#"[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"80","used":"20"}]"#,
        now,
    );
    write_snapshot(
        &root,
        &store,
        &a,
        r#"[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"3","used":"97"}]"#,
        now,
    );
    let ball = agentmochi_cli::panel::build_panel(&root, now, "");
    assert_eq!(ball.account_at(0), Some(a.id));
    assert_eq!(ball.summary.cells[0].percent, Some(3));
    let summary = agentmochi_cli::summary::build_summary_with_settings(
        &root,
        now,
        &Preferences::default(),
        &Settings::default(),
    );
    assert_eq!(summary.cells[0].text, "!工作号 3%");
    assert_eq!(summary.cells[0].mark, "OR");
    assert_eq!(summary.cells[0].tone, agentmochi_core::summary::Tone::Red);

    // 准备待删除账号的凭据、历史、快照、授权、调度、标记与默认绑定；另一个账号也有数据。
    let history = settings::history_store(&root);
    history
        .record_sample(
            Provider::Openrouter,
            a.id,
            now,
            r#"[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"3","used":"97"}]"#,
        )
        .unwrap();
    history
        .record_sample(
            Provider::Openrouter,
            b.id,
            now,
            r#"[{"kind":"key_limit","currency":"USD","limit_state":"limited","limit":"100","remaining":"80","used":"20"}]"#,
        )
        .unwrap();
    coordination::save_authorizations(
        &root,
        &[
            Authorization {
                provider: Provider::Openrouter,
                account_id: a.id,
                generation: 3,
            },
            Authorization {
                provider: Provider::Openrouter,
                account_id: b.id,
                generation: 4,
            },
        ],
    )
    .unwrap();
    let mut schedule = agentmochi_core::scheduler::AccountSchedule::new(3, 180, now);
    schedule.record(now, agentmochi_core::scheduler::AttemptOutcome::Success, 0);
    coordination::save_schedule(&root, Provider::Openrouter, a.id, &schedule).unwrap();
    let marker = coordination::marker_path(&root, Provider::Openrouter, a.id);
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(marker, b"{}").unwrap();
    accounts::set_default(&root, &store, Provider::Openrouter, a.id).unwrap();

    let rejected = accounts::delete(&root, &store, a.id, &|_, _| false, now).unwrap_err();
    assert!(matches!(rejected, accounts::AccountCommandError::Cancelled));
    assert!(
        root.join("credentials")
            .join(format!("{}.dpapi", a.id))
            .exists()
    );

    let report = accounts::delete(
        &root,
        &store,
        a.id,
        &|_, prompt| {
            assert!(prompt.contains("DPAPI"));
            assert!(prompt.contains("第三方工具登录"));
            true
        },
        now,
    )
    .unwrap();
    assert_eq!(report.account_id, a.id);
    assert_eq!(report.history_deleted, 1);
    assert!(report.credential_removed);
    assert!(report.monitor_revoked);
    assert!(report.default_view_cleared);
    assert!(
        !root
            .join("credentials")
            .join(format!("{}.dpapi", a.id))
            .exists()
    );
    assert!(
        !root
            .join("snapshots")
            .join("openrouter")
            .join(format!("{}.json", a.id))
            .exists()
    );
    assert!(
        !root
            .join("snapshots")
            .join("openrouter")
            .join(format!("{}.lock", a.id))
            .exists()
    );
    assert!(!coordination::marker_path(&root, Provider::Openrouter, a.id).exists());
    assert!(coordination::load_schedule(&root, Provider::Openrouter, a.id).is_none());
    let auths = coordination::load_authorizations(&root);
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].account_id, b.id);
    assert_eq!(
        history
            .latest_samples(Provider::Openrouter, a.id, 10, now)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        history
            .latest_samples(Provider::Openrouter, b.id, 10, now)
            .unwrap()
            .len(),
        1
    );
    assert!(
        root.join("credentials")
            .join(format!("{}.dpapi", b.id))
            .exists()
    );
    assert_eq!(store.load().unwrap().accounts.len(), 1);
    assert_eq!(store.load().unwrap().accounts[0].id, b.id);

    // 删除后再添加得到新 ID，不复用旧 ID，也不会继承旧凭据或快照。
    let c = accounts::add(&root, &store, Provider::Openrouter, "工作号", true).unwrap();
    assert_eq!(c.id, 3);
    assert!(!root.join("credentials").join("3.dpapi").exists());
    assert!(
        !root
            .join("snapshots")
            .join("openrouter")
            .join("3.json")
            .exists()
    );

    // 按账号清空历史只影响该账号。
    accounts::clear_history(&root, &store, b.id, &|_, _| true).unwrap();
    assert_eq!(
        history
            .latest_samples(Provider::Openrouter, b.id, 10, now)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(store.load().unwrap().accounts.len(), 2);
    let _ = claude::remove_claude_sample(&root, 999);
    let _ = AccountIdStore::new(&root).observe_existing([c.id]);
}

#[test]
fn disabling_account_revokes_monitor_and_discards_late_response() {
    use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
    use std::sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    struct Gated {
        calls: Mutex<Vec<String>>,
        entered: (Mutex<bool>, Condvar),
        release: (Mutex<bool>, Condvar),
        block: AtomicBool,
    }

    impl Gated {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                entered: (Mutex::new(false), Condvar::new()),
                release: (Mutex::new(false), Condvar::new()),
                block: AtomicBool::new(true),
            }
        }
        fn wait_entered(&self) -> bool {
            let (lock, cv) = &self.entered;
            let mut guard = lock.lock().unwrap();
            let start = std::time::Instant::now();
            while !*guard {
                if start.elapsed() > std::time::Duration::from_secs(5) {
                    return false;
                }
                let (next, _) = cv
                    .wait_timeout(guard, std::time::Duration::from_millis(100))
                    .unwrap();
                guard = next;
            }
            true
        }
        fn release(&self) {
            let (lock, cv) = &self.release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
    }

    impl Transport for Gated {
        fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
            self.calls.lock().unwrap().push(request.url().to_owned());
            if self.block.load(Ordering::SeqCst) {
                let (lock, cv) = &self.entered;
                *lock.lock().unwrap() = true;
                cv.notify_all();
                let (lock, cv) = &self.release;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cv.wait(released).unwrap();
                }
            }
            Ok(TransportResponse {
                status: 200,
                retry_after_seconds: None,
                body: r#"{"code":0,"status":true,"data":{"available_balance":10}}"#.to_owned(),
            })
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = init_store(&root, vec![account(1, Provider::Kimi, "工作", true)]);
    save_secret(&root, &store.load().unwrap().accounts[0], "secret-1");
    let now = agentmochi_cli::quota::now_unix();
    let _ = monitor::enable(&root, &store, 1, &|_, _| true, &|| now).unwrap();
    let transport = Arc::new(Gated::new());
    let mut service = monitor::MonitorService::with_transport(root.clone(), transport.clone());
    use agentmochi_windows::TrayBackground;
    service.start();
    // 允许调度线程启动后发起请求；在途时禁用账号。
    let wait_start = std::time::Instant::now();
    while !transport.wait_entered() && wait_start.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(transport.wait_entered());
    let message = accounts::set_enabled(&root, &store, 1, false).unwrap();
    assert!(message.contains("已禁用"));
    transport.release();
    std::thread::sleep(std::time::Duration::from_millis(500));
    // 迟到结果被丢弃：不写快照，也不再给该账号写历史或告警。
    assert!(!root.join("snapshots").join("kimi").join("1.json").exists());
    assert!(coordination::load_authorizations(&root).is_empty());
    let calls = transport.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "calls: {calls:?}");
    service.stop();
    // 禁用后的账号不参与摘要告警。
    let summary = agentmochi_cli::summary::build_summary(&root, now);
    assert!(summary.cells.is_empty());
}

#[test]
fn settings_rollback_keeps_temporary_config_out_of_monitor_commits() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let store = init_store(root, vec![account(1, Provider::Codex, "Work", true)]);
    let before = store.load().unwrap();
    let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
    form.privacy = true;
    assert_ne!(before.refresh_seconds, form.refresh_seconds);

    // Stop the form after config.json was written, before settings.json can commit.
    let settings = SettingsStore::new(root);
    let hold = settings.writer().unwrap();
    let dir = root.to_owned();
    let save = thread::spawn(move || apply_settings_form(&dir, &form, 1000));
    let deadline = Instant::now() + Duration::from_secs(10);
    while store.load().unwrap().refresh_seconds != 300 {
        assert!(
            Instant::now() < deadline,
            "settings write did not reach the settings lock"
        );
        thread::sleep(Duration::from_millis(5));
    }
    // The monitor takes this same writer lock for its final config check.
    let probe = fs::File::options()
        .read(true)
        .write(true)
        .open(root.join("config.lock"))
        .unwrap();
    let guarded = matches!(probe.try_lock(), Err(fs::TryLockError::WouldBlock));
    drop(probe);
    // Force the last write to fail, then confirm the old config is visible again.
    fs::create_dir(root.join("privacy.json")).unwrap();
    drop(hold);
    assert!(matches!(
        save.join().unwrap(),
        Err(settings::SettingsCommandError::Io)
    ));
    assert_eq!(store.load().unwrap(), before);
    assert!(
        guarded,
        "monitor could have committed against temporary settings"
    );
}

#[test]
fn settings_form_rejects_inverted_thresholds_without_changing_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = init_store(&root, vec![account(1, Provider::Kimi, "工作", true)]);
    let settings_before = fs::read(root.join("settings.json")).ok();
    let config_before = fs::read(root.join("config.json")).unwrap();
    let preferences = Preferences::default();
    let mut form = SettingsForm::from_parts(&Settings::default(), &preferences, 180);
    form.emergency_percent = 25;
    form.warning_percent = 20;
    assert!(apply_settings_form(&root, &form, 1_000).is_err());
    assert_eq!(fs::read(root.join("settings.json")).ok(), settings_before);
    assert_eq!(fs::read(root.join("config.json")).unwrap(), config_before);

    // 合法表单更新语言、刷新、摘要与保留期，并写入设置文件。
    form.emergency_percent = 5;
    form.language = Language::EnUs;
    form.refresh_seconds = 300;
    form.summary_slots = 2;
    form.indicator_style = agentmochi_core::summary::IndicatorStyle::Inline;
    form.provider_layout.mode = agentmochi_core::summary::ProviderMode::Rotate;
    form.provider_layout.providers = vec![Provider::Codex, Provider::Kimi];
    form.summary_visible = false;
    form.history_retention_days = 9;
    let saved = apply_settings_form(&root, &form, 1_000).unwrap();
    assert_eq!(saved.language, Language::EnUs);
    assert_eq!(store.load().unwrap().refresh_seconds, 300);
    let prefs = agentmochi_cli::summary::load_preferences(&root);
    assert_eq!(prefs.slots, 2);
    assert_eq!(prefs.indicator_style, form.indicator_style);
    assert_eq!(prefs.provider_layout, form.provider_layout);
    assert!(!prefs.visible);
    assert_eq!(saved.history_retention_days, 9);
    // 面板按保存的语言生成英文标签。
    let panel = agentmochi_cli::panel::build_panel(&root, 1_000, "");
    assert_eq!(panel.language, Language::EnUs);
}

#[test]
fn history_clear_via_cli_requires_confirmation_and_keeps_account() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = init_store(&root, vec![account(1, Provider::Kimi, "工作", true)]);
    let history = settings::history_store(&root);
    let metrics = r#"[{"kind":"balance","currency":"CNY","available":"10"}]"#;
    history
        .record_sample(Provider::Kimi, 1, 1_000, metrics)
        .unwrap();
    let parsed: Vec<agentmochi_cli::report::SafeMetric> = serde_json::from_str(metrics).unwrap();
    assert!(records::record_success(
        &root,
        Provider::Kimi,
        1,
        2_000,
        2_000,
        &parsed
    ));
    let output = run_cli(tmp.path(), &["history", "clear", "1"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        history
            .latest_samples(Provider::Kimi, 1, 10, 3_000)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(store.load().unwrap().accounts.len(), 1);
}
