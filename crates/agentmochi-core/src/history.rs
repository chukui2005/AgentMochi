//! 独立 SQLite 历史与诊断存储。
//!
//! 历史库固定位于调用方传入 `root` 下的 `history.sqlite3`。模块只保存成功样本
//! （Provider、账号 ID、采样 Unix 秒与指标 JSON 数组原文）和白名单强类型诊断，
//! 不解析业务字段，也不依赖 CLI。`metrics_json` 由调用方按安全指标类型校验并构建，
//! 本模块只检查它是大小受限的非空 JSON 对象数组，读取时再次检查并把原文交回调用方
//! 复核，因此不会重排或改动十进制精度。
//!
//! 行为约定：
//! - 每次操作使用独立连接并设置短 busy timeout，支持多进程与多线程并发；
//! - 写入在单个 `BEGIN IMMEDIATE` 事务内完成结构校验、过期清理和插入；
//! - 缺库只读查询返回空，不创建目录或文件；
//! - 未知数据库、非 SQLite 文件或更高 schema 版本只返回错误，不覆盖或删除；
//! - 默认保留历史 30 天、诊断 7 天，写时清理、读时过滤；
//! - 样本按 Provider、账号、采样秒和指标原文的唯一约束去重，同一秒的不同实际值各自保留；
//! - 诊断只接受白名单枚举，读取时再次按白名单过滤，导出不信任库内值。

use crate::model::Provider;
use rusqlite::{Connection, ErrorCode, OpenFlags, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, SystemTime},
};

/// 历史数据库文件名。
pub const HISTORY_FILE_NAME: &str = "history.sqlite3";
/// 当前 schema 版本，写入 `PRAGMA user_version`。
pub const SCHEMA_VERSION: i32 = 1;
/// 默认历史保留天数。
pub const DEFAULT_HISTORY_RETENTION_DAYS: u32 = 30;
/// 默认诊断保留天数。
pub const DEFAULT_DIAGNOSTIC_RETENTION_DAYS: u32 = 7;
/// 保留期下限。
pub const MIN_RETENTION_DAYS: u32 = 1;
/// 保留期上限，避免换算溢出。
pub const MAX_RETENTION_DAYS: u32 = 3650;
/// 单次查询返回条数上限。
pub const MAX_QUERY_LIMIT: usize = 500;
/// 批量返回的区间回放上限。预测改用有界流式读取，不能在日中截断。
pub const MAX_RANGE_SAMPLES: usize = 12_000;
/// 单账号近期额度估算的原始指标字节预算。不影响趋势读数的上限。
pub const MAX_QUOTA_BYTES: usize = 4 * 1024 * 1024;
/// 单条指标 JSON 的最大字节数。
pub const MAX_METRICS_BYTES: usize = 64 * 1024;
/// 单条样本允许的最大指标数量。
pub const MAX_METRICS: usize = 64;
/// SQLite 忙等待毫秒数，保持较短以免阻塞桌面交互。
pub const BUSY_TIMEOUT_MS: u64 = 500;

/// 写入 `PRAGMA application_id` 的应用标识，用于识别本模块创建的数据库。
const APPLICATION_ID: i32 = 0x414D_4F43;
const SECONDS_PER_DAY: i64 = 86_400;

const INIT_SCHEMA_SQL: &str = "
CREATE TABLE samples (
    id INTEGER PRIMARY KEY,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL,
    sampled_unix INTEGER NOT NULL,
    metrics_json TEXT NOT NULL,
    UNIQUE (provider, account_id, sampled_unix, metrics_json)
);
CREATE INDEX samples_by_account ON samples (provider, account_id, sampled_unix DESC);
CREATE INDEX samples_by_time ON samples (sampled_unix);
CREATE TABLE diagnostics (
    id INTEGER PRIMARY KEY,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL,
    recorded_unix INTEGER NOT NULL,
    outcome TEXT NOT NULL
);
CREATE INDEX diagnostics_by_account ON diagnostics (provider, account_id, recorded_unix DESC);
CREATE INDEX diagnostics_by_time ON diagnostics (recorded_unix);
";

/// 历史存储错误。错误文本固定，不包含路径、SQL、上游消息或库内原始文本。
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("无法访问本地历史数据库")]
    Storage(#[from] io::Error),
    #[error("历史数据库繁忙，请稍后重试")]
    Busy,
    #[error("历史数据库为只读，未写入")]
    ReadOnly,
    #[error("历史数据库格式无法识别，未修改该文件")]
    UnknownDatabase,
    #[error("历史数据库版本不受支持，未修改该文件")]
    SchemaVersion,
    #[error("历史数据库内容损坏")]
    Corrupt,
    #[error("历史记录无效")]
    Invalid,
}

/// 保留期配置，天数在创建时限制到 [`MIN_RETENTION_DAYS`]..=[`MAX_RETENTION_DAYS`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryOptions {
    history_retention_days: u32,
    diagnostic_retention_days: u32,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self::new(
            DEFAULT_HISTORY_RETENTION_DAYS,
            DEFAULT_DIAGNOSTIC_RETENTION_DAYS,
        )
    }
}

