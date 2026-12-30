//! 查询流程：校验凭据，向固定地址发起一次请求，再解析响应。

use crate::{
    endpoint::{BalanceTarget, GLM_QUOTA_URL, endpoint},
    error::BalanceError,
    glm::{GlmQuotaReport, parse_glm},
    parse::{BalanceReport, parse},
    quota::{CodexQuotaReport, parse_codex_usage},
    transport::{Transport, TransportRequest},
};

/// 单次查询。一次请求、无自动重试，失败不切换到另一个范围或地址。
pub fn fetch_balance(
    transport: &dyn Transport,
    target: &BalanceTarget,
    secret: &[u8],
) -> Result<BalanceReport, BalanceError> {
    if !agentmochi_core::accounts::valid_api_key(secret) {
        return Err(BalanceError::InvalidSecret);
    }
    let url = endpoint(target)?;
    let request = TransportRequest::new(url, secret)?;
    let response = transport.get(&request)?;
    check_status(response.status, response.retry_after_seconds)?;
    parse(target.provider, target.scope, &response.body)
}

/// GLM Coding Plan 单次查询。只访问固定地址；传输层对该地址使用原始 Key 作为
/// Authorization，不使用 Bearer。
pub fn fetch_glm_quota(
    transport: &dyn Transport,
    secret: &[u8],
) -> Result<GlmQuotaReport, BalanceError> {
    if !agentmochi_core::accounts::valid_api_key(secret) {
        return Err(BalanceError::InvalidSecret);
    }
    let request = TransportRequest::new(GLM_QUOTA_URL, secret)?;
    let response = transport.get(&request)?;
    check_status(response.status, response.retry_after_seconds)?;
    parse_glm(&response.body)
}

/// 只能使用令牌所属工作区查询 Codex，不复用通用密钥接口。
pub fn fetch_codex_usage(
    transport: &dyn Transport,
    token: &[u8],
    account_id: &str,
    user_id: &str,
) -> Result<CodexQuotaReport, BalanceError> {
    let request = TransportRequest::codex_usage(token, account_id)?;
    let response = transport.get(&request)?;
    check_status(response.status, response.retry_after_seconds)?;
    parse_codex_usage(&response.body, account_id, user_id)
}

