//! 模拟传输的集成测试：虚构响应，不联网、不使用真实凭据。

use agentmochi_adapters::{
    BalanceError, BalanceMetric, BalanceTarget, Currency, KeyLimitState, Scope, Transport,
    TransportError, TransportRequest, TransportResponse, fetch_balance,
};
use agentmochi_core::model::Provider;
use std::{cell::RefCell, collections::VecDeque};

const SECRET: &[u8] = b"fictional-integration-key";

struct Scripted {
    responses: RefCell<VecDeque<Result<TransportResponse, TransportError>>>,
    calls: RefCell<Vec<(String, Vec<u8>)>>,
}

impl Scripted {
    fn new(responses: impl IntoIterator<Item = (u16, &'static str)>) -> Self {
        Self {
            responses: RefCell::new(
                responses
                    .into_iter()
                    .map(|(status, body)| {
                        Ok(TransportResponse {
                            status,
                            retry_after_seconds: None,
                            body: body.to_owned(),
                        })
                    })
                    .collect(),
            ),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn urls(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|(url, _)| url.clone())
            .collect()
    }
}

impl Transport for Scripted {
    fn get(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls
            .borrow_mut()
            .push((request.url().to_owned(), request.bearer().to_vec()));
        self.responses
            .borrow_mut()
            .pop_front()
            .unwrap_or(Err(TransportError::Network))
    }
}

const DEEPSEEK: &str = r#"{
    "is_available": true,
    "balance_infos": [
        {"currency": "CNY", "total_balance": "110.00",
         "granted_balance": "10.00", "topped_up_balance": "100.00"},
        {"currency": "USD", "total_balance": "4.20",
         "granted_balance": "0.00", "topped_up_balance": "4.20"}
    ]
}"#;
const KIMI: &str = r#"{"code":0,"status":true,"data":
    {"available_balance":10,"voucher_balance":10,"cash_balance":-2}}"#;
const OPENROUTER_KEY: &str = r#"{"data":{"label":"fictional","limit":null,
    "limit_remaining":null,"limit_reset":null,"usage":3.5}}"#;
const OPENROUTER_CREDITS: &str = r#"{"data":{"total_credits":75,"total_usage":4.2}}"#;

#[test]
fn each_target_uses_its_own_fixed_path_once() {
    let transport = Scripted::new([
        (200, DEEPSEEK),
        (200, KIMI),
        (200, OPENROUTER_KEY),
        (200, OPENROUTER_CREDITS),
    ]);
    let targets = [
        BalanceTarget::new(Provider::Deepseek, Scope::Account),
        BalanceTarget::new(Provider::Kimi, Scope::Account),
        BalanceTarget::new(Provider::Openrouter, Scope::Key),
        BalanceTarget::new(Provider::Openrouter, Scope::Account),
    ];
    for target in targets {
        let report = fetch_balance(&transport, &target, SECRET).unwrap();
        assert_eq!(report.scope, target.scope);
        assert!(!report.metrics.is_empty());
    }
    assert_eq!(
        transport.urls(),
        [
            "https://api.deepseek.com/user/balance",
            "https://api.moonshot.cn/v1/users/me/balance",
            "https://openrouter.ai/api/v1/key",
            "https://openrouter.ai/api/v1/credits",
        ]
    );
    assert!(
        transport
            .calls
            .borrow()
            .iter()
            .all(|(_, key)| key.as_slice() == SECRET)
    );
}

#[test]
fn deepseek_reports_both_currencies_without_double_counting() {
    let transport = Scripted::new([(200, DEEPSEEK)]);
    let target = BalanceTarget::new(Provider::Deepseek, Scope::Account);
    let report = fetch_balance(&transport, &target, SECRET).unwrap();
    assert_eq!(report.metrics.len(), 2);
    let json = serde_json::to_string(&report.metrics).unwrap();
    assert!(json.contains(r#"{"kind":"balance","currency":"CNY","available":"110.00""#));
    assert!(json.contains(r#""granted":"10.00","topped_up":"100.00","usable":true"#));
    assert!(json.contains(r#"{"kind":"balance","currency":"USD","available":"4.20""#));
    assert!(!json.contains("120"));
}

#[test]
fn openrouter_account_forbidden_does_not_fall_back_to_key() {
    let transport = Scripted::new([(403, r#"{"error":{"message":"management key required"}}"#)]);
    let target = BalanceTarget::new(Provider::Openrouter, Scope::Account);
    let error = fetch_balance(&transport, &target, SECRET).unwrap_err();
    assert_eq!(error, BalanceError::Forbidden);
    assert_eq!(transport.urls(), ["https://openrouter.ai/api/v1/credits"]);
    let text = error.to_string();
    assert!(!text.contains("management key"));
}

#[test]
fn openrouter_key_without_limit_shows_usage_only() {
    let transport = Scripted::new([(200, OPENROUTER_KEY)]);
    let target = BalanceTarget::new(Provider::Openrouter, Scope::Key);
    let report = fetch_balance(&transport, &target, SECRET).unwrap();
    let BalanceMetric::KeyLimit(info) = &report.metrics[0] else {
        panic!("expected key limit");
    };
    assert_eq!(info.currency, Currency::Usd);
    assert_eq!(info.limit_state, KeyLimitState::Unlimited);
    assert_eq!(info.limit, None);
    assert_eq!(info.remaining, None);
    assert_eq!(info.used.map(|used| used.to_string()), Some("3.5".into()));
    let json = serde_json::to_string(&report.metrics).unwrap();
    assert_eq!(
        json,
        r#"[{"kind":"key_limit","currency":"USD","limit_state":"unlimited","limit":null,"remaining":null,"used":"3.5"}]"#
    );
}

#[test]
fn openrouter_credits_subtract_usage_once() {
    let transport = Scripted::new([(200, OPENROUTER_CREDITS)]);
    let target = BalanceTarget::new(Provider::Openrouter, Scope::Account);
    let report = fetch_balance(&transport, &target, SECRET).unwrap();
    let json = serde_json::to_string(&report.metrics).unwrap();
    assert_eq!(
        json,
        r#"[{"kind":"credits","currency":"USD","total":"75","used":"4.2","remaining":"70.8"}]"#
    );
}

#[test]
fn kimi_business_failure_keeps_its_numbers_only() {
    let body = r#"{"code":40001,"status":false,"message":"echo fictional-integration-key"}"#;
    let transport = Scripted::new([(200, body)]);
    let target = BalanceTarget::new(Provider::Kimi, Scope::Account);
    let error = fetch_balance(&transport, &target, SECRET).unwrap_err();
    assert_eq!(error, BalanceError::BusinessFailure { code: Some(40001) });
    let text = error.to_string();
    assert!(!text.contains("fictional-integration-key"));
    assert!(!text.contains("echo"));
}

#[test]
fn unsupported_services_do_not_reach_the_transport() {
    let transport = Scripted::new([(200, DEEPSEEK)]);
    for provider in [
        Provider::ClaudeCode,
        Provider::Codex,
        Provider::Cursor,
        Provider::GithubCopilot,
        Provider::Glm,
        Provider::Siliconflow,
    ] {
        for scope in [Scope::Account, Scope::Key] {
            let target = BalanceTarget::new(provider, scope);
            assert_eq!(
                fetch_balance(&transport, &target, SECRET),
                Err(BalanceError::Unsupported)
            );
        }
    }
    assert!(transport.urls().is_empty());
}
