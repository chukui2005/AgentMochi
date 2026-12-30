//! 安全错误类型。消息只描述类别与状态码，不携带上游文本、请求头或密钥。

/// 传输层错误。仅表示固定分类，便于测试断言。
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    #[error("请求超时")]
    Timeout,
    #[error("网络不可用或连接失败")]
    Network,
    #[error("响应体超出上限")]
    ResponseTooLarge,
    #[error("请求目标不在固定清单内")]
    NotAllowed,
    #[error("请求无法构造")]
    MalformedRequest,
    #[error("响应体不是有效的 UTF-8")]
    InvalidBody,
}

/// 余额查询错误。上游正文与业务消息一律不进入此类型。
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BalanceError {
    #[error("该服务或查询范围暂不支持余额查询")]
    Unsupported,
    #[error("凭据内容无效")]
    InvalidSecret,
    #[error("服务拒绝授权，请检查或重新输入密钥")]
    Unauthorized,
    #[error("用量归属与当前登录不一致")]
    IdentityMismatch,
    #[error("当前密钥权限不足，无法读取该范围")]
    Forbidden,
    #[error("请求被重定向，已阻止且未继续携带凭据")]
    RedirectBlocked,
    #[error("请求过于频繁，请稍后重试")]
    RateLimited { retry_after_seconds: Option<u64> },
    #[error("服务返回非预期状态码 {status}")]
    UnexpectedStatus { status: u16 },
    #[error("响应无法解析为预期的余额数据")]
    MalformedResponse,
    #[error("响应没有可用的余额数据")]
    NoUsableData,
    #[error("服务返回业务失败")]
    BusinessFailure { code: Option<i64> },
    #[error(transparent)]
    Transport(#[from] TransportError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_fixed_text() {
        let errors = [
            BalanceError::Unsupported,
            BalanceError::InvalidSecret,
            BalanceError::Unauthorized,
            BalanceError::IdentityMismatch,
            BalanceError::Forbidden,
            BalanceError::RedirectBlocked,
            BalanceError::RateLimited {
                retry_after_seconds: Some(600),
            },
            BalanceError::UnexpectedStatus { status: 502 },
            BalanceError::MalformedResponse,
            BalanceError::NoUsableData,
            BalanceError::BusinessFailure { code: Some(7) },
            BalanceError::Transport(TransportError::Timeout),
        ];
        for error in errors {
            let text = error.to_string();
            assert!(!text.is_empty());
            assert!(!text.contains("Bearer"));
            assert!(!text.contains("sk-"));
        }
    }
}