/// 只接受 200；其余状态按类别转换，不读取或转发响应正文。
fn check_status(status: u16, retry_after_seconds: Option<u64>) -> Result<(), BalanceError> {
    match status {
        200 => Ok(()),
        401 => Err(BalanceError::Unauthorized),
        403 => Err(BalanceError::Forbidden),
        429 => Err(BalanceError::RateLimited {
            retry_after_seconds,
        }),
        300..=399 => Err(BalanceError::RedirectBlocked),
        other => Err(BalanceError::UnexpectedStatus { status: other }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{endpoint::Scope, error::TransportError, transport::TransportResponse};
    use agentmochi_core::model::Provider;
    use std::cell::RefCell;

    struct Mock {
        result: Result<(u16, Option<u64>, &'static str), TransportError>,
        calls: RefCell<Vec<(String, Vec<u8>)>>,
    }

    impl Mock {
        fn new(status: u16, body: &'static str) -> Self {
            Self {
                result: Ok((status, None, body)),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn failing(error: TransportError) -> Self {
            Self {
                result: Err(error),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.borrow().len()
        }
    }

    impl Transport for Mock {
        fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
            self.calls
                .borrow_mut()
                .push((request.url().to_owned(), request.bearer().to_vec()));
            match &self.result {
                Ok((status, retry_after_seconds, body)) => Ok(TransportResponse {
                    status: *status,
                    retry_after_seconds: *retry_after_seconds,
                    body: (*body).to_owned(),
                }),
                Err(error) => Err(*error),
            }
        }
    }

    const SECRET: &[u8] = b"fictional-test-key";
    const DEEPSEEK_BODY: &str =
        r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"4.20"}]}"#;

    #[test]
    fn sends_bearer_once_to_the_fixed_path() {
        let mock = Mock::new(200, DEEPSEEK_BODY);
        let target = BalanceTarget::new(Provider::Deepseek, Scope::Account);
        let report = fetch_balance(&mock, &target, SECRET).unwrap();
        assert_eq!(report.metrics.len(), 1);
        assert_eq!(mock.call_count(), 1);
        let calls = mock.calls.borrow();
        assert_eq!(calls[0].0, "https://api.deepseek.com/user/balance");
        assert_eq!(calls[0].1, SECRET);
    }

    #[test]
    fn unsupported_service_never_sends_anything() {
        let mock = Mock::new(200, DEEPSEEK_BODY);
        for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor] {
            let target = BalanceTarget::new(provider, Scope::Account);
            assert_eq!(
                fetch_balance(&mock, &target, SECRET),
                Err(BalanceError::Unsupported)
            );
        }
        assert_eq!(mock.call_count(), 0);
    }

    #[test]
    fn rejects_empty_or_unsafe_secrets_before_any_request() {
        let mock = Mock::new(200, DEEPSEEK_BODY);
        let target = BalanceTarget::new(Provider::Kimi, Scope::Account);
        let secrets: [&[u8]; 4] = [b"", b"line\r\nInjected: 1", b"with space", b"\x7f"];
        for secret in secrets {
            assert_eq!(
                fetch_balance(&mock, &target, secret),
                Err(BalanceError::InvalidSecret)
            );
        }
        assert_eq!(mock.call_count(), 0);
    }

    #[test]
    fn maps_statuses_without_reading_the_body() {
        let target = BalanceTarget::new(Provider::Kimi, Scope::Account);
        let echo = r#"{"code":40001,"message":"Bearer fictional-test-key rejected"}"#;
        for (status, expected) in [
            (401, BalanceError::Unauthorized),
            (403, BalanceError::Forbidden),
            (
                429,
                BalanceError::RateLimited {
                    retry_after_seconds: None,
                },
            ),
            (301, BalanceError::RedirectBlocked),
            (302, BalanceError::RedirectBlocked),
            (500, BalanceError::UnexpectedStatus { status: 500 }),
            (204, BalanceError::UnexpectedStatus { status: 204 }),
        ] {
            let mock = Mock::new(status, echo);
            let error = fetch_balance(&mock, &target, SECRET).unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(mock.call_count(), 1);
            let text = error.to_string();
            assert!(!text.contains("fictional-test-key"));
            assert!(!text.contains("rejected"));
        }
    }

    #[test]
    fn http_ok_with_an_error_never_publishes_placeholder_usage() {
        for (provider, scope, body, expected) in [
            (
                Provider::Deepseek,
                Scope::Account,
                r#"{"error":{"message":"fictional-test-key"},"is_available":false,
                    "balance_infos":[{"currency":"CNY","total_balance":"0"}]}"#,
                BalanceError::BusinessFailure { code: None },
            ),
            (
                Provider::Kimi,
                Scope::Account,
                r#"{"code":0,"status":true,"error":"fictional-test-key",
                    "data":{"available_balance":0}}"#,
                BalanceError::BusinessFailure { code: None },
            ),
            (
                Provider::Openrouter,
                Scope::Key,
                r#"{"error":{"code":429,"message":"fictional-test-key"},
                    "data":{"limit_remaining":0}}"#,
                BalanceError::RateLimited {
                    retry_after_seconds: None,
                },
            ),
            (
                Provider::Openrouter,
                Scope::Account,
                r#"{"error":{"code":403,"message":"fictional-test-key"},
                    "data":{"total_credits":0,"total_usage":0}}"#,
                BalanceError::Forbidden,
            ),
            (
                Provider::Openrouter,
                Scope::Key,
                r#"{"error":{"code":401,"message":"fictional-test-key"}}"#,
                BalanceError::Unauthorized,
            ),
            (
                Provider::Openrouter,
                Scope::Key,
                r#"{"error":{"code":999,"message":"401 fictional-test-key"}}"#,
                BalanceError::BusinessFailure { code: None },
            ),
        ] {
            let mock = Mock::new(200, body);
            let target = BalanceTarget::new(provider, scope);
            let error = fetch_balance(&mock, &target, SECRET).unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(mock.call_count(), 1);
            assert!(!format!("{error} {error:?}").contains("fictional-test-key"));
        }
    }

    #[test]
    fn glm_conflicting_error_overrides_success_and_zero_percentage() {
        let mock = Mock::new(
            200,
            r#"{"code":200,"success":true,"error":{"message":"fictional-test-key"},
                "data":{"limits":[{"type":"TOKENS_LIMIT","percentage":0}]}}"#,
        );
        let error = fetch_glm_quota(&mock, SECRET).unwrap_err();
        assert_eq!(error, BalanceError::BusinessFailure { code: None });
        assert_eq!(mock.call_count(), 1);
        assert!(!format!("{error} {error:?}").contains("fictional-test-key"));
    }

    #[test]
    fn rate_limit_keeps_retry_after_and_does_not_retry() {
        let mock = Mock {
            result: Ok((429, Some(600), r#"{"error":"slow down"}"#)),
            calls: RefCell::new(Vec::new()),
        };
        let target = BalanceTarget::new(Provider::Openrouter, Scope::Key);
        assert_eq!(
            fetch_balance(&mock, &target, SECRET),
            Err(BalanceError::RateLimited {
                retry_after_seconds: Some(600)
            })
        );
        assert_eq!(mock.call_count(), 1);
    }

    #[test]
    fn transport_failures_are_not_retried_or_switched() {
        let target = BalanceTarget::new(Provider::Openrouter, Scope::Account);
        for (error, expected) in [
            (
                TransportError::Timeout,
                BalanceError::Transport(TransportError::Timeout),
            ),
            (
                TransportError::Network,
                BalanceError::Transport(TransportError::Network),
            ),
            (
                TransportError::ResponseTooLarge,
                BalanceError::Transport(TransportError::ResponseTooLarge),
            ),
        ] {
            let mock = Mock::failing(error);
            assert_eq!(fetch_balance(&mock, &target, SECRET), Err(expected));
            assert_eq!(mock.call_count(), 1);
        }
    }

    #[test]
    fn malformed_body_is_reported_without_upstream_text() {
        let mock = Mock::new(200, "<html>502 Bad Gateway</html>");
        let target = BalanceTarget::new(Provider::Deepseek, Scope::Account);
        let error = fetch_balance(&mock, &target, SECRET).unwrap_err();
        assert_eq!(error, BalanceError::MalformedResponse);
        assert!(!error.to_string().contains("Bad Gateway"));
    }
}
