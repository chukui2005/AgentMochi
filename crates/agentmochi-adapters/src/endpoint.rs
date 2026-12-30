//! 固定接口清单与查询范围。用户不能设置或覆盖请求地址。

use crate::error::BalanceError;
use agentmochi_core::model::Provider;
use serde::Serialize;

/// 四个正式 HTTPS GET 路径，依据 `docs/provider-research.md`。
pub const DEEPSEEK_BALANCE_URL: &str = "https://api.deepseek.com/user/balance";
pub const KIMI_BALANCE_URL: &str = "https://api.moonshot.cn/v1/users/me/balance";
pub const OPENROUTER_KEY_URL: &str = "https://openrouter.ai/api/v1/key";
pub const OPENROUTER_CREDITS_URL: &str = "https://openrouter.ai/api/v1/credits";
/// 智谱 GLM Coding Plan 官方插件使用的唯一额度地址。
pub const GLM_QUOTA_URL: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";

/// OAuth 单独构造请求，通用密钥接口不能使用这个地址。
pub const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

pub const KNOWN_URLS: [&str; 5] = [
    DEEPSEEK_BALANCE_URL,
    KIMI_BALANCE_URL,
    OPENROUTER_KEY_URL,
    OPENROUTER_CREDITS_URL,
    GLM_QUOTA_URL,
];

/// 查询范围。Key 限额与账户余额相互独立，一方失败不触发另一方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Account,
    Key,
}

impl Scope {
    /// OpenRouter 默认只查 Key；DeepSeek 与 Kimi 只有账户范围。
    pub fn default_for(provider: Provider) -> Option<Self> {
        match provider {
            Provider::Deepseek | Provider::Kimi => Some(Self::Account),
            Provider::Openrouter => Some(Self::Key),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BalanceTarget {
    pub provider: Provider,
    pub scope: Scope,
}

impl BalanceTarget {
    pub fn new(provider: Provider, scope: Scope) -> Self {
        Self { provider, scope }
    }
}

/// 服务与范围对应的唯一地址；不支持的服务或范围返回错误。
pub fn endpoint(target: &BalanceTarget) -> Result<&'static str, BalanceError> {
    match (target.provider, target.scope) {
        (Provider::Deepseek, Scope::Account) => Ok(DEEPSEEK_BALANCE_URL),
        (Provider::Kimi, Scope::Account) => Ok(KIMI_BALANCE_URL),
        (Provider::Openrouter, Scope::Key) => Ok(OPENROUTER_KEY_URL),
        (Provider::Openrouter, Scope::Account) => Ok(OPENROUTER_CREDITS_URL),
        _ => Err(BalanceError::Unsupported),
    }
}

/// 传输层只允许携带凭据访问固定清单内的地址。
pub fn is_known_url(url: &str) -> bool {
    KNOWN_URLS.contains(&url)
}

/// 供确认提示使用的服务名称；未知服务返回 None。
pub fn provider_label(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Deepseek => Some("DeepSeek"),
        Provider::Kimi => Some("Kimi 开放平台"),
        Provider::Openrouter => Some("OpenRouter"),
        Provider::Glm => Some("智谱 GLM"),
        _ => None,
    }
}

pub fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Account => "账户余额",
        Scope::Key => "Key 限额",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_five_official_https_paths_are_known() {
        assert_eq!(KNOWN_URLS.len(), 5);
        assert!(KNOWN_URLS.iter().all(|url| url.starts_with("https://")));
        assert!(is_known_url(GLM_QUOTA_URL));
        assert_eq!(
            GLM_QUOTA_URL,
            "https://open.bigmodel.cn/api/monitor/usage/quota/limit"
        );
        assert!(!is_known_url("http://api.deepseek.com/user/balance"));
        assert!(!is_known_url("https://api.deepseek.com/user/balance?x=1"));
        assert!(!is_known_url("https://evil.example/user/balance"));
        assert!(!is_known_url(
            "https://open.bigmodel.cn/api/monitor/usage/quota/limit?x=1"
        ));
    }

    #[test]
    fn unsupported_provider_and_scope_have_no_endpoint() {
        for (provider, scope) in [
            (Provider::Deepseek, Scope::Key),
            (Provider::Kimi, Scope::Key),
            (Provider::ClaudeCode, Scope::Account),
            (Provider::Codex, Scope::Account),
            (Provider::Siliconflow, Scope::Account),
        ] {
            assert_eq!(
                endpoint(&BalanceTarget::new(provider, scope)),
                Err(BalanceError::Unsupported)
            );
        }
        assert_eq!(
            endpoint(&BalanceTarget::new(Provider::Openrouter, Scope::Key)),
            Ok(OPENROUTER_KEY_URL)
        );
        assert_eq!(
            endpoint(&BalanceTarget::new(Provider::Openrouter, Scope::Account)),
            Ok(OPENROUTER_CREDITS_URL)
        );
    }

    #[test]
    fn default_scope_keeps_openrouter_on_key_only() {
        assert_eq!(Scope::default_for(Provider::Openrouter), Some(Scope::Key));
        assert_eq!(Scope::default_for(Provider::Kimi), Some(Scope::Account));
        assert_eq!(Scope::default_for(Provider::Deepseek), Some(Scope::Account));
        assert_eq!(Scope::default_for(Provider::Cursor), None);
        assert_eq!(provider_label(Provider::Cursor), None);
    }
}