impl HistoryOptions {
    pub fn new(history_retention_days: u32, diagnostic_retention_days: u32) -> Self {
        Self {
            history_retention_days: history_retention_days
                .clamp(MIN_RETENTION_DAYS, MAX_RETENTION_DAYS),
            diagnostic_retention_days: diagnostic_retention_days
                .clamp(MIN_RETENTION_DAYS, MAX_RETENTION_DAYS),
        }
    }

    pub fn history_retention_days(self) -> u32 {
        self.history_retention_days
    }

    pub fn diagnostic_retention_days(self) -> u32 {
        self.diagnostic_retention_days
    }
}

/// 诊断结果白名单。只保留固定类别，不接受原始文本、别名或上游消息。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticOutcome {
    Ok,
    NeedsAuth,
    Error,
    RateLimited,
    NetworkFailure,
    Waiting,
}

impl DiagnosticOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NeedsAuth => "needs_auth",
            Self::Error => "error",
            Self::RateLimited => "rate_limited",
            Self::NetworkFailure => "network_failure",
            Self::Waiting => "waiting",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "ok" => Some(Self::Ok),
            "needs_auth" => Some(Self::NeedsAuth),
            "error" => Some(Self::Error),
            "rate_limited" => Some(Self::RateLimited),
            "network_failure" => Some(Self::NetworkFailure),
            "waiting" => Some(Self::Waiting),
            _ => None,
        }
    }
}

/// 一条成功样本。`metrics_json` 保持写入时的原文，不重新序列化。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    pub provider: Provider,
    pub account_id: u64,
    pub sampled_unix: i64,
    pub metrics_json: String,
}

/// One bounded read. Keep usable chart data even when a damaged row
/// interrupts a calculation that needs a continuous sample history.
#[derive(Default)]
pub struct SampleBatch {
    pub samples: Vec<Sample>,
    pub newest_invalid_unix: Option<i64>,
}

/// 一条通过白名单校验的诊断记录，可直接序列化为安全导出。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticRecord {
    pub provider: Provider,
    pub account_id: u64,
    pub recorded_unix: i64,
    pub outcome: DiagnosticOutcome,
}

// SQLite grants one write transaction at a time. Queue local writers before
// BEGIN IMMEDIATE so a burst of four accounts does not exhaust the SQLite
// busy timeout on a slow disk. Readers and other database roots stay independent.
fn writer_for(root: &Path) -> Arc<Mutex<()>> {
    type Writers = Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>;
    static WRITERS: LazyLock<Writers> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut writers = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(gate) = writers.get(root).and_then(Weak::upgrade) {
        return gate;
    }
    writers.retain(|_, weak| weak.strong_count() > 0);
    let gate = Arc::new(Mutex::new(()));
    writers.insert(root.to_owned(), Arc::downgrade(&gate));
    gate
}

/// 本地历史与诊断存储。只保存路径与保留期，每次操作使用独立连接。
#[derive(Clone, Debug)]
pub struct HistoryStore {
    root: PathBuf,
    options: HistoryOptions,
}

impl HistoryStore {
    /// 使用默认保留期（历史 30 天、诊断 7 天）创建存储。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_options(root, HistoryOptions::default())
    }

    pub fn with_options(root: impl Into<PathBuf>, options: HistoryOptions) -> Self {
        Self {
            root: root.into(),
            options,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(HISTORY_FILE_NAME)
    }

    pub fn options(&self) -> HistoryOptions {
        self.options
    }

    /// 保存一条成功样本。返回 `true` 表示新增，`false` 表示完全相同的样本已存在。
    ///
    /// 清理过期记录时以 `sampled_unix` 作为当前时间。无效输入在访问文件系统前拒绝。
    pub fn record_sample(
        &self,
        provider: Provider,
        account_id: u64,
        sampled_unix: i64,
        metrics_json: &str,
    ) -> Result<bool, HistoryError> {
        validate_account(account_id)?;
        validate_time(sampled_unix)?;
        if !valid_metrics_json(metrics_json) {
            return Err(HistoryError::Invalid);
        }
        let writers = writer_for(&self.root);
        let _writer = writers.lock().unwrap_or_else(|e| e.into_inner());
        let mut conn = self.open_write()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        prepare_write(&tx)?;
        cleanup_expired(&tx, sampled_unix, self.options)?;
        let key = provider_key(provider);
        let account = account_id.to_string();
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO samples (provider, account_id, sampled_unix, metrics_json) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![key, account, sampled_unix, metrics_json],
            )
            .map_err(map_sqlite_error)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(inserted > 0)
    }

    /// 按账号查询保留期内最新的若干条样本，最新在前；条数超过 [`MAX_QUERY_LIMIT`] 时按上限返回。
    ///
    /// 缺库或尚未初始化时返回空且不创建文件。库内无效行（非白名单 Provider、非法账号或
    /// 时间、损坏的指标 JSON）会被跳过，读取不修改数据库。
    pub fn latest_samples(
        &self,
        provider: Provider,
        account_id: u64,
        limit: usize,
        now_unix: i64,
    ) -> Result<Vec<Sample>, HistoryError> {
        validate_account(account_id)?;
        validate_time(now_unix)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.reader()?
            .latest_samples(provider, account_id, limit, now_unix)
    }

    /// Reuse a read-only handle within a dashboard load or a risk assessment.
    /// Each query owns its transaction and releases it before rendering.
    pub fn reader(&self) -> Result<HistoryReader, HistoryError> {
        Ok(HistoryReader {
            conn: self.open_read()?,
            options: self.options,
        })
    }
}

