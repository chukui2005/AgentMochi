//! 额度解析集成测试：复用 core QuotaWindow，离线虚构数据。

use agentmochi_adapters::{
    CreditsState, QuotaParseError, parse_claude_limits, parse_codex_rate_limits,
};
use agentmochi_core::model::QuotaWindow;

#[test]
fn remaining_uses_core_window_and_never_zero_fills_unknown() {
    let known = QuotaWindow {
        limit_id: "five_hour".into(),
        duration_minutes: Some(300),
        reset_at_unix: Some(1_800_003_600),
        used_percent: Some("63".parse().unwrap()),
    };
    assert_eq!(known.remaining_percent().unwrap().to_string(), "37");
    let unknown = QuotaWindow {
        used_percent: None,
        ..known.clone()
    };
    assert_eq!(unknown.remaining_percent(), None);
    let out_of_range = QuotaWindow {
        used_percent: Some("150".parse().unwrap()),
        ..known
    };
    assert_eq!(out_of_range.remaining_percent(), None);
}

#[test]
fn codex_metadata_is_not_a_reading_but_explicit_zero_and_unlimited_are() {
    for snapshot in [
        serde_json::json!({"primary": {"usedPercent": "bad", "windowDurationMins": 300}}),
        serde_json::json!({"secondary": {"resetsAt": 1800000000}, "credits": {}}),
        serde_json::json!({"credits": {"hasCredits": true, "balance": null}}),
    ] {
        assert_eq!(
            parse_codex_rate_limits(&serde_json::json!({"rateLimits": snapshot})),
            Err(QuotaParseError::NoUsableData)
        );
    }
    for snapshot in [
        serde_json::json!({"primary": {"usedPercent": 0}}),
        serde_json::json!({"credits": {"balance": "0"}}),
        serde_json::json!({"credits": {"unlimited": true}}),
    ] {
        assert!(parse_codex_rate_limits(&serde_json::json!({"rateLimits": snapshot})).is_ok());
    }
}

#[test]
fn invalid_reset_units_do_not_discard_valid_usage_or_create_far_future_windows() {
    let claude = parse_claude_limits(
        r#"{"rate_limits":{"five_hour":{"used_percentage":100,"resets_at":1800003600000}}}"#,
    );
    let codex = parse_codex_rate_limits(&serde_json::json!({
        "rateLimits": {"primary": {"usedPercent": 100, "resetsAt": "1800003600000"}}
    }))
    .unwrap();
    for windows in [claude.windows, codex.windows] {
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].reset_at_unix, None);
        assert_eq!(windows[0].remaining_percent(), Some(0.into()));
    }
}

#[test]
fn codex_duplicate_limit_merges_valid_fields_instead_of_dropping_them() {
    let result = serde_json::json!({
        "rateLimits": {
            "limitId": "codex",
            "primary": {"windowDurationMins": 300, "resetsAt": 1800003600},
            "secondary": null
        },
        "rateLimitsByLimitId": {
            "codex": {
                "limitId": "codex",
                "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 1800003600},
                "secondary": {"usedPercent": 80, "windowDurationMins": 10080, "resetsAt": 1800600000},
                "credits": {"hasCredits": true, "unlimited": false, "balance": "0"}
            }
        }
    });
    let report = parse_codex_rate_limits(&result).unwrap();
    assert_eq!(report.windows.len(), 2);
    assert_eq!(report.windows[0].limit_id, "codex");
    assert_eq!(report.windows[0].used_percent.unwrap().to_string(), "42");
    assert_eq!(
        report.windows[0].remaining_percent().unwrap().to_string(),
        "58"
    );
    assert_eq!(report.windows[1].duration_minutes, Some(10_080));
    assert_eq!(report.windows[1].used_percent.unwrap().to_string(), "80");
    assert_eq!(report.credits.len(), 1);
    assert_eq!(report.credits[0].state, CreditsState::Zero);
    assert_eq!(report.credits[0].balance.unwrap().to_string(), "0");
}

#[test]
fn claude_ignores_context_and_keeps_each_window_independently() {
    let limits = parse_claude_limits(
        r#"{
            "context_window": {"used_percentage": 99},
            "rate_limits": {
                "five_hour": {"used_percentage": 63, "resets_at": 1800003600},
                "seven_day": {"used_percentage": 88, "resets_at": 1800600000}
            }
        }"#,
    );
    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.windows[0].limit_id, "five_hour");
    assert_eq!(limits.windows[0].duration_minutes, Some(300));
    assert_eq!(limits.windows[1].limit_id, "seven_day");
    assert_eq!(limits.windows[1].duration_minutes, Some(10_080));
    assert_eq!(
        limits.windows[0].remaining_percent().unwrap().to_string(),
        "37"
    );
    assert_eq!(
        limits.windows[1].remaining_percent().unwrap().to_string(),
        "12"
    );

    let only_one = parse_claude_limits(
        r#"{"rate_limits":{"five_hour":{"used_percentage":63,"resets_at":1800003600}}}"#,
    );
    assert_eq!(only_one.windows.len(), 1);
    assert_eq!(only_one.windows[0].limit_id, "five_hour");
}
