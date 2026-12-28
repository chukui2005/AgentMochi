use agentmochi_core::history::{
    BUSY_TIMEOUT_MS, DEFAULT_DIAGNOSTIC_RETENTION_DAYS, DEFAULT_HISTORY_RETENTION_DAYS,
    DiagnosticOutcome, HistoryError, HistoryOptions, HistoryStore, MAX_METRICS, MAX_METRICS_BYTES,
    MAX_RETENTION_DAYS, MIN_RETENTION_DAYS, SCHEMA_VERSION,
};
use agentmochi_core::model::Provider;
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
};

const DAY: i64 = 86_400;
const METRICS: &str = r#"[{"kind":"balance","currency":"CNY","available":"1.00"}]"#;

fn raw_connection(path: &Path) -> Connection {
    Connection::open(path).unwrap()
}

fn sample_rows(store: &HistoryStore) -> i64 {
    raw_connection(&store.path())
        .query_row("SELECT count(*) FROM samples", [], |row| row.get(0))
        .unwrap()
}

fn diagnostic_rows(store: &HistoryStore) -> i64 {
    raw_connection(&store.path())
        .query_row("SELECT count(*) FROM diagnostics", [], |row| row.get(0))
        .unwrap()
}

fn make_readonly(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).unwrap();
}

/// 记录原始权限，测试结束或断言失败时恢复，确保临时目录可删除。
struct RestorePermissions {
    path: PathBuf,
    permissions: fs::Permissions,
}

impl RestorePermissions {
    fn new(path: PathBuf) -> Self {
        let permissions = fs::metadata(&path).unwrap().permissions();
        Self { path, permissions }
    }
}

impl Drop for RestorePermissions {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.permissions.clone());
    }
}

#[test]
fn defaults_and_retention_bounds() {
    assert_eq!(DEFAULT_HISTORY_RETENTION_DAYS, 30);
    assert_eq!(DEFAULT_DIAGNOSTIC_RETENTION_DAYS, 7);
    let defaults = HistoryOptions::default();
    assert_eq!(defaults.history_retention_days(), 30);
    assert_eq!(defaults.diagnostic_retention_days(), 7);
    let clamped = HistoryOptions::new(0, u32::MAX);
    assert_eq!(clamped.history_retention_days(), MIN_RETENTION_DAYS);
    assert_eq!(clamped.diagnostic_retention_days(), MAX_RETENTION_DAYS);

    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    assert_eq!(store.root(), dir.path());
    assert_eq!(store.path(), dir.path().join("history.sqlite3"));
    assert_eq!(store.options(), defaults);
    const {
        assert!(BUSY_TIMEOUT_MS > 0 && BUSY_TIMEOUT_MS <= 2_000);
    }
}

#[test]
fn samples_round_trip_exact_json_and_latest_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let precise = r#"[{"kind":"balance","currency":"CNY","available":"12345678901234567890.123456789012345678"}]"#;
    let second =
        r#"[{"kind":"key_limit","currency":"USD","remaining":"4.20","reset_at_unix":null}]"#;
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 1_000, precise)
            .unwrap()
    );
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 2_000, second)
            .unwrap()
    );
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 3_000, precise)
            .unwrap()
    );

    let latest = store
        .latest_samples(Provider::Deepseek, 7, 2, 3_000)
        .unwrap();
    assert_eq!(latest.len(), 2);
    assert_eq!(latest[0].sampled_unix, 3_000);
    assert_eq!(latest[0].metrics_json.as_str(), precise);
    assert_eq!(latest[1].sampled_unix, 2_000);
    assert_eq!(latest[1].metrics_json.as_str(), second);
    assert!(
        latest
            .iter()
            .all(|sample| sample.provider == Provider::Deepseek && sample.account_id == 7)
    );

    let all = store
        .latest_samples(Provider::Deepseek, 7, usize::MAX, 3_000)
        .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2].metrics_json.as_str(), precise);
    assert!(
        store
            .latest_samples(Provider::Deepseek, 7, 0, 3_000)
            .unwrap()
            .is_empty()
    );

    let raw = raw_connection(&store.path());
    let version: i32 = raw
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let application_id: i32 = raw
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .unwrap();
    assert_ne!(application_id, 0);
}