pub struct HistoryReader {
    conn: Option<Connection>,
    options: HistoryOptions,
}

/// 短时缓存的失效提示，同一目录下比较。文件时间精度取决于文件系统。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryChangeToken {
    database: Option<(u64, SystemTime)>,
    wal: Option<(u64, SystemTime)>,
}

impl HistoryStore {
    /// 仅读文件元数据，不打开连接、不创建文件。回滚日志存在时跳过缓存。
    pub fn change_token(&self) -> Result<HistoryChangeToken, HistoryError> {
        fn stamp(path: &Path) -> Result<Option<(u64, SystemTime)>, HistoryError> {
            match fs::metadata(path) {
                Ok(meta) if meta.is_file() => Ok(Some((meta.len(), meta.modified()?))),
                Ok(_) => Err(HistoryError::UnknownDatabase),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            }
        }
        let path = self.path();
        if stamp(&self.root.join(format!("{HISTORY_FILE_NAME}-journal")))?.is_some() {
            return Err(HistoryError::Busy);
        }
        Ok(HistoryChangeToken {
            database: stamp(&path)?,
            wal: stamp(&self.root.join(format!("{HISTORY_FILE_NAME}-wal")))?,
        })
    }
}

impl HistoryReader {
    pub fn latest_samples(
        &mut self,
        provider: Provider,
        account_id: u64,
        limit: usize,
        now_unix: i64,
    ) -> Result<Vec<Sample>, HistoryError> {
        Ok(self
            .latest_sample_batch(provider, account_id, limit, now_unix, None)?
            .samples)
    }

