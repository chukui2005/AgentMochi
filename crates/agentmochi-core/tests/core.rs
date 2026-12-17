use agentmochi_core::{config::*, model::*};
use rust_decimal::Decimal;
use std::fs;

#[test]
fn negative_balance_is_exact_and_missing_is_distinct_from_zero() {
    let raw =
        r#"{"kind":"balance","currency":"CNY","available":"-0.1234567890123456789012345678"}"#;
    let m: Metric = serde_json::from_str(raw).unwrap();
    assert_eq!(serde_json::to_string(&m).unwrap(), raw);
    let missing: Metric = serde_json::from_str(r#"{"kind":"balance","currency":"CNY"}"#).unwrap();
    assert_eq!(
        missing,
        Metric::Balance {
            currency: "CNY".into(),
            available: None
        }
    );
    assert_ne!(
        missing,
        Metric::Balance {
            currency: "CNY".into(),
            available: Some(Decimal::ZERO)
        }
    );
}

#[test]
fn distinct_windows_ignore_missing_and_invalid_usage() {
    let quota = |minutes: u32, used: Option<i32>| Metric::Quota {
        window: QuotaWindow {
            limit_id: minutes.to_string(),
            duration_minutes: Some(minutes),
            reset_at_unix: None,
            used_percent: used.map(Decimal::from),
        },
    };
    let mut snapshot = Snapshot {
        provider: Provider::Codex,
        account_id: 1,
        status: Status::Ok,
        last_success_unix: Some(100),
        metrics: vec![quota(60, None), quota(90, Some(101)), quota(120, Some(-1))],
    };
    assert!(snapshot.tightest_window().is_none());
    snapshot
        .metrics
        .extend([quota(300, Some(63)), quota(10080, Some(88))]);
    let window = snapshot.tightest_window().unwrap();
    assert_eq!(window.duration_minutes, Some(10080));
    assert_eq!(window.remaining_percent(), Some(Decimal::from(12)));
}

#[test]
fn restore_last_valid_copy_without_overwriting_it_on_parse_error() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(tmp.path());
    store.init().unwrap();
    assert!(matches!(store.init(), Err(ConfigError::Exists)));
    store.update(|c| c.refresh_seconds = 60).unwrap();
    assert_eq!(store.load().unwrap().refresh_seconds, 60);
    fs::write(store.path(), b"{").unwrap();
    assert!(store.update(|c| c.refresh_seconds = 10).is_err());
    store.restore().unwrap();
    assert_eq!(store.load().unwrap(), Config::default());
    fs::write(tmp.path().join("config.json.bak"), b"bad").unwrap();
    assert!(store.restore().is_err());
    assert_eq!(store.load().unwrap(), Config::default());
}

#[test]
fn invalid_edits_leave_current_config_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(tmp.path());
    store.init().unwrap();
    let a = Account {
        id: 1,
        alias: "工作".into(),
        provider: Provider::Deepseek,
        enabled: true,
    };
    store.update(|c| c.accounts.push(a.clone())).unwrap();
    let current = store.load().unwrap();
    assert_eq!(current.accounts[0], a);
    assert!(store.update(|c| c.accounts.push(a)).is_err());
    assert!(store.update(|c| c.refresh_seconds = 0).is_err());
    assert!(matches!(
        store.update(|c| c.schema_version = 2),
        Err(ConfigError::Version)
    ));
    assert_eq!(current, store.load().unwrap());
    fs::write(
        store.path(),
        r#"{"schema_version":1,"accounts":[],"refresh_seconds":60,"api_key":"fake"}"#,
    )
    .unwrap();
    assert!(store.load().is_err());
}