#[test]
fn claude_duplicate_sample_is_deduplicated_but_same_second_values_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let first = r#"[{"kind":"quota","limit_id":"five_hour","duration_minutes":300,"reset_at_unix":null,"used_percent":"62","remaining_percent":"38"}]"#;
    let second = r#"[{"kind":"quota","limit_id":"five_hour","duration_minutes":300,"reset_at_unix":null,"used_percent":"63","remaining_percent":"37"}]"#;
    assert!(
        store
            .record_sample(Provider::ClaudeCode, 8, 5_000, first)
            .unwrap()
    );
    assert!(
        !store
            .record_sample(Provider::ClaudeCode, 8, 5_000, first)
            .unwrap()
    );
    assert!(
        store
            .record_sample(Provider::ClaudeCode, 8, 5_000, second)
            .unwrap()
    );
    assert!(
        store
            .record_sample(Provider::ClaudeCode, 8, 5_001, first)
            .unwrap()
    );

    let samples = store
        .latest_samples(Provider::ClaudeCode, 8, 10, 5_001)
        .unwrap();
    assert_eq!(samples.len(), 3);
    assert_eq!(samples[0].sampled_unix, 5_001);
    assert_eq!(samples[1].sampled_unix, 5_000);
    assert_eq!(samples[1].metrics_json.as_str(), second);
    assert_eq!(samples[2].sampled_unix, 5_000);
    assert_eq!(samples[2].metrics_json.as_str(), first);
}

