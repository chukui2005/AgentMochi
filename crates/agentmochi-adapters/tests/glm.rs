//! GLM Coding Plan 离线集成测试：模拟传输，虚构响应，不联网、不使用真实密钥。

use agentmochi_adapters::{
    BalanceError, GlmKind, Transport, TransportError, TransportRequest, TransportResponse,
    fetch_glm_quota,
};
use std::cell::RefCell;

const SECRET: &[u8] = b"fictional-glm-key";
const GLM_URL: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";
const SAMPLE: &str = r#"{
    "code": 200,
    "success": true,
    "data": {
        "limits": [
            {"type": "TOKENS_LIMIT", "percentage": 30, "unit": 3,
             "number": 5, "nextResetTime": 1800000000000},
            {"type": "TIME_LIMIT", "currentValue": 2, "usage": 100, "percentage": 2}
        ]
    }
}"#;

struct Mock {
    response: Result<TransportResponse, TransportError>,
    calls: RefCell<Vec<(String, Vec<u8>, bool)>>,
}

impl Mock {
    fn ok(body: &str) -> Self {
        Self {
            response: Ok(TransportResponse {
                status: 200,
                retry_after_seconds: None,
                body: body.to_owned(),
            }),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn status(status: u16, retry_after_seconds: Option<u64>, body: &str) -> Self {
        Self {
            response: Ok(TransportResponse {
                status,
                retry_after_seconds,
                body: body.to_owned(),
            }),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<(String, Vec<u8>, bool)> {
        self.calls.borrow().clone()
    }
}

impl Transport for Mock {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls.borrow_mut().push((
            request.url().to_owned(),
            request.bearer().to_vec(),
            request.raw_authorization(),
        ));
        self.response.clone()
    }
}

#[test]
fn glm_uses_the_fixed_url_once_with_raw_authorization() {
    let mock = Mock::ok(SAMPLE);
    let report = fetch_glm_quota(&mock, SECRET).unwrap();
    assert_eq!(report.limits.len(), 2);
    assert_eq!(report.limits[0].kind, GlmKind::TokensLimit);
    assert_eq!(report.limits[0].reset_at_unix, Some(1_800_000_000));
    assert_eq!(report.limits[1].kind, GlmKind::TimeLimit);
    assert_eq!(report.limits[1].current_value, Some(2));
    assert_eq!(report.limits[1].total, Some(100));
    let calls = mock.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, GLM_URL);
    assert_eq!(calls[0].1, SECRET);
    assert!(calls[0].2);
}

#[test]
fn glm_rejects_unsafe_secrets_before_any_request() {
    let mock = Mock::ok(SAMPLE);
    for secret in [
        b"".as_slice(),
        b"bad\r\nX: 1".as_slice(),
        b"with space".as_slice(),
    ] {
        assert_eq!(
            fetch_glm_quota(&mock, secret),
            Err(BalanceError::InvalidSecret)
        );
    }
    assert!(mock.calls().is_empty());
}

#[test]
fn glm_maps_statuses_and_never_leaks_the_echoed_key() {
    let echo = r#"{"code":401,"success":false,"msg":"rejected fictional-glm-key"}"#;
    for (status, retry, expected) in [
        (401, None, BalanceError::Unauthorized),
        (403, None, BalanceError::Forbidden),
        (
            429,
            Some(120),
            BalanceError::RateLimited {
                retry_after_seconds: Some(120),
            },
        ),
        (302, None, BalanceError::RedirectBlocked),
        (500, None, BalanceError::UnexpectedStatus { status: 500 }),
    ] {
        let mock = Mock::status(status, retry, echo);
        let error = fetch_glm_quota(&mock, SECRET).unwrap_err();
        assert_eq!(error, expected);
        assert_eq!(mock.calls().len(), 1);
        let text = error.to_string();
        assert!(!text.contains("fictional-glm-key"));
        assert!(!text.contains("rejected"));
    }
}

#[test]
fn glm_business_failure_and_malformed_body_are_redacted() {
    let mock = Mock::ok(echo_failure());
    let error = fetch_glm_quota(&mock, SECRET).unwrap_err();
    assert_eq!(error, BalanceError::BusinessFailure { code: Some(401) });
    let text = error.to_string();
    assert!(!text.contains("fictional-glm-key"));
    assert!(!text.contains("rejected"));

    let mock = Mock::ok("<html>echo fictional-glm-key</html>");
    let error = fetch_glm_quota(&mock, SECRET).unwrap_err();
    assert_eq!(error, BalanceError::MalformedResponse);
    assert!(!error.to_string().contains("fictional-glm-key"));
}

fn echo_failure() -> &'static str {
    r#"{"code":401,"success":false,"msg":"rejected fictional-glm-key"}"#
}
