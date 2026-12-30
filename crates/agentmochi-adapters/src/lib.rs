//! 服务数据适配器：把官方余额接口的响应转换为领域数据。
//!
//! 内置服务地址固定在 [`endpoint`]。用户主动配置的 [`relay`] 与其凭据完全独立。

pub mod copilot;
pub mod endpoint;
pub mod error;
pub mod fetch;
pub mod glm;
pub mod parse;
pub mod quota;
pub mod relay;
pub mod transport;
pub mod update;

pub use copilot::{
    CopilotMetricKind, CopilotQuotaLimit, CopilotQuotaReport, parse_copilot_quota,
    parse_iso8601_unix, valid_quota_type,
};
pub use endpoint::{BalanceTarget, Scope};
pub use error::{BalanceError, TransportError};
pub use fetch::{fetch_balance, fetch_codex_usage, fetch_glm_quota};
pub use glm::{GlmKind, GlmLimit, GlmQuotaReport, parse_glm};
pub use parse::{
    BalanceAmount, BalanceMetric, BalanceReport, CreditsInfo, Currency, KeyLimitInfo,
    KeyLimitState, safe_reset,
};
pub use quota::{
    CLAUDE_FIVE_HOUR_LIMIT_ID, CLAUDE_FIVE_HOUR_MINUTES, CLAUDE_SEVEN_DAY_LIMIT_ID,
    CLAUDE_SEVEN_DAY_MINUTES, ClaudeLimits, CodexIdentity, CodexQuotaReport, CreditsState,
    QuotaCredits, QuotaParseError, parse_claude_limits, parse_codex_rate_limits,
};
pub use rust_decimal::Decimal;
pub use transport::{HttpTransport, Transport, TransportRequest, TransportResponse};
