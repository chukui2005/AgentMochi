//! 智谱 GLM Coding Plan 额度解析。
//!
//! 只保留白名单字段：原始 percentage（方向未实测，不推算剩余或现金）、
//! 窗口原始 unit/number、毫秒转秒的重置时间，以及 TIME_LIMIT 工具调用的
//! 当前与总次数。不同周期的同类条目各自独立保留，不合并。
//! 未知值保持 `None`，单个字段损坏不影响其余有效字段。

use crate::{error::BalanceError, parse::check_api_error};
use agentmochi_core::model::Provider;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const GLM_TOKENS_LIMIT: &str = "TOKENS_LIMIT";
pub const GLM_TIME_LIMIT: &str = "TIME_LIMIT";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlmKind {
    TokensLimit,
    TimeLimit,
}

impl GlmKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            GLM_TOKENS_LIMIT => Some(Self::TokensLimit),
            GLM_TIME_LIMIT => Some(Self::TimeLimit),
            _ => None,
        }
    }
}

/// 单个白名单额度项。`percentage` 为服务原始值，方向未实测。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlmLimit {
    pub kind: GlmKind,
    pub percentage: Option<Decimal>,
    pub unit: Option<i64>,
    pub number: Option<i64>,
    pub reset_at_unix: Option<i64>,
    pub current_value: Option<i64>,
    /// 接口 `usage` 字段，即工具调用总次数。
    pub total: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlmQuotaReport {
    pub limits: Vec<GlmLimit>,
}

/// 解析固定地址返回的 JSON。业务失败返回 [`BalanceError::BusinessFailure`]，
/// 上游正文与消息文本一律不进入错误。
pub fn parse_glm(body: &str) -> Result<GlmQuotaReport, BalanceError> {
    let root: Value = serde_json::from_str(body).map_err(|_| BalanceError::MalformedResponse)?;
    let object = root.as_object().ok_or(BalanceError::MalformedResponse)?;
    if let Some(code) = business_failure(object) {
        return Err(BalanceError::BusinessFailure { code });
    }
    check_api_error(&root, Provider::Glm)?;
    let data = object
        .get("data")
        .and_then(Value::as_object)
        .ok_or(BalanceError::MalformedResponse)?;
    let limits = data
        .get("limits")
        .and_then(Value::as_array)
        .ok_or(BalanceError::MalformedResponse)?;
    let mut parsed: Vec<GlmLimit> = Vec::new();
    for entry in limits {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let Some(kind) = entry
            .get("type")
            .and_then(Value::as_str)
            .and_then(GlmKind::parse)
        else {
            continue;
        };
        // currentValue/usage 只属于 TIME_LIMIT，且不能为负数。
        let (current_value, total) = match kind {
            GlmKind::TimeLimit => (
                non_negative(entry.get("currentValue")),
                non_negative(entry.get("usage")),
            ),
            GlmKind::TokensLimit => (None, None),
        };
        let limit = GlmLimit {
            kind,
            percentage: percentage(entry.get("percentage")),
            unit: integer(entry.get("unit")),
            number: integer(entry.get("number")),
            reset_at_unix: reset_seconds(entry.get("nextResetTime")),
            current_value,
            total,
        };
        // 只有 unit/number/reset 等元数据而没有有效用量，不算成功条目。
        let has_usage =
            limit.percentage.is_some() || limit.current_value.is_some() || limit.total.is_some();
        if !has_usage {
            continue;
        }
        parsed.push(limit);
    }
    if parsed.is_empty() {
        return Err(BalanceError::NoUsableData);
    }
    Ok(GlmQuotaReport { limits: parsed })
}

