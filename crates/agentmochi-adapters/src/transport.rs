//! 传输隔离层：真实实现使用 reqwest blocking + rustls，测试使用内存实现。

use crate::{
    endpoint::{CODEX_USAGE_URL, GLM_QUOTA_URL, is_known_url},
    error::TransportError,
};
use std::{fmt, io::Read, time::Duration};
use zeroize::Zeroizing;

/// 连接超时。
pub const CONNECT_TIMEOUT_SECONDS: u64 = 5;
/// 单次请求整体超时。
pub const REQUEST_TIMEOUT_SECONDS: u64 = 15;
/// 响应体上限，超出即失败，不做截断解析。
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// 只接受服务端要求的较短等待时间，超出的值忽略。
const MAX_RETRY_AFTER_SECONDS: u64 = 86_400;

const BEARER_PREFIX: &[u8] = b"Bearer ";

/// 一次携带凭据的 GET 请求。地址必须来自固定清单。
pub struct TransportRequest<'a> {
    target: Target<'a>,
    bearer: &'a [u8],
}

enum Target<'a> {
    ApiKey(&'a str),
    Codex { account_id: &'a str },
}

impl<'a> TransportRequest<'a> {
    pub fn new(url: &'a str, bearer: &'a [u8]) -> Result<Self, TransportError> {
        if !is_known_url(url) {
            return Err(TransportError::NotAllowed);
        }
        Ok(Self {
            target: Target::ApiKey(url),
            bearer,
        })
    }

    pub(crate) fn codex_usage(
        bearer: &'a [u8],
        account_id: &'a str,
    ) -> Result<Self, TransportError> {
        if account_id.is_empty()
            || account_id.len() > 256
            || !account_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(TransportError::MalformedRequest);
        }
        Ok(Self {
            target: Target::Codex { account_id },
            bearer,
        })
    }

    pub fn url(&self) -> &'a str {
        match self.target {
            Target::ApiKey(url) => url,
            Target::Codex { .. } => CODEX_USAGE_URL,
        }
    }

    pub fn bearer(&self) -> &'a [u8] {
        self.bearer
    }

    /// 仅 GLM 固定地址使用原始 Key 作为 Authorization，其余地址保持 Bearer。
    pub fn raw_authorization(&self) -> bool {
        matches!(self.target, Target::ApiKey(GLM_QUOTA_URL))
    }
}

/// 传输层结果。只保留状态码、可选的等待秒数与正文。
#[derive(Clone, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: u16,
    pub retry_after_seconds: Option<u64>,
    /// 仅 200 时填充正文；其他状态为空字符串。
    pub body: String,
}

// 正文可能包含上游回显的密钥，Debug 只给出长度。
impl fmt::Debug for TransportResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportResponse")
            .field("status", &self.status)
            .field("retry_after_seconds", &self.retry_after_seconds)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// 传输抽象：便于离线模拟，不暴露自定义地址的入口。
pub trait Transport {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError>;
}

/// 固定地址的 HTTPS GET：禁止重定向，显式超时，限制响应体，单次发送不重试。
pub struct HttpTransport {
    client: reqwest::blocking::Client,
}

impl HttpTransport {
    pub fn new() -> Result<Self, TransportError> {
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // 0.12.28 默认会重试协议 NACK，这里显式关闭全部自动重试。
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECONDS))
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECONDS))
            .https_only(true)
            .build()
            .map_err(|_| TransportError::Network)?;
        Ok(Self { client })
    }
    fn prepare(
        &self,
        request: &TransportRequest<'_>,
    ) -> Result<reqwest::blocking::Request, TransportError> {
        if matches!(request.target, Target::ApiKey(url) if !is_known_url(url)) {
            return Err(TransportError::NotAllowed);
        }
        let value = authorization_header(request.bearer(), request.raw_authorization())?;
        let mut get = self
            .client
            .get(request.url())
            .header(reqwest::header::AUTHORIZATION, value)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Target::Codex { account_id } = request.target {
            let mut workspace = reqwest::header::HeaderValue::from_str(account_id)
                .map_err(|_| TransportError::MalformedRequest)?;
            workspace.set_sensitive(true);
            get = get.header("ChatGPT-Account-Id", workspace).header(
                reqwest::header::USER_AGENT,
                concat!("AgentMochi/", env!("CARGO_PKG_VERSION")),
            );
        }
        get.build().map_err(|_| TransportError::MalformedRequest)
    }
}

