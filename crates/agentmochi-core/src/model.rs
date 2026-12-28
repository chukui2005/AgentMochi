use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    ClaudeCode,
    Codex,
    Cursor,
    GithubCopilot,
    Deepseek,
    Kimi,
    Glm,
    Siliconflow,
    Openrouter,
}

impl Provider {
    pub fn uses_api_key(self) -> bool {
        matches!(
            self,
            Self::Deepseek | Self::Kimi | Self::Openrouter | Self::Glm
        )
    }

    pub fn local_only(self) -> bool {
        matches!(self, Self::Cursor | Self::Siliconflow)
    }

    pub const ALL: [Provider; 9] = [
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// Globally unique within this installation. Also identifies the local credential.
    pub id: u64,
    pub provider: Provider,
    pub alias: String,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub limit_id: String,
    pub duration_minutes: Option<u32>,
    pub reset_at_unix: Option<i64>,
    pub used_percent: Option<Decimal>,
}

impl QuotaWindow {
    pub fn remaining_percent(&self) -> Option<Decimal> {
        let used = self.used_percent?;
        (Decimal::ZERO..=Decimal::ONE_HUNDRED)
            .contains(&used)
            .then(|| Decimal::ONE_HUNDRED - used)
    }
}

/// Amounts use decimal strings on the wire. Missing observations are never zero-filled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Metric {
    Balance {
        currency: String,
        available: Option<Decimal>,
    },
    KeyLimit {
        currency: String,
        remaining: Option<Decimal>,
        reset_at_unix: Option<i64>,
    },
    Credits {
        remaining: Option<Decimal>,
    },
    Quota {
        window: QuotaWindow,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    NeedsAuth,
    Error,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub provider: Provider,
    pub account_id: u64,
    pub status: Status,
    pub last_success_unix: Option<i64>,
    pub metrics: Vec<Metric>,
}

impl Snapshot {
    pub fn tightest_window(&self) -> Option<&QuotaWindow> {
        self.metrics
            .iter()
            .filter_map(|metric| match metric {
                Metric::Quota { window } => Some((window.remaining_percent()?, window)),
                _ => None,
            })
            .min_by_key(|(remaining, _)| *remaining)
            .map(|(_, window)| window)
    }
}