/// 只有 `code == 200` 且 `success == true` 才算成功。返回 Some 表示业务失败，
/// 内部为可安全显示的非 200 业务码。
fn business_failure(object: &Map<String, Value>) -> Option<Option<i64>> {
    let code = match object.get("code") {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    let success = matches!(object.get("success"), Some(Value::Bool(true)));
    if code == Some(200) && success {
        return None;
    }
    Some(code.filter(|value| *value != 200))
}

fn percentage(value: Option<&Value>) -> Option<Decimal> {
    let decimal = decimal_from_value(value?)?;
    (Decimal::ZERO..=Decimal::ONE_HUNDRED)
        .contains(&decimal)
        .then_some(decimal)
}

fn integer(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn non_negative(value: Option<&Value>) -> Option<i64> {
    integer(value).filter(|number| *number >= 0)
}

/// `nextResetTime` 为毫秒，转为 Unix 秒；负值或不可解析视为未知。
fn reset_seconds(value: Option<&Value>) -> Option<i64> {
    let milliseconds = integer(value)?;
    (milliseconds >= 0).then_some(milliseconds / 1000)
}

fn decimal_from_value(value: &Value) -> Option<Decimal> {
    let text = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    if text.is_empty() {
        return None;
    }
    if text.contains(['e', 'E']) {
        Decimal::from_scientific(&text).ok()
    } else {
        Decimal::from_str_exact(&text).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> Decimal {
        Decimal::from_str_exact(text).unwrap()
    }

    const SAMPLE: &str = r#"{
        "code": 200,
        "success": true,
        "data": {
            "limits": [
                {"type": "TOKENS_LIMIT", "percentage": 30, "unit": 3,
                 "number": 5, "nextResetTime": 1800000000000},
                {"type": "TIME_LIMIT", "currentValue": 2, "usage": 100,
                 "percentage": 2}
            ]
        }
    }"#;

    #[test]
    fn parses_both_whitelisted_limits_without_inferring_remaining() {
        let report = parse_glm(SAMPLE).unwrap();
        assert_eq!(report.limits.len(), 2);
        let tokens = &report.limits[0];
        assert_eq!(tokens.kind, GlmKind::TokensLimit);
        assert_eq!(tokens.percentage, Some(decimal("30")));
        assert_eq!(tokens.unit, Some(3));
        assert_eq!(tokens.number, Some(5));
        assert_eq!(tokens.reset_at_unix, Some(1_800_000_000));
        assert_eq!(tokens.current_value, None);
        assert_eq!(tokens.total, None);
        let time = &report.limits[1];
        assert_eq!(time.kind, GlmKind::TimeLimit);
        assert_eq!(time.percentage, Some(decimal("2")));
        assert_eq!(time.current_value, Some(2));
        assert_eq!(time.total, Some(100));
        assert_eq!(time.unit, None);
        assert_eq!(time.number, None);
        assert_eq!(time.reset_at_unix, None);
        let json = serde_json::to_string(&report.limits).unwrap();
        assert!(!json.contains("remaining"));
        assert!(!json.contains("cash"));
    }

    #[test]
    fn keeps_multiple_same_kind_cycles_independent() {
        let body = r#"{"code":200,"success":true,"data":{"limits":[
            {"type":"TOKENS_LIMIT","percentage":30,"unit":3,"number":5,
             "nextResetTime":1800000000000},
            {"type":"TOKENS_LIMIT","percentage":70,"unit":3,"number":1,
             "nextResetTime":1800003600000},
            {"type":"TOKENS_LIMIT","percentage":12,"currentValue":9,"usage":50}
        ]}}"#;
        let report = parse_glm(body).unwrap();
        assert_eq!(report.limits.len(), 3);
        assert_eq!(report.limits[0].kind, GlmKind::TokensLimit);
        assert_eq!(report.limits[0].percentage, Some(decimal("30")));
        assert_eq!(report.limits[0].number, Some(5));
        assert_eq!(report.limits[0].reset_at_unix, Some(1_800_000_000));
        assert_eq!(report.limits[1].percentage, Some(decimal("70")));
        assert_eq!(report.limits[1].number, Some(1));
        assert_eq!(report.limits[1].reset_at_unix, Some(1_800_003_600));
        assert_eq!(report.limits[2].percentage, Some(decimal("12")));
        // TOKENS_LIMIT 不采用 currentValue/usage。
        assert_eq!(report.limits[2].current_value, None);
        assert_eq!(report.limits[2].total, None);
    }

    #[test]
    fn rejects_business_failure_without_upstream_text() {
        let failed = r#"{"code":401,"success":false,"msg":"echo fictional-key"}"#;
        assert_eq!(
            parse_glm(failed),
            Err(BalanceError::BusinessFailure { code: Some(401) })
        );
        let success_false = r#"{"code":200,"success":false,"data":{"limits":[]}}"#;
        assert_eq!(
            parse_glm(success_false),
            Err(BalanceError::BusinessFailure { code: None })
        );
        let missing_code = r#"{"success":true,"data":{"limits":[]}}"#;
        assert_eq!(
            parse_glm(missing_code),
            Err(BalanceError::BusinessFailure { code: None })
        );
        let text_code = r#"{"code":"500","success":true,"data":{"limits":[]}}"#;
        assert_eq!(
            parse_glm(text_code),
            Err(BalanceError::BusinessFailure { code: Some(500) })
        );
        assert!(
            !BalanceError::BusinessFailure { code: Some(401) }
                .to_string()
                .contains("fictional-key")
        );
    }

    #[test]
    fn keeps_valid_fields_and_leaves_unknown_as_null() {
        let body = r#"{"code":200,"success":true,"data":{"limits":[
            {"type":"TOKENS_LIMIT","percentage":150,"unit":3,"number":"x",
             "nextResetTime":-5},
            {"type":"TIME_LIMIT","currentValue":"2","usage":100,
             "percentage":"2.5","nextResetTime":"1800000000123"},
            {"type":"TIME_LIMIT","currentValue":-1,"usage":-2,"percentage":4},
            {"type":"UNKNOWN_LIMIT","percentage":50},
            "broken",
            {"type":"TOKENS_LIMIT","unit":4,"percentage":-1}
        ]}}"#;
        let report = parse_glm(body).unwrap();
        // 只有元数据或全部无效的条目不算成功条目。
        assert_eq!(report.limits.len(), 2);
        let time = &report.limits[0];
        assert_eq!(time.percentage, Some(decimal("2.5")));
        assert_eq!(time.current_value, Some(2));
        assert_eq!(time.total, Some(100));
        assert_eq!(time.reset_at_unix, Some(1_800_000_000));
        let negative = &report.limits[1];
        assert_eq!(negative.percentage, Some(decimal("4")));
        assert_eq!(negative.current_value, None);
        assert_eq!(negative.total, None);
    }

    #[test]
    fn empty_or_malformed_payload_is_rejected() {
        assert_eq!(parse_glm("<html>"), Err(BalanceError::MalformedResponse));
        assert_eq!(
            parse_glm(r#"{"code":200,"success":true}"#),
            Err(BalanceError::MalformedResponse)
        );
        assert_eq!(
            parse_glm(r#"{"code":200,"success":true,"data":{"limits":[]}}"#),
            Err(BalanceError::NoUsableData)
        );
        assert_eq!(
            parse_glm(
                r#"{"code":200,"success":true,"data":{"limits":[
                    {"type":"TOKENS_LIMIT","percentage":null}
                ]}}"#
            ),
            Err(BalanceError::NoUsableData)
        );
        // 只有 unit/number/nextResetTime 没有有效用量，不能当成功。
        assert_eq!(
            parse_glm(
                r#"{"code":200,"success":true,"data":{"limits":[
                    {"type":"TOKENS_LIMIT","unit":3,"number":5,
                     "nextResetTime":1800000000000},
                    {"type":"TIME_LIMIT","unit":1,"number":2}
                ]}}"#
            ),
            Err(BalanceError::NoUsableData)
        );
    }
}