impl Transport for HttpTransport {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        // 单次发送：reqwest 不自动重试，这里也不包重试循环。
        let response = self
            .client
            .execute(self.prepare(request)?)
            .map_err(map_send_error)?;
        let status = response.status().as_u16();
        let retry_after_seconds = if status == 429 {
            response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(parse_retry_after)
        } else {
            None
        };
        // 非 200 只按状态返回，不读取正文。
        if status != 200 {
            let body = String::new();
            return Ok(TransportResponse {
                status,
                retry_after_seconds,
                body,
            });
        }
        let body = read_limited(response, MAX_BODY_BYTES)?;
        Ok(TransportResponse {
            status,
            retry_after_seconds,
            body,
        })
    }
}

/// 组装授权头并标记为敏感，避免进入日志、诊断或调试输出。
/// 只接受可见 ASCII，拒绝空值、空白与控制字节，防止请求头注入。
fn authorization_header(
    secret: &[u8],
    raw: bool,
) -> Result<reqwest::header::HeaderValue, TransportError> {
    if secret.is_empty() || !secret.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return Err(TransportError::MalformedRequest);
    }
    let prefix: &[u8] = if raw { b"" } else { BEARER_PREFIX };
    let mut buffer = Zeroizing::new(Vec::with_capacity(prefix.len() + secret.len()));
    buffer.extend_from_slice(prefix);
    buffer.extend_from_slice(secret);
    let mut value = reqwest::header::HeaderValue::from_bytes(&buffer)
        .map_err(|_| TransportError::MalformedRequest)?;
    value.set_sensitive(true);
    Ok(value)
}

/// 读取有上限的正文：超过上限即失败，不截断解析。
pub(crate) fn read_limited(reader: impl Read, limit: usize) -> Result<String, TransportError> {
    let mut body = Vec::new();
    let mut limited = reader.take(limit as u64 + 1);
    limited.read_to_end(&mut body).map_err(map_read_error)?;
    if body.len() > limit {
        return Err(TransportError::ResponseTooLarge);
    }
    String::from_utf8(body).map_err(|_| TransportError::InvalidBody)
}

fn map_send_error(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else {
        TransportError::Network
    }
}

fn map_read_error(error: std::io::Error) -> TransportError {
    match error.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => TransportError::Timeout,
        _ => TransportError::Network,
    }
}