    /// Keep the same chart rows, optionally including corrections back to
    /// `since` in this one cursor. Report any invalid or incomplete interval
    /// so it cannot silently be used for an estimate.
    pub fn latest_sample_batch(
        &mut self,
        provider: Provider,
        account_id: u64,
        limit: usize,
        now_unix: i64,
        since: Option<i64>,
    ) -> Result<SampleBatch, HistoryError> {
        validate_account(account_id)?;
        validate_time(now_unix)?;
        if let Some(start) = since {
            validate_time(start)?;
            if start > now_unix {
                return Err(HistoryError::Invalid);
            }
        }
        if limit == 0 {
            return Ok(SampleBatch::default());
        }
        let Some(conn) = &mut self.conn else {
            return Ok(SampleBatch::default());
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(map_sqlite_error)?;
        if matches!(inspect_schema(&tx)?, SchemaState::Empty) {
            return Ok(SampleBatch::default());
        }
        let limit = limit.min(MAX_QUERY_LIMIT);
        let cutoff = retention_cutoff(now_unix, self.options.history_retention_days());
        let mut statement = tx
            .prepare_cached(
                "SELECT provider, account_id, sampled_unix, metrics_json FROM samples \
                 WHERE provider = ?1 AND account_id = ?2 AND sampled_unix >= ?3 AND sampled_unix <= ?4 \
                 ORDER BY sampled_unix DESC, id DESC",
            )
            .map_err(map_sqlite_error)?;
        let key = provider_key(provider);
        let account = account_id.to_string();
        let mut rows = statement
            .query(params![key, account, cutoff, now_unix])
            .map_err(map_sqlite_error)?;
        let mut batch = SampleBatch::default();
        let mut bytes = 0usize;
        while let Some(row) = rows.next().map_err(map_sqlite_error)? {
            let extra = batch.samples.len() >= limit;
            if let Some(start) = since
                && extra
                && row.get::<_, i64>(2).is_ok_and(|t| t < start)
            {
                break;
            }
            if let Some(sample) = read_sample(row, provider, account_id) {
                bytes = bytes.saturating_add(sample.metrics_json.len());
                if extra && (bytes > MAX_QUOTA_BYTES || batch.samples.len() >= MAX_RANGE_SAMPLES) {
                    batch.newest_invalid_unix = Some(sample.sampled_unix);
                    break;
                }
                batch.samples.push(sample);
            } else if batch.newest_invalid_unix.is_none() {
                batch.newest_invalid_unix = Some(row.get(2).unwrap_or(now_unix));
            }
            if batch.samples.len() >= limit
                && (since.is_none() || batch.newest_invalid_unix.is_some())
            {
                break;
            }
        }
        Ok(batch)
    }

    /// 在保留期和预测窗口内按 (采样秒，写入顺序) 扫描，避免先收集整个区间。
    /// 最多八天，支持每秒采集，另留一批同秒更正。超限时调用方必须丢弃
    /// 已访问的样本，不能用残缺数据预测。回调仅做本地计算。
    pub fn visit_forecast_samples(
        &mut self,
        provider: Provider,
        account_id: u64,
        since_unix: i64,
        now_unix: i64,
        mut visit: impl FnMut(Sample),
    ) -> Result<(), HistoryError> {
        validate_account(account_id)?;
        validate_time(since_unix)?;
        validate_time(now_unix)?;
        let span = now_unix.saturating_sub(since_unix);
        if !(0..=8 * SECONDS_PER_DAY).contains(&span) {
            return Err(HistoryError::Invalid);
        }
        let rows = span as usize + 1 + MAX_RANGE_SAMPLES;
        self.visit_range(
            provider,
            account_id,
            since_unix..=now_unix,
            now_unix,
            rows,
            |sample| {
                visit(sample);
                true
            },
        )
    }

    fn visit_range(
        &mut self,
        provider: Provider,
        account_id: u64,
        range: std::ops::RangeInclusive<i64>,
        now_unix: i64,
        mut row_budget: usize,
        mut visit: impl FnMut(Sample) -> bool,
    ) -> Result<(), HistoryError> {
        let Some(conn) = &mut self.conn else {
            return Ok(());
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(map_sqlite_error)?;
        if matches!(inspect_schema(&tx)?, SchemaState::Empty) {
            return Ok(());
        }
        let cutoff = retention_cutoff(now_unix, self.options.history_retention_days());
        let start = (*range.start()).max(cutoff);
        let end = (*range.end()).min(now_unix);
        if start > end {
            return Ok(());
        }
        let mut statement = tx
            .prepare_cached(
                "SELECT provider, account_id, sampled_unix, metrics_json FROM samples \
                 WHERE provider = ?1 AND account_id = ?2 AND sampled_unix >= ?3 AND sampled_unix <= ?4 \
                 ORDER BY sampled_unix ASC, id ASC",
            )
            .map_err(map_sqlite_error)?;
        let key = provider_key(provider);
        let account = account_id.to_string();
        let mut rows = statement
            .query(params![key, account, start, end])
            .map_err(map_sqlite_error)?;
        while let Some(row) = rows.next().map_err(map_sqlite_error)? {
            row_budget = row_budget.checked_sub(1).ok_or(HistoryError::Invalid)?;
            if let Some(sample) = read_sample(row, provider, account_id)
                && !visit(sample)
            {
                break;
            }
        }
        Ok(())
    }
}
impl HistoryStore {
    /// 按账号读取 `[since_unix, until_unix]` 内保留期的有效样本，按时间升序。
    /// 最多返回 MAX_RANGE_SAMPLES 条；缺库或尚未初始化时返回空且不创建文件。
    pub fn range_samples(
        &self,
        provider: Provider,
        account_id: u64,
        since_unix: i64,
        until_unix: i64,
        now_unix: i64,
        limit: usize,
    ) -> Result<Vec<Sample>, HistoryError> {
        validate_account(account_id)?;
        validate_time(since_unix)?;
        validate_time(until_unix)?;
        validate_time(now_unix)?;
        if since_unix > until_unix || limit == 0 {
            return Ok(Vec::new());
        }
        let mut samples = Vec::new();
        let limit = limit.min(MAX_RANGE_SAMPLES);
        self.reader()?.visit_range(
            provider,
            account_id,
            since_unix..=until_unix,
            now_unix,
            usize::MAX,
            |sample| {
                samples.push(sample);
                samples.len() < limit
            },
        )?;
        Ok(samples)
    }

    /// 记录一条白名单诊断。清理过期记录时以 `recorded_unix` 作为当前时间。
    pub fn record_diagnostic(
        &self,
        provider: Provider,
        account_id: u64,
        recorded_unix: i64,
        outcome: DiagnosticOutcome,
    ) -> Result<(), HistoryError> {
        validate_account(account_id)?;
        validate_time(recorded_unix)?;
        let writers = writer_for(&self.root);
        let _writer = writers.lock().unwrap_or_else(|e| e.into_inner());
        let mut conn = self.open_write()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        prepare_write(&tx)?;
        cleanup_expired(&tx, recorded_unix, self.options)?;
        let key = provider_key(provider);
        let account = account_id.to_string();
        tx.execute(
            "INSERT INTO diagnostics (provider, account_id, recorded_unix, outcome) \
             VALUES (?1, ?2, ?3, ?4)",
            params![key, account, recorded_unix, outcome.as_str()],
        )
        .map_err(map_sqlite_error)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(())
    }

    /// 按账号导出保留期内最新的若干条诊断，最新在前；条数超过 [`MAX_QUERY_LIMIT`] 时按上限返回。
    ///
    /// 导出只信任白名单：库内 Provider、账号、时间或结果不合法的行会被跳过，不返回原始文本。
    /// 缺库或尚未初始化时返回空且不创建文件。
    pub fn export_diagnostics(
        &self,
        provider: Provider,
        account_id: u64,
        limit: usize,
        now_unix: i64,
    ) -> Result<Vec<DiagnosticRecord>, HistoryError> {
        validate_account(account_id)?;
        validate_time(now_unix)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(mut conn) = self.open_read()? else {
            return Ok(Vec::new());
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(map_sqlite_error)?;
        if matches!(inspect_schema(&tx)?, SchemaState::Empty) {
            return Ok(Vec::new());
        }
        let limit = limit.min(MAX_QUERY_LIMIT);
        let cutoff = retention_cutoff(now_unix, self.options.diagnostic_retention_days());
        let mut statement = tx
            .prepare(
                "SELECT provider, account_id, recorded_unix, outcome FROM diagnostics \
                 WHERE provider = ?1 AND account_id = ?2 AND recorded_unix >= ?3 AND recorded_unix <= ?4 \
                 ORDER BY recorded_unix DESC, id DESC",
            )
            .map_err(map_sqlite_error)?;
        let key = provider_key(provider);
        let account = account_id.to_string();
        let mut rows = statement
            .query(params![key, account, cutoff, now_unix])
            .map_err(map_sqlite_error)?;
        let mut records = Vec::new();
        while records.len() < limit {
            let Some(row) = rows.next().map_err(map_sqlite_error)? else {
                break;
            };
            if let Some(record) = read_diagnostic(row, provider, account_id) {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// 清空指定账号的历史样本和诊断，返回删除的行数。其他账号和外部登录不受影响。
    ///
    /// 缺库或尚未初始化时返回 0 且不创建文件；未知数据库或只读文件返回错误。
    pub fn clear_account(
        &self,
        provider: Provider,
        account_id: u64,
    ) -> Result<usize, HistoryError> {
        validate_account(account_id)?;
        let writers = writer_for(&self.root);
        let _writer = writers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut conn) = self.open_existing_write()? else {
            return Ok(0);
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        if matches!(inspect_schema(&tx)?, SchemaState::Empty) {
            return Ok(0);
        }
        let key = provider_key(provider);
        let account = account_id.to_string();
        let samples = tx
            .execute(
                "DELETE FROM samples WHERE provider = ?1 AND account_id = ?2",
                params![key, account],
            )
            .map_err(map_sqlite_error)?;
        let diagnostics = tx
            .execute(
                "DELETE FROM diagnostics WHERE provider = ?1 AND account_id = ?2",
                params![key, account],
            )
            .map_err(map_sqlite_error)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(samples + diagnostics)
    }

    /// 按保留期清理所有账号的过期样本和诊断，返回删除的行数。
    ///
    /// 缺库或尚未初始化时返回 0 且不创建文件。
    pub fn cleanup(&self, now_unix: i64) -> Result<usize, HistoryError> {
        validate_time(now_unix)?;
        let writers = writer_for(&self.root);
        let _writer = writers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut conn) = self.open_existing_write()? else {
            return Ok(0);
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        if matches!(inspect_schema(&tx)?, SchemaState::Empty) {
            return Ok(0);
        }
        let deleted = cleanup_expired(&tx, now_unix, self.options)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(deleted)
    }

    fn open_write(&self) -> Result<Connection, HistoryError> {
        fs::create_dir_all(&self.root)?;
        let path = self.path();
        let result = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        );
        let conn = match result {
            Ok(conn) => conn,
            Err(error) if is_cannot_open(&error) => match fs::metadata(&path) {
                Ok(metadata) if !metadata.is_file() => return Err(HistoryError::UnknownDatabase),
                _ => return Err(HistoryError::Storage(io::Error::other("history"))),
            },
            Err(error) => return Err(map_sqlite_error(error)),
        };
        configure(&conn)?;
        Ok(conn)
    }

    fn open_existing_write(&self) -> Result<Option<Connection>, HistoryError> {
        self.open_existing(OpenFlags::SQLITE_OPEN_READ_WRITE)
    }

    fn open_read(&self) -> Result<Option<Connection>, HistoryError> {
        self.open_existing(OpenFlags::SQLITE_OPEN_READ_ONLY)
    }

    fn open_existing(&self, flags: OpenFlags) -> Result<Option<Connection>, HistoryError> {
        let path = self.path();
        match fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => return Err(HistoryError::UnknownDatabase),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(HistoryError::Storage(error)),
        }
        match Connection::open_with_flags(&path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX) {
            Ok(conn) => {
                configure(&conn)?;
                Ok(Some(conn))
            }
            // 打开瞬间文件被删除时按缺库处理；目录、权限等仍返回安全错误。
            Err(error) if is_cannot_open(&error) => match fs::metadata(&path) {
                Err(io_error) if io_error.kind() == io::ErrorKind::NotFound => Ok(None),
                Ok(metadata) if !metadata.is_file() => Err(HistoryError::UnknownDatabase),
                Ok(_) => Err(HistoryError::Storage(io::Error::other("history"))),
                Err(io_error) => Err(HistoryError::Storage(io_error)),
            },
            Err(error) => Err(map_sqlite_error(error)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchemaState {
    Empty,
    Ready,
}

fn is_cannot_open(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(failure, _) if failure.code == ErrorCode::CannotOpen
    )
}

fn configure(conn: &Connection) -> Result<(), HistoryError> {
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))
        .map_err(map_sqlite_error)?;
    Ok(())
}

fn header_values(conn: &Connection) -> Result<(i32, i32), HistoryError> {
    let application_id: i32 = conn
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(map_sqlite_error)?;
    let version: i32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(map_sqlite_error)?;
    Ok((application_id, version))
}

fn object_count(conn: &Connection) -> Result<i64, HistoryError> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
        [],
        |row| row.get(0),
    )
    .map_err(map_sqlite_error)
}

fn has_columns(conn: &Connection, table: &str, expected: &[&str]) -> Result<bool, HistoryError> {
    let mut columns: Vec<String> = Vec::new();
    conn.pragma(None, "table_info", table, |row| {
        columns.push(row.get::<_, String>(1)?);
        Ok(())
    })
    .map_err(map_sqlite_error)?;
    Ok(expected
        .iter()
        .all(|name| columns.iter().any(|column| column == name)))
}

fn verify_tables(conn: &Connection) -> Result<(), HistoryError> {
    let samples = has_columns(
        conn,
        "samples",
        &["provider", "account_id", "sampled_unix", "metrics_json"],
    )?;
    let diagnostics = has_columns(
        conn,
        "diagnostics",
        &["provider", "account_id", "recorded_unix", "outcome"],
    )?;
    if samples && diagnostics {
        Ok(())
    } else {
        Err(HistoryError::Corrupt)
    }
}

fn inspect_schema(conn: &Connection) -> Result<SchemaState, HistoryError> {
    let (application_id, version) = header_values(conn)?;
    if application_id == APPLICATION_ID {
        if version != SCHEMA_VERSION {
            return Err(HistoryError::SchemaVersion);
        }
        verify_tables(conn)?;
        return Ok(SchemaState::Ready);
    }
    if application_id == 0 && version == 0 && object_count(conn)? == 0 {
        return Ok(SchemaState::Empty);
    }
    Err(HistoryError::UnknownDatabase)
}

fn prepare_write(conn: &Connection) -> Result<(), HistoryError> {
    if matches!(inspect_schema(conn)?, SchemaState::Empty) {
        conn.execute_batch(INIT_SCHEMA_SQL)
            .map_err(map_sqlite_error)?;
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .map_err(map_sqlite_error)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(map_sqlite_error)?;
    }
    Ok(())
}

fn cleanup_expired(
    conn: &Connection,
    now_unix: i64,
    options: HistoryOptions,
) -> Result<usize, HistoryError> {
    let history_cutoff = retention_cutoff(now_unix, options.history_retention_days());
    let diagnostic_cutoff = retention_cutoff(now_unix, options.diagnostic_retention_days());
    let samples = conn
        .execute(
            "DELETE FROM samples WHERE sampled_unix < ?1",
            params![history_cutoff],
        )
        .map_err(map_sqlite_error)?;
    let diagnostics = conn
        .execute(
            "DELETE FROM diagnostics WHERE recorded_unix < ?1",
            params![diagnostic_cutoff],
        )
        .map_err(map_sqlite_error)?;
    Ok(samples + diagnostics)
}

fn retention_cutoff(now_unix: i64, days: u32) -> i64 {
    let seconds = i64::from(days).saturating_mul(SECONDS_PER_DAY);
    now_unix.saturating_sub(seconds)
}

fn read_sample(row: &Row<'_>, provider: Provider, account_id: u64) -> Option<Sample> {
    let provider_text: String = row.get(0).ok()?;
    let account_text: String = row.get(1).ok()?;
    let sampled_unix: i64 = row.get(2).ok()?;
    let metrics_json: String = row.get(3).ok()?;
    if provider_from_key(&provider_text) != Some(provider)
        || parse_account_id(&account_text) != Some(account_id)
        || sampled_unix < 0
        || !valid_metrics_json(&metrics_json)
    {
        return None;
    }
    Some(Sample {
        provider,
        account_id,
        sampled_unix,
        metrics_json,
    })
}

fn read_diagnostic(row: &Row<'_>, provider: Provider, account_id: u64) -> Option<DiagnosticRecord> {
    let provider_text: String = row.get(0).ok()?;
    let account_text: String = row.get(1).ok()?;
    let recorded_unix: i64 = row.get(2).ok()?;
    let outcome_text: String = row.get(3).ok()?;
    if provider_from_key(&provider_text) != Some(provider)
        || parse_account_id(&account_text) != Some(account_id)
        || recorded_unix < 0
    {
        return None;
    }
    let outcome = DiagnosticOutcome::from_key(&outcome_text)?;
    Some(DiagnosticRecord {
        provider,
        account_id,
        recorded_unix,
        outcome,
    })
}

fn validate_account(account_id: u64) -> Result<(), HistoryError> {
    if account_id == 0 {
        Err(HistoryError::Invalid)
    } else {
        Ok(())
    }
}

fn validate_time(unix: i64) -> Result<(), HistoryError> {
    if unix < 0 {
        Err(HistoryError::Invalid)
    } else {
        Ok(())
    }
}

fn valid_metrics_json(metrics_json: &str) -> bool {
    if metrics_json.is_empty() || metrics_json.len() > MAX_METRICS_BYTES {
        return false;
    }
    let Ok(serde_json::Value::Array(items)) =
        serde_json::from_str::<serde_json::Value>(metrics_json)
    else {
        return false;
    };
    !items.is_empty()
        && items.len() <= MAX_METRICS
        && items.iter().all(serde_json::Value::is_object)
}

fn parse_account_id(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 20 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    let id: u64 = text.parse().ok()?;
    (id != 0).then_some(id)
}

fn provider_key(provider: Provider) -> &'static str {
    match provider {
        Provider::ClaudeCode => "claude_code",
        Provider::Codex => "codex",
        Provider::Cursor => "cursor",
        Provider::GithubCopilot => "github_copilot",
        Provider::Deepseek => "deepseek",
        Provider::Kimi => "kimi",
        Provider::Glm => "glm",
        Provider::Siliconflow => "siliconflow",
        Provider::Openrouter => "openrouter",
    }
}

fn provider_from_key(key: &str) -> Option<Provider> {
    match key {
        "claude_code" => Some(Provider::ClaudeCode),
        "codex" => Some(Provider::Codex),
        "cursor" => Some(Provider::Cursor),
        "github_copilot" => Some(Provider::GithubCopilot),
        "deepseek" => Some(Provider::Deepseek),
        "kimi" => Some(Provider::Kimi),
        "glm" => Some(Provider::Glm),
        "siliconflow" => Some(Provider::Siliconflow),
        "openrouter" => Some(Provider::Openrouter),
        _ => None,
    }
}

fn map_sqlite_error(error: rusqlite::Error) -> HistoryError {
    match error {
        rusqlite::Error::SqliteFailure(failure, _) => match failure.code {
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => HistoryError::Busy,
            ErrorCode::ReadOnly => HistoryError::ReadOnly,
            ErrorCode::NotADatabase => HistoryError::UnknownDatabase,
            ErrorCode::DatabaseCorrupt => HistoryError::Corrupt,
            _ => HistoryError::Storage(io::Error::other("history")),
        },
        _ => HistoryError::Storage(io::Error::other("history")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_keys_round_trip_all_variants() {
        let providers = [
            Provider::ClaudeCode,
            Provider::Codex,
            Provider::Cursor,
            Provider::GithubCopilot,
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Glm,
            Provider::Siliconflow,
            Provider::Openrouter,
        ];
        for provider in providers {
            assert_eq!(provider_from_key(provider_key(provider)), Some(provider));
        }
        assert_eq!(provider_key(Provider::GithubCopilot), "github_copilot");
        assert_eq!(provider_from_key("claude"), None);
        assert_eq!(provider_from_key("DeepSeek"), None);
    }

    #[test]
    fn account_ids_must_be_canonical_positive_decimals() {
        assert_eq!(parse_account_id("7"), Some(7));
        assert_eq!(parse_account_id("18446744073709551615"), Some(u64::MAX));
        for bad in [
            "",
            "0",
            "07",
            "-1",
            "+1",
            " 7",
            "7 ",
            "7\n",
            "abc",
            "18446744073709551616",
            "123456789012345678901",
        ] {
            assert_eq!(parse_account_id(bad), None, "accepted {bad:?}");
        }
    }

    #[test]
    fn metrics_json_requires_bounded_non_empty_object_array() {
        assert!(valid_metrics_json(r#"[{"kind":"balance"}]"#));
        assert!(!valid_metrics_json(""));
        assert!(!valid_metrics_json("{}"));
        assert!(!valid_metrics_json("[]"));
        assert!(!valid_metrics_json("[1]"));
        assert!(!valid_metrics_json(r#"[{"kind":"balance"}] extra"#));
        let max = format!("[{}]", vec![r#"{"kind":"balance"}"#; MAX_METRICS].join(","));
        assert!(valid_metrics_json(&max));
        let over = format!(
            "[{}]",
            vec![r#"{"kind":"balance"}"#; MAX_METRICS + 1].join(",")
        );
        assert!(!valid_metrics_json(&over));
        let huge = format!(
            r#"[{{"kind":"balance","value":"{}"}}]"#,
            "1".repeat(MAX_METRICS_BYTES)
        );
        assert!(!valid_metrics_json(&huge));
    }

    #[test]
    fn outcomes_use_whitelist_names() {
        for (outcome, key) in [
            (DiagnosticOutcome::Ok, "ok"),
            (DiagnosticOutcome::NeedsAuth, "needs_auth"),
            (DiagnosticOutcome::Error, "error"),
            (DiagnosticOutcome::RateLimited, "rate_limited"),
            (DiagnosticOutcome::NetworkFailure, "network_failure"),
            (DiagnosticOutcome::Waiting, "waiting"),
        ] {
            assert_eq!(outcome.as_str(), key);
            assert_eq!(DiagnosticOutcome::from_key(key), Some(outcome));
            assert_eq!(
                serde_json::to_string(&outcome).unwrap(),
                format!("\"{key}\"")
            );
        }
        assert_eq!(DiagnosticOutcome::from_key("OK"), None);
        assert_eq!(DiagnosticOutcome::from_key("error: secret"), None);
    }

    #[test]
    fn retention_cutoff_saturates() {
        assert_eq!(
            retention_cutoff(100 * SECONDS_PER_DAY, 30),
            70 * SECONDS_PER_DAY
        );
        assert_eq!(retention_cutoff(0, 1), -SECONDS_PER_DAY);
        assert_eq!(
            retention_cutoff(i64::MAX, 30),
            i64::MAX - 30 * SECONDS_PER_DAY
        );
        assert_eq!(retention_cutoff(i64::MIN, 30), i64::MIN);
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    const SAMPLE: &str = r#"[{"kind":"balance","currency":"CNY","available":"0.31"}]"#;
    #[test]
    fn damaged_sample_reports_a_gap_but_keeps_the_valid_trend() {
        let tmp = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(tmp.path());
        for t in 1..=5 {
            store.record_sample(Provider::Kimi, 1, t, SAMPLE).unwrap();
        }
        Connection::open(store.path())
            .unwrap()
            .execute(
                "UPDATE samples SET metrics_json = 'invalid' WHERE sampled_unix IN (2,4)",
                [],
            )
            .unwrap();
        let mut db = store.reader().unwrap();
        let batch = db
            .latest_sample_batch(Provider::Kimi, 1, 168, 5, None)
            .unwrap();
        assert_eq!(batch.newest_invalid_unix, Some(4));
        assert_eq!(
            batch
                .samples
                .iter()
                .map(|s| s.sampled_unix)
                .collect::<Vec<_>>(),
            [5, 3, 1]
        );
        assert_eq!(
            db.latest_samples(Provider::Kimi, 1, 168, 5).unwrap(),
            batch.samples
        );
        assert!(
            db.latest_sample_batch(Provider::Kimi, 1, 1, 5, None)
                .unwrap()
                .newest_invalid_unix
                .is_none()
        );
    }
    #[test]
    fn one_read_can_span_a_dense_window_without_changing_the_normal_query_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(tmp.path());
        store.record_sample(Provider::Kimi, 1, 1, SAMPLE).unwrap();
        let mut db = store.open_write().unwrap();
        let tx = db.transaction().unwrap();
        {
            let mut insert=tx.prepare("INSERT INTO samples(provider,account_id,sampled_unix,metrics_json) VALUES(?1,?2,?3,?4)").unwrap();
            let key = provider_key(Provider::Kimi);
            for t in 2..=1850 {
                insert.execute(params![key, "1", t, SAMPLE]).unwrap();
            }
            let large = SAMPLE.to_owned() + &" ".repeat(MAX_METRICS_BYTES - SAMPLE.len());
            for t in 1..=80 {
                insert.execute(params![key, "2", t, large]).unwrap();
            }
        }
        tx.commit().unwrap();
        drop(db);
        let mut reader = store.reader().unwrap();
        let all = reader
            .latest_sample_batch(Provider::Kimi, 1, 168, 1850, Some(50))
            .unwrap();
        assert_eq!(all.samples.len(), 1801);
        assert_eq!(all.samples.last().unwrap().sampled_unix, 50);
        assert!(all.newest_invalid_unix.is_none());
        assert_eq!(
            reader.latest_samples(Provider::Kimi, 1, 168, 1850).unwrap(),
            all.samples[..168]
        );
        let capped = reader
            .latest_sample_batch(Provider::Kimi, 2, 3, 80, Some(1))
            .unwrap();
        assert!(capped.newest_invalid_unix.is_some());
        assert_eq!(capped.samples.len(), MAX_QUOTA_BYTES / MAX_METRICS_BYTES);
        assert_eq!(
            &capped.samples[..3],
            reader.latest_samples(Provider::Kimi, 2, 3, 80).unwrap()
        );
    }

    #[test]
    fn one_handle_keeps_query_boundaries_limits_and_writer_access() {
        let tmp = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(tmp.path());
        assert!(
            store
                .reader()
                .unwrap()
                .latest_samples(Provider::Kimi, 1, 168, 10)
                .unwrap()
                .is_empty()
        );
        assert!(!store.path().exists());
        for (i, p) in Provider::ALL.into_iter().enumerate() {
            store.record_sample(p, i as u64 + 1, 10, SAMPLE).unwrap();
        }
        let mut db = store.reader().unwrap();
        for (i, p) in Provider::ALL.into_iter().enumerate() {
            let id = i as u64 + 1;
            assert_eq!(
                db.latest_samples(p, id, 168, 10).unwrap(),
                store.latest_samples(p, id, 168, 10).unwrap()
            );
            assert!(db.latest_samples(p, id + 1, 168, 10).unwrap().is_empty());
            assert!(db.latest_samples(p, id, 168, 9).unwrap().is_empty());
            assert!(db.latest_samples(p, 0, 168, 10).is_err());
        }
        store.record_sample(Provider::Kimi, 1, 11, SAMPLE).unwrap();
        assert_eq!(
            db.latest_samples(Provider::Kimi, 1, 1, 11).unwrap()[0].sampled_unix,
            11
        );
    }
    #[test]
    #[ignore = "local comparative performance measurement"]
    fn compare_dashboard_read_cost() {
        use std::time::Instant;
        let tmp = tempfile::tempdir().unwrap();
        let store = HistoryStore::new(tmp.path());
        for (i, p) in Provider::ALL.into_iter().enumerate() {
            for tick in 0..12 {
                store
                    .record_sample(p, i as u64 + 1, 10 + tick, SAMPLE)
                    .unwrap();
            }
        }
        let mut old = vec![];
        let mut batch = vec![];
        for round in 0..51 {
            for cached in [round % 2 == 0, round % 2 != 0] {
                let start = Instant::now();
                let mut handle = cached.then(|| store.reader().unwrap());
                let mut count = 0;
                for (i, p) in Provider::ALL.into_iter().enumerate() {
                    let id = i as u64 + 1;
                    let rows = match &mut handle {
                        Some(db) => db.latest_samples(p, id, 168, 42),
                        None => store.latest_samples(p, id, 168, 42),
                    }
                    .unwrap();
                    count += std::hint::black_box(rows).len();
                }
                drop(handle);
                assert_eq!(count, 108);
                if round != 0 {
                    if cached { &mut batch } else { &mut old }.push(start.elapsed().as_micros());
                }
            }
        }
        old.sort();
        batch.sort();
        println!(
            "9 accounts x 12 samples, n=50: separate median {} us p90 {} us, shared median {} us p90 {} us",
            old[24], old[44], batch[24], batch[44]
        );
    }
}
