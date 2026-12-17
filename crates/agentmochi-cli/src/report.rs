//! `refresh` 与 `status --json` 的单一 JSON 输出。
//!
//! 指标只包含已知类型的字段与单位；未知值保持 `null`。缓存复用同一组类型，
//! 因此不会保存别名、密钥原文或上游自由文本。

use agentmochi_adapters::{BalanceMetric, CreditsState, Decimal, GlmLimit, QuotaCredits};
use agentmochi_core::{config::ConfigError, model::Provider};
use serde::{Deserialize, Serialize};
use std::{error::Error, fmt};

use crate::quota::QuotaDetail;

pub const REPORT_SCHEMA_VERSION: u32 = 1;
pub const MAX_METRICS: usize = 32;

/// 命令级错误。只包含固定中文类别，不携带上游正文或密钥。
#[derive(Debug)]
pub enum CommandError {
    Config(ConfigError),
    AccountNotFound,
    Usage(&'static str),
    Output,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(f, "{error}"),
            Self::AccountNotFound => write!(f, "找不到该账号"),
            Self::Usage(message) => write!(f, "{message}"),
            Self::Output => write!(f, "无法生成输出"),
        }
    }
}

impl Error for CommandError {}

impl From<ConfigError> for CommandError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

/// 本地额度/积分类指标。带明确单位：窗口时长、百分比与重置 Unix 秒。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CliMetric {
    Quota {
        limit_id: String,
        duration_minutes: Option<u32>,
        reset_at_unix: Option<i64>,
        used_percent: Option<Decimal>,
        remaining_percent: Option<Decimal>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expired: Option<bool>,
    },
    CodexCredits {
        limit_id: String,
        state: CreditsState,
        has_credits: Option<bool>,
        unlimited: Option<bool>,
        balance: Option<Decimal>,
    },
}

/// 输出与缓存共用的安全指标集合。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SafeMetric {
    Balance(BalanceMetric),
    Glm(GlmLimit),
    Cli(CliMetric),
}

/// 单个账号在 `refresh` 或 `status --json` 中的输出项。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountReport {
    pub account_id: u64,
    pub alias: String,
    pub provider: Provider,
    pub status: &'static str,
    pub stale: bool,
    pub last_success_unix: Option<i64>,
    pub metrics: Vec<SafeMetric>,
}

impl AccountReport {
    pub fn new(
        account: &agentmochi_core::model::Account,
        status: &'static str,
        stale: bool,
        last_success_unix: Option<i64>,
        metrics: Vec<SafeMetric>,
    ) -> Self {
        Self {
            account_id: account.id,
            alias: account.alias.clone(),
            provider: account.provider,
            status,
            stale,
            last_success_unix,
            metrics,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub schema_version: u32,
    pub accounts: Vec<AccountReport>,
}

impl Report {
    pub fn new(accounts: Vec<AccountReport>) -> Self {
        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            accounts,
        }
    }

    pub fn to_json(&self) -> Result<String, CommandError> {
        serde_json::to_string_pretty(self).map_err(|_| CommandError::Output)
    }
}

pub fn balance_metrics(metrics: Vec<BalanceMetric>) -> Vec<SafeMetric> {
    metrics.into_iter().map(SafeMetric::Balance).collect()
}

pub fn glm_metrics(limits: Vec<GlmLimit>) -> Vec<SafeMetric> {
    limits.into_iter().map(SafeMetric::Glm).collect()
}

pub fn quota_metrics(details: &[QuotaDetail]) -> Vec<SafeMetric> {
    details
        .iter()
        .map(|detail| {
            SafeMetric::Cli(CliMetric::Quota {
                limit_id: detail.window.limit_id.clone(),
                duration_minutes: detail.window.duration_minutes,
                reset_at_unix: detail.window.reset_at_unix,
                used_percent: detail.window.used_percent,
                remaining_percent: detail.remaining_percent,
                expired: detail.expired,
            })
        })
        .collect()
}

pub fn codex_credits_metrics(credits: &[QuotaCredits]) -> Vec<SafeMetric> {
    credits
        .iter()
        .map(|credits| {
            SafeMetric::Cli(CliMetric::CodexCredits {
                limit_id: credits.limit_id.clone(),
                state: credits.state,
                has_credits: credits.has_credits,
                unlimited: credits.unlimited,
                balance: credits.balance,
            })
        })
        .collect()
}