fn parse_retry_after(value: &reqwest::header::HeaderValue) -> Option<u64> {
    let seconds = value.to_str().ok()?.trim().parse::<u64>().ok()?;
    (seconds <= MAX_RETRY_AFTER_SECONDS).then_some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailingReader;

    impl Read for FailingReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
        }
    }

    #[test]
    fn request_rejects_addresses_outside_the_fixed_list() {
        assert!(matches!(
            TransportRequest::new("https://evil.example/api/v1/key", b"x"),
            Err(TransportError::NotAllowed)
        ));
        let request = TransportRequest::new("https://openrouter.ai/api/v1/key", b"abc").unwrap();
        assert_eq!(request.url(), "https://openrouter.ai/api/v1/key");
        assert_eq!(request.bearer(), b"abc");
    }

    #[test]
    fn authorization_header_is_bearer_and_marked_sensitive() {
        let header = authorization_header(b"fictional-test-key", false).unwrap();
        assert_eq!(header.to_str().unwrap(), "Bearer fictional-test-key");
        assert!(header.is_sensitive());
    }

    #[test]
    fn codex_headers_are_scoped_to_one_read_only_endpoint() {
        let client = HttpTransport::new().unwrap();
        assert!(TransportRequest::new(CODEX_USAGE_URL, b"api-key").is_err());
        for id in ["", "abc xyz", "abc\r\nheader", "a,b", "文"] {
            assert!(TransportRequest::codex_usage(b"test", id).is_err());
        }
        let request = TransportRequest::codex_usage(b"test-token", "workspace-1").unwrap();
        let prepared = client.prepare(&request).unwrap();
        assert_eq!(prepared.method(), reqwest::Method::GET);
        assert_eq!(
            prepared.url().as_str(),
            "https://chatgpt.com/backend-api/wham/usage"
        );
        assert!(prepared.body().is_none());
        let headers = prepared.headers();
        assert_eq!(headers["authorization"], "Bearer test-token");
        assert_eq!(headers["chatgpt-account-id"], "workspace-1");
        assert!(headers["authorization"].is_sensitive());
        assert!(headers["chatgpt-account-id"].is_sensitive());
        let api = TransportRequest::new(GLM_QUOTA_URL, b"other-key").unwrap();
        assert!(
            !client
                .prepare(&api)
                .unwrap()
                .headers()
                .contains_key("chatgpt-account-id")
        );
    }

    #[test]
    fn only_glm_uses_raw_authorization_without_bearer() {
        let header = authorization_header(b"fictional-test-key", true).unwrap();
        assert_eq!(header.to_str().unwrap(), "fictional-test-key");
        assert!(header.is_sensitive());
        assert!(
            TransportRequest::new(GLM_QUOTA_URL, b"key")
                .unwrap()
                .raw_authorization()
        );
        assert!(
            !TransportRequest::new("https://api.deepseek.com/user/balance", b"key")
                .unwrap()
                .raw_authorization()
        );
    }

    #[test]
    fn authorization_header_rejects_control_bytes() {
        let secrets: [&[u8]; 6] = [
            b"bad\r\nvalue",
            b"bad\nvalue",
            b"bad\0value",
            b"",
            b"with space",
            b"\x7f",
        ];
        for secret in secrets {
            for raw in [false, true] {
                assert!(matches!(
                    authorization_header(secret, raw),
                    Err(TransportError::MalformedRequest)
                ));
            }
        }
    }

    #[test]
    fn body_limit_is_enforced_at_the_boundary() {
        let exact = vec![b'a'; MAX_BODY_BYTES];
        let body = read_limited(exact.as_slice(), MAX_BODY_BYTES).unwrap();
        assert_eq!(body.len(), MAX_BODY_BYTES);

        let over = vec![b'a'; MAX_BODY_BYTES + 1];
        assert_eq!(
            read_limited(over.as_slice(), MAX_BODY_BYTES),
            Err(TransportError::ResponseTooLarge)
        );
        assert_eq!(
            read_limited(b"ok".as_slice(), 1),
            Err(TransportError::ResponseTooLarge)
        );
        assert_eq!(read_limited(b"ok".as_slice(), 2).unwrap(), "ok".to_owned());
    }

    #[test]
    fn body_errors_are_classified_without_text() {
        assert_eq!(
            read_limited(b"\xff".as_slice(), 8),
            Err(TransportError::InvalidBody)
        );
        assert_eq!(read_limited(FailingReader, 8), Err(TransportError::Timeout));
    }

    #[test]
    fn debug_output_never_contains_the_body() {
        let body = "echo fictional-test-key".to_owned();
        let response = TransportResponse {
            status: 200,
            retry_after_seconds: None,
            body: body.clone(),
        };
        let debug = format!("{response:?}");
        assert!(debug.contains("status: 200"));
        assert!(debug.contains(&format!("body_bytes: {}", body.len())));
        assert!(!debug.contains("fictional-test-key"));
        assert!(!debug.contains("echo"));
    }
}