#[test]
fn missing_database_reads_empty_without_creating_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("missing-root");
    let store = HistoryStore::new(&root);
    assert!(
        store
            .latest_samples(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .export_diagnostics(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.clear_account(Provider::Deepseek, 7).unwrap(), 0);
    assert_eq!(store.cleanup(1_000).unwrap(), 0);
    assert!(!root.exists());
    assert!(!store.path().exists());

    let existing = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(existing.path());
    assert!(
        store
            .latest_samples(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert!(!store.path().exists());
    assert_eq!(fs::read_dir(existing.path()).unwrap().count(), 0);

    // 已存在的空文件按未初始化处理：读取不写入，首次写入才建立 schema。
    fs::write(store.path(), b"").unwrap();
    assert!(
        store
            .latest_samples(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::metadata(store.path()).unwrap().len(), 0);
    assert!(
        store
            .record_sample(Provider::Kimi, 7, 1_000, METRICS)
            .unwrap()
    );
    assert_eq!(
        store
            .latest_samples(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn samples_and_diagnostics_are_isolated_and_cleared_per_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    for (provider, account) in [
        (Provider::Deepseek, 7),
        (Provider::Deepseek, 8),
        (Provider::Kimi, 7),
    ] {
        assert!(
            store
                .record_sample(provider, account, 1_000, METRICS)
                .unwrap()
        );
        store
            .record_diagnostic(provider, account, 1_000, DiagnosticOutcome::Ok)
            .unwrap();
    }
    assert_eq!(
        store
            .latest_samples(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .latest_samples(Provider::Deepseek, 8, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .latest_samples(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .latest_samples(Provider::Kimi, 8, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .latest_samples(Provider::Glm, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .export_diagnostics(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .export_diagnostics(Provider::Kimi, 8, 10, 1_000)
            .unwrap()
            .is_empty()
    );

    assert_eq!(store.clear_account(Provider::Deepseek, 7).unwrap(), 2);
    assert!(
        store
            .latest_samples(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .export_diagnostics(Provider::Deepseek, 7, 10, 1_000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .latest_samples(Provider::Deepseek, 8, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .export_diagnostics(Provider::Deepseek, 8, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .latest_samples(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .export_diagnostics(Provider::Kimi, 7, 10, 1_000)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn expired_rows_are_cleaned_on_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let now = 1_000 * DAY;

    assert!(
        store
            .record_sample(Provider::Deepseek, 7, now - 31 * DAY, METRICS)
            .unwrap()
    );
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, now - 29 * DAY, METRICS)
            .unwrap()
    );
    assert_eq!(sample_rows(&store), 2);
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, now, METRICS)
            .unwrap()
    );
    assert_eq!(sample_rows(&store), 2);
    let samples = store
        .latest_samples(Provider::Deepseek, 7, 10, now)
        .unwrap();
    assert_eq!(samples.len(), 2);
    assert!(
        samples
            .iter()
            .all(|sample| sample.sampled_unix >= now - 29 * DAY)
    );

    store
        .record_diagnostic(
            Provider::Deepseek,
            7,
            now - 8 * DAY,
            DiagnosticOutcome::Error,
        )
        .unwrap();
    store
        .record_diagnostic(Provider::Deepseek, 7, now, DiagnosticOutcome::Ok)
        .unwrap();
    assert_eq!(diagnostic_rows(&store), 1);
    let diagnostics = store
        .export_diagnostics(Provider::Deepseek, 7, 10, now)
        .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].recorded_unix, now);
    assert_eq!(diagnostics[0].outcome, DiagnosticOutcome::Ok);

    // 自定义 1 天保留期同样在写入时清理。
    let short = HistoryStore::with_options(dir.path(), HistoryOptions::new(1, 1));
    assert!(
        short
            .record_sample(Provider::Kimi, 9, now - 25 * 3_600, METRICS)
            .unwrap()
    );
    assert!(
        short
            .latest_samples(Provider::Kimi, 9, 10, now)
            .unwrap()
            .is_empty()
    );
    assert!(
        short
            .record_sample(Provider::Kimi, 9, now, METRICS)
            .unwrap()
    );
    let samples = short.latest_samples(Provider::Kimi, 9, 10, now).unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].sampled_unix, now);
    let raw = raw_connection(&short.path());
    let stored: i64 = raw
        .query_row(
            "SELECT count(*) FROM samples WHERE provider = 'kimi' AND account_id = '9'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, 1);
}

#[test]
fn read_filters_expired_and_future_rows_without_mutating_database() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let now = 1_000 * DAY;
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, now, METRICS)
            .unwrap()
    );
    store
        .record_diagnostic(Provider::Deepseek, 7, now, DiagnosticOutcome::Ok)
        .unwrap();

    let raw = raw_connection(&store.path());
    let insert_sample = "INSERT INTO samples (provider, account_id, sampled_unix, metrics_json) VALUES (?1, ?2, ?3, ?4)";
    raw.execute(
        insert_sample,
        rusqlite::params!["deepseek", "7", now - 31 * DAY, METRICS],
    )
    .unwrap();
    raw.execute(
        insert_sample,
        rusqlite::params!["deepseek", "7", now - 2 * DAY, METRICS],
    )
    .unwrap();
    raw.execute(
        insert_sample,
        rusqlite::params!["deepseek", "7", now + DAY, METRICS],
    )
    .unwrap();
    let insert_diagnostic = "INSERT INTO diagnostics (provider, account_id, recorded_unix, outcome) VALUES (?1, ?2, ?3, ?4)";
    raw.execute(
        insert_diagnostic,
        rusqlite::params!["deepseek", "7", now - 8 * DAY, "error"],
    )
    .unwrap();
    raw.execute(
        insert_diagnostic,
        rusqlite::params!["deepseek", "7", now + DAY, "ok"],
    )
    .unwrap();
    drop(raw);

    let samples = store
        .latest_samples(Provider::Deepseek, 7, 10, now)
        .unwrap();
    let times: Vec<i64> = samples.iter().map(|sample| sample.sampled_unix).collect();
    assert_eq!(times, vec![now, now - 2 * DAY]);
    let diagnostics = store
        .export_diagnostics(Provider::Deepseek, 7, 10, now)
        .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].recorded_unix, now);
    assert_eq!(sample_rows(&store), 4);
    assert_eq!(diagnostic_rows(&store), 3);

    // 同一数据库按 1 天保留期读取时过滤更早的有效行。
    let short = HistoryStore::with_options(dir.path(), HistoryOptions::new(1, 1));
    let samples = short
        .latest_samples(Provider::Deepseek, 7, 10, now)
        .unwrap();
    let times: Vec<i64> = samples.iter().map(|sample| sample.sampled_unix).collect();
    assert_eq!(times, vec![now]);
    let diagnostics = short
        .export_diagnostics(Provider::Deepseek, 7, 10, now)
        .unwrap();
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn unknown_and_unsupported_databases_are_not_modified() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let path = store.path();
    {
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(
            "CREATE TABLE foreign_data (value TEXT NOT NULL); \
             INSERT INTO foreign_data (value) VALUES ('keep-me');",
        )
        .unwrap();
    }
    let original = fs::read(&path).unwrap();
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 1_000, METRICS),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.record_diagnostic(Provider::Deepseek, 7, 1_000, DiagnosticOutcome::Ok),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.latest_samples(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.export_diagnostics(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.clear_account(Provider::Deepseek, 7),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.cleanup(1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert_eq!(fs::read(&path).unwrap(), original);
    let raw = Connection::open(&path).unwrap();
    let value: String = raw
        .query_row("SELECT value FROM foreign_data", [], |row| row.get(0))
        .unwrap();
    assert_eq!(value, "keep-me");
    drop(raw);

    // 非 SQLite 文件。
    let other = tempfile::tempdir().unwrap();
    let other_store = HistoryStore::new(other.path());
    fs::write(
        other_store.path(),
        b"not a sqlite database, keep these bytes",
    )
    .unwrap();
    let bytes = fs::read(other_store.path()).unwrap();
    assert!(matches!(
        other_store.record_sample(Provider::Deepseek, 7, 1_000, METRICS),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        other_store.latest_samples(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert_eq!(fs::read(other_store.path()).unwrap(), bytes);

    // 更高 schema 版本。
    let newer = tempfile::tempdir().unwrap();
    let newer_store = HistoryStore::new(newer.path());
    assert!(
        newer_store
            .record_sample(Provider::Deepseek, 7, 1_000, METRICS)
            .unwrap()
    );
    let magic: i32 = raw_connection(&newer_store.path())
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .unwrap();
    {
        let raw = Connection::open(newer_store.path()).unwrap();
        raw.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
    }
    let original = fs::read(newer_store.path()).unwrap();
    assert!(matches!(
        newer_store.record_sample(Provider::Deepseek, 7, 2_000, METRICS),
        Err(HistoryError::SchemaVersion)
    ));
    assert!(matches!(
        newer_store.record_diagnostic(Provider::Deepseek, 7, 2_000, DiagnosticOutcome::Ok),
        Err(HistoryError::SchemaVersion)
    ));
    assert!(matches!(
        newer_store.latest_samples(Provider::Deepseek, 7, 10, 2_000),
        Err(HistoryError::SchemaVersion)
    ));
    assert!(matches!(
        newer_store.export_diagnostics(Provider::Deepseek, 7, 10, 2_000),
        Err(HistoryError::SchemaVersion)
    ));
    assert!(matches!(
        newer_store.cleanup(2_000),
        Err(HistoryError::SchemaVersion)
    ));
    assert!(matches!(
        newer_store.clear_account(Provider::Deepseek, 7),
        Err(HistoryError::SchemaVersion)
    ));
    assert_eq!(fs::read(newer_store.path()).unwrap(), original);

    // 应用标识与版本匹配但表结构不完整时视为损坏，不重建表。
    let broken = tempfile::tempdir().unwrap();
    let broken_store = HistoryStore::new(broken.path());
    {
        let raw = Connection::open(broken_store.path()).unwrap();
        raw.pragma_update(None, "application_id", magic).unwrap();
        raw.pragma_update(None, "user_version", SCHEMA_VERSION)
            .unwrap();
        raw.execute_batch("CREATE TABLE samples (provider TEXT);")
            .unwrap();
    }
    let bytes = fs::read(broken_store.path()).unwrap();
    assert!(matches!(
        broken_store.record_sample(Provider::Deepseek, 7, 1_000, METRICS),
        Err(HistoryError::Corrupt)
    ));
    assert!(matches!(
        broken_store.latest_samples(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::Corrupt)
    ));
    assert_eq!(fs::read(broken_store.path()).unwrap(), bytes);
}

#[test]
fn corrupt_database_reports_error_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 1_000, METRICS)
            .unwrap()
    );
    let bytes = fs::read(store.path()).unwrap();
    let cut = bytes.len() / 2;
    fs::write(store.path(), &bytes[..cut]).unwrap();
    let truncated = fs::read(store.path()).unwrap();
    assert!(
        store
            .latest_samples(Provider::Deepseek, 7, 10, 1_000)
            .is_err()
    );
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 2_000, METRICS),
        Err(HistoryError::Corrupt)
    ));
    assert!(store.path().exists());
    assert_eq!(fs::read(store.path()).unwrap(), truncated);
}

#[test]
fn directory_at_database_path_reports_unknown_database() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    fs::create_dir(store.path()).unwrap();

    assert!(matches!(
        store.latest_samples(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.export_diagnostics(Provider::Deepseek, 7, 10, 1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.clear_account(Provider::Deepseek, 7),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.cleanup(1_000),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 1_000, METRICS),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(matches!(
        store.record_diagnostic(Provider::Deepseek, 7, 1_000, DiagnosticOutcome::Ok),
        Err(HistoryError::UnknownDatabase)
    ));
    assert!(store.path().is_dir());
}

#[test]
fn read_only_database_keeps_reads_and_rejects_writes() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 1_000, METRICS)
            .unwrap()
    );
    store
        .record_diagnostic(Provider::Deepseek, 7, 1_000, DiagnosticOutcome::RateLimited)
        .unwrap();
    let _guard = RestorePermissions::new(store.path());
    make_readonly(&store.path());

    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 2_000, METRICS),
        Err(HistoryError::ReadOnly)
    ));
    assert!(matches!(
        store.record_diagnostic(Provider::Deepseek, 7, 2_000, DiagnosticOutcome::Ok),
        Err(HistoryError::ReadOnly)
    ));
    assert!(matches!(store.cleanup(2_000), Err(HistoryError::ReadOnly)));
    assert!(matches!(
        store.clear_account(Provider::Deepseek, 7),
        Err(HistoryError::ReadOnly)
    ));

    let samples = store
        .latest_samples(Provider::Deepseek, 7, 10, 1_000)
        .unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].sampled_unix, 1_000);
    let diagnostics = store
        .export_diagnostics(Provider::Deepseek, 7, 10, 1_000)
        .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].outcome, DiagnosticOutcome::RateLimited);
}

