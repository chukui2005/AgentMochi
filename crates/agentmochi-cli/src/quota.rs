//! 额度命令的共享输出与错误类型。

use agentmochi_adapters::{Decimal, QuotaCredits};
use agentmochi_core::{
    config::ConfigError,
    model::{Metric, Provider, QuotaWindow, Snapshot, Status},
};
use serde::Serialize;
use std::{
    error::Error,
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::codex::CodexError;

pub const CLAUDE_SOURCE: &str = "statusline_sample";
pub const CODEX_SOURCE: &str = "codex_app_server";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuotaDetail {
    #[serde(flatten)]
    pub window: QuotaWindow,
    pub remaining_percent: Option<Decimal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired: Option<bool>,
}

impl QuotaDetail {
    pub fn new(window: QuotaWindow) -> Self {
        let remaining_percent = window.remaining_percent();
        Self {
            window,
            remaining_percent,
            expired: None,
        }
    }

    pub fn with_expired(mut self, expired: bool) -> Self {
        self.expired = Some(expired);
        self
    }
}

#[derive(Debug, Serialize)]
pub struct QuotaOutput {
    pub schema_version: u32,
    pub provider: Provider,
    pub account_id: u64,
    pub alias: String,
    pub status: &'static str,
    pub source: &'static str,
    pub stale: bool,
    pub observed_at_unix: Option<i64>,
    pub refresh_seconds: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<i64>,
    pub summary: Option<QuotaDetail>,
    pub details: Vec<QuotaDetail>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<QuotaCredits>,
}

impl QuotaOutput {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Provider,
        account_id: u64,
        alias: &str,
        status: &'static str,
        source: &'static str,
        stale: bool,
        observed_at_unix: Option<i64>,
        refresh_seconds: u32,
        expires_at_unix: Option<i64>,
        details: Vec<QuotaDetail>,
        credits: Vec<QuotaCredits>,
    ) -> Self {
        let summary = tightest_detail(provider, account_id, observed_at_unix, &details);
        Self {
            schema_version: 1,
            provider,
            account_id,
            alias: alias.to_owned(),
            status,
            source,
            stale,
            observed_at_unix,
            refresh_seconds,
            expires_at_unix,
            summary,
            details,
            credits,
        }
    }

    pub fn to_json(&self) -> Result<String, QuotaError> {
        serde_json::to_string_pretty(self).map_err(|_| QuotaError::Output)
    }
}

/// 复用 core 的 `Snapshot::tightest_window` 选择剩余最少的有效窗口。
fn tightest_detail(
    provider: Provider,
    account_id: u64,
    observed_at_unix: Option<i64>,
    details: &[QuotaDetail],
) -> Option<QuotaDetail> {
    let snapshot = Snapshot {
        provider,
        account_id,
        status: Status::Ok,
        last_success_unix: observed_at_unix,
        metrics: details
            .iter()
            .map(|detail| Metric::Quota {
                window: detail.window.clone(),
            })
            .collect(),
    };
    let tightest = snapshot.tightest_window()?;
    details
        .iter()
        .find(|detail| &detail.window == tightest)
        .cloned()
}

#[derive(Debug)]
pub enum QuotaError {
    Config(ConfigError),
    AccountNotFound,
    Disabled,
    UnsupportedProvider,
    CodexExeRequired,
    CodexExeNotAllowed,
    Cancelled,
    Codex(CodexError),
    Output,
}

impl fmt::Display for QuotaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::AccountNotFound => write!(f, "找不到该账号"),
            Self::Disabled => write!(f, "账号未启用，未读取额度数据"),
            Self::UnsupportedProvider => {
                write!(f, "该服务暂不支持额度查询，未读取凭据，未启动客户端")
            }
            Self::CodexExeRequired => {
                write!(f, "Codex 额度查询需要 --codex-exe <绝对 codex.exe 路径>")
            }
            Self::CodexExeNotAllowed => {
                write!(f, "该账号不是 Codex，不接受 --codex-exe")
            }
            Self::Cancelled => write!(f, "已取消，未启动 Codex app-server"),
            Self::Codex(error) => write!(f, "{error}"),
            Self::Output => write!(f, "无法生成输出"),
        }
    }
}

impl Error for QuotaError {}

impl From<ConfigError> for QuotaError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

impl From<CodexError> for QuotaError {
    fn from(error: CodexError) -> Self {
        Self::Codex(error)
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