#[test]
fn invalid_inputs_are_rejected_before_touching_storage() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 0, 1_000, METRICS),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, -1, METRICS),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.record_diagnostic(Provider::Deepseek, 0, 1_000, DiagnosticOutcome::Ok),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.record_diagnostic(Provider::Deepseek, 7, -1, DiagnosticOutcome::Ok),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.latest_samples(Provider::Deepseek, 0, 10, 1_000),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.latest_samples(Provider::Deepseek, 7, 10, -1),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(
        store.export_diagnostics(Provider::Deepseek, 7, 10, -1),
        Err(HistoryError::Invalid)
    ));
    assert!(matches!(store.cleanup(-1), Err(HistoryError::Invalid)));
    assert!(matches!(
        store.clear_account(Provider::Deepseek, 0),
        Err(HistoryError::Invalid)
    ));

    for bad in [
        "",
        "not json",
        "{}",
        "[]",
        r#"["text"]"#,
        r#"[{"kind":"balance"}] trailing"#,
    ] {
        assert!(
            matches!(
                store.record_sample(Provider::Deepseek, 7, 1_000, bad),
                Err(HistoryError::Invalid)
            ),
            "accepted {bad}"
        );
    }
    let many = format!("[{}]", vec!["{}"; MAX_METRICS + 1].join(","));
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 1_000, &many),
        Err(HistoryError::Invalid)
    ));
    let huge = format!(
        r#"[{{"kind":"balance","available":"{}"}}]"#,
        "1".repeat(MAX_METRICS_BYTES)
    );
    assert!(matches!(
        store.record_sample(Provider::Deepseek, 7, 1_000, &huge),
        Err(HistoryError::Invalid)
    ));
    assert!(!store.path().exists());

    let max = format!("[{}]", vec![r#"{"kind":"balance"}"#; MAX_METRICS].join(","));
    assert!(
        store
            .record_sample(Provider::Deepseek, 7, 1_000, &max)
            .unwrap()
    );
}

#[test]
fn diagnostic_export_skips_malicious_rows_and_never_emits_raw_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let now = 100_000;
    store
        .record_diagnostic(
            Provider::ClaudeCode,
            8,
            now - 2_000,
            DiagnosticOutcome::Waiting,
        )
        .unwrap();
    store
        .record_diagnostic(
            Provider::ClaudeCode,
            8,
            now - 1_000,
            DiagnosticOutcome::NeedsAuth,
        )
        .unwrap();
    store
        .record_diagnostic(Provider::ClaudeCode, 8, now, DiagnosticOutcome::Ok)
        .unwrap();

    let secret = "sk-live-SECRET-0123456789";
    let raw = raw_connection(&store.path());
    let insert = "INSERT INTO diagnostics (provider, account_id, recorded_unix, outcome) VALUES (?1, ?2, ?3, ?4)";
    raw.execute(
        insert,
        rusqlite::params!["claude_code", "8", now, format!("error: Bearer {secret}")],
    )
    .unwrap();
    raw.execute(
        insert,
        rusqlite::params!["claude_code", "8", now, format!("alias=工作账号 {secret}")],
    )
    .unwrap();
    raw.execute(insert, rusqlite::params!["claude_code", "8", now, "OK"])
        .unwrap();
    raw.execute(
        insert,
        rusqlite::params!["claude_code", "8", now, "unsupported"],
    )
    .unwrap();
    raw.execute(
        insert,
        rusqlite::params![format!("custom:{secret}"), "8", now, "ok"],
    )
    .unwrap();
    raw.execute(
        insert,
        rusqlite::params!["claude_code", format!("8 {secret}"), now, "ok"],
    )
    .unwrap();
    raw.execute(insert, rusqlite::params!["claude_code", "08", now, "ok"])
        .unwrap();
    raw.execute(insert, rusqlite::params!["claude_code", "8", -5, "ok"])
        .unwrap();
    raw.execute(
        insert,
        rusqlite::params!["claude_code", "8", now + DAY, "ok"],
    )
    .unwrap();
    raw.execute(
        insert,
        rusqlite::params!["claude_code", "8", "not-a-time", "ok"],
    )
    .unwrap();
    raw.execute(insert, rusqlite::params!["claude_code", "8", now, 7])
        .unwrap();
    drop(raw);

    let records = store
        .export_diagnostics(Provider::ClaudeCode, 8, 10, now)
        .unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].outcome, DiagnosticOutcome::Ok);
    assert_eq!(records[1].outcome, DiagnosticOutcome::NeedsAuth);
    assert_eq!(records[2].outcome, DiagnosticOutcome::Waiting);
    let exported = serde_json::to_string(&records).unwrap();
    assert!(!exported.contains(secret));
    assert!(!exported.contains("Bearer"));
    assert!(!exported.contains("alias"));
    assert!(!exported.contains("工作"));
    assert!(exported.contains(r#""outcome":"needs_auth""#));
    assert!(exported.contains(r#""provider":"claude_code""#));

    assert_eq!(DiagnosticOutcome::Ok.as_str(), "ok");
    assert_eq!(DiagnosticOutcome::Error.as_str(), "error");
    assert_eq!(DiagnosticOutcome::RateLimited.as_str(), "rate_limited");
    assert_eq!(
        DiagnosticOutcome::NetworkFailure.as_str(),
        "network_failure"
    );
    assert_eq!(DiagnosticOutcome::Waiting.as_str(), "waiting");

    // 错误文本不携带注入内容。
    let error = store
        .record_sample(
            Provider::ClaudeCode,
            8,
            now,
            &format!(r#"[{{"secret":"{secret}"}}"#),
        )
        .unwrap_err();
    assert!(matches!(error, HistoryError::Invalid));
    assert!(!error.to_string().contains(secret));
}

#[test]
fn concurrent_writers_and_readers_share_one_database() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let now = 10_000;
    thread::scope(|scope| {
        let mut writers = Vec::new();
        for worker in 0..4i64 {
            let store = &store;
            writers.push(scope.spawn(move || {
                for step in 0..4i64 {
                    let sampled_unix = now + worker * 10 + step;
                    assert!(
                        store
                            .record_sample(Provider::Deepseek, 7, sampled_unix, METRICS)
                            .unwrap()
                    );
                    store
                        .record_diagnostic(
                            Provider::Deepseek,
                            7,
                            sampled_unix,
                            DiagnosticOutcome::Ok,
                        )
                        .unwrap();
                }
            }));
        }
        let reader = scope.spawn(|| {
            for _ in 0..20 {
                let samples = store
                    .latest_samples(Provider::Deepseek, 7, 100, now + 100)
                    .unwrap();
                assert!(samples.len() <= 16);
            }
        });
        for writer in writers {
            writer.join().unwrap();
        }
        reader.join().unwrap();
    });

    let samples = store
        .latest_samples(Provider::Deepseek, 7, 100, now + 100)
        .unwrap();
    assert_eq!(samples.len(), 16);
    let diagnostics = store
        .export_diagnostics(Provider::Deepseek, 7, 100, now + 100)
        .unwrap();
    assert_eq!(diagnostics.len(), 16);
    let mut times: Vec<i64> = samples.iter().map(|sample| sample.sampled_unix).collect();
    times.sort_unstable();
    times.dedup();
    assert_eq!(times.len(), 16);
    assert!(
        store
            .latest_samples(Provider::Kimi, 7, 10, now + 100)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn forecast_scans_past_batch_limit_and_preserves_retention_order_and_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStore::new(dir.path());
    let provider = Provider::Deepseek;
    store.record_sample(provider, 1, 0, METRICS).unwrap();
    let mut db = raw_connection(&store.path());
    let tx = db.transaction().unwrap();
    let limit = agentmochi_core::history::MAX_RANGE_SAMPLES;
    let now = limit as i64 * 30;
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO samples(provider, account_id, sampled_unix, metrics_json)
             VALUES ('deepseek', '1', ?1, ?2)",
            )
            .unwrap();
        for time in (30..=now + 30).step_by(30) {
            insert.execute((time, METRICS)).unwrap();
        }
        insert.execute((now, r#"[{"fixed":true}]"#)).unwrap();
        insert.execute((now, "invalid JSON")).unwrap();
    }
    tx.commit().unwrap();
    store.record_sample(provider, 2, now, METRICS).unwrap();
    store
        .record_sample(Provider::Kimi, 1, now, METRICS)
        .unwrap();

    let mut reader = store.reader().unwrap();
    let mut visited = Vec::new();
    reader
        .visit_forecast_samples(provider, 1, 0, now, |row| visited.push(row))
        .unwrap();
    assert_eq!(visited.len(), limit + 2);
    assert_eq!(visited[0].sampled_unix, 0);
    assert_eq!(visited[limit].sampled_unix, now);
    assert_eq!(visited[limit + 1].metrics_json, r#"[{"fixed":true}]"#);
    assert_eq!(
        store
            .range_samples(provider, 1, 0, now, now, usize::MAX)
            .unwrap()
            .len(),
        limit
    );

    let short = HistoryStore::with_options(dir.path(), HistoryOptions::new(1, 7));
    let mut retained = Vec::new();
    short
        .reader()
        .unwrap()
        .visit_forecast_samples(provider, 1, 0, now, |row| retained.push(row.sampled_unix))
        .unwrap();
    assert_eq!(retained[0], now - DAY);
    assert_eq!(retained.last(), Some(&now));
    assert!(matches!(
        reader.visit_forecast_samples(provider, 1, 0, 9 * DAY, |_| {}),
        Err(HistoryError::Invalid)
    ));
}

#[test]
fn history_token_detects_database_and_wal_without_creating_storage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("isolated");
    let store = HistoryStore::new(&root);
    let empty = store.change_token().unwrap();
    store
        .reader()
        .unwrap()
        .visit_forecast_samples(Provider::Codex, 7, 0, DAY, |_| panic!("no rows"))
        .unwrap();
    assert!(!root.exists());
    store
        .record_sample(Provider::Codex, 7, DAY, METRICS)
        .unwrap();
    let written = store.change_token().unwrap();
    assert_ne!(empty, written);
    assert_eq!(written, store.change_token().unwrap());
    let wal = root.join("history.sqlite3-wal");
    fs::write(&wal, b"offline WAL fixture").unwrap();
    let changed = store.change_token().unwrap();
    assert_ne!(changed, written);
    fs::write(&wal, b"other fixture").unwrap();
    assert_ne!(store.change_token().unwrap(), changed);
    fs::write(root.join("history.sqlite3-journal"), b"busy fixture").unwrap();
    assert!(matches!(store.change_token(), Err(HistoryError::Busy)));
}
