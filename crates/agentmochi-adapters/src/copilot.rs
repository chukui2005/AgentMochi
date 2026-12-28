//! GitHub Copilot 官方 SDK `account.getQuota` 响应解析。
//!
//! 只保留 SDK 额度快照的白名单字段：权益请求数、已用请求数、剩余百分比、
//! 无限量标记与重置时间。缺失字段保持 `None`，不补零，也不推算未提供的百分比。
//! 重置时间只接受 ISO 8601 UTC 日期或带时区的 RFC 3339 文本，其余文本丢弃。

use crate::error::BalanceError;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const COPILOT_QUOTA_TYPE_MAX: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopilotMetricKind {
    CopilotQuota,
}

/// 单个 `quotaSnapshots` 条目。字段缺失与显式零分开保存。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopilotQuotaLimit {
    pub kind: CopilotMetricKind,
    pub quota_type: String,
    /// 权益内请求数；-1 为无限量哨兵，保留原值。
    pub entitlement_requests: Option<i64>,
    pub used_requests: Option<i64>,
    pub remaining_percentage: Option<Decimal>,
    pub reset_at_unix: Option<i64>,
    /// 由 `isUnlimitedEntitlement == true` 或 `entitlementRequests == -1` 推导。
    pub unlimited: bool,
}

impl CopilotQuotaLimit {
    /// 缓存与历史读取时再次校验字段范围。
    pub fn valid(&self) -> bool {
        valid_quota_type(&self.quota_type)
            && (self.unlimited
                || self.entitlement_requests.is_some()
                || self.used_requests.is_some()
                || self.remaining_percentage.is_some())
            && (self.entitlement_requests != Some(-1) || self.unlimited)
            && self.entitlement_requests.is_none_or(|value| value >= -1)
            && self.used_requests.is_none_or(|value| value >= 0)
            && self
                .remaining_percentage
                .is_none_or(|value| (Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(&value))
            && self.reset_at_unix.is_none_or(|value| value >= 0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopilotQuotaReport {
    pub snapshots: Vec<CopilotQuotaLimit>,
}

/// 解析 SDK `account.getQuota` 的 `quotaSnapshots`。SDK 生成类型为 camelCase 线格式；
/// 这里手动读取可用 camelCase 或 snake_case 字段，保持离线样例与运行结果一致。
pub fn parse_copilot_quota(value: &Value) -> Result<CopilotQuotaReport, BalanceError> {
    let object = value.as_object().ok_or(BalanceError::MalformedResponse)?;
    let map = object
        .get("quotaSnapshots")
        .or_else(|| object.get("quota_snapshots"))
        .and_then(Value::as_object)
        .ok_or(BalanceError::MalformedResponse)?;
    let mut snapshots = Vec::new();
    for (quota_type, entry) in map {
        if !valid_quota_type(quota_type) {
            continue;
        }
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let entitlement_requests = integer(entry.get("entitlementRequests"))
            .or_else(|| integer(entry.get("entitlement_requests")))
            .filter(|value| *value >= -1);
        let used_requests = integer(entry.get("usedRequests"))
            .or_else(|| integer(entry.get("used_requests")))
            .filter(|value| *value >= 0);
        let remaining_percentage = percentage(
            entry
                .get("remainingPercentage")
                .or_else(|| entry.get("remaining_percentage")),
        );
        let unlimited_flag = bool_value(
            entry
                .get("isUnlimitedEntitlement")
                .or_else(|| entry.get("is_unlimited_entitlement")),
        );
        let unlimited = unlimited_flag == Some(true) || entitlement_requests == Some(-1);
        let reset_at_unix = entry
            .get("resetDate")
            .or_else(|| entry.get("reset_date"))
            .and_then(Value::as_str)
            .and_then(parse_iso8601_unix);
        let snapshot = CopilotQuotaLimit {
            kind: CopilotMetricKind::CopilotQuota,
            quota_type: quota_type.clone(),
            entitlement_requests,
            used_requests,
            remaining_percentage,
            reset_at_unix,
            unlimited,
        };
        if snapshot.valid() {
            snapshots.push(snapshot);
        }
    }
    if snapshots.is_empty() {
        return Err(BalanceError::NoUsableData);
    }
    Ok(CopilotQuotaReport { snapshots })
}

pub fn valid_quota_type(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= COPILOT_QUOTA_TYPE_MAX
        && trimmed == raw
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn integer(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn bool_value(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(value) => Some(*value),
        _ => None,
    }
}

fn percentage(value: Option<&Value>) -> Option<Decimal> {
    let text = match value? {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.trim().to_owned(),
        _ => return None,
    };
    if text.is_empty() {
        return None;
    }
    let parsed = if text.contains(['e', 'E']) {
        Decimal::from_scientific(&text).ok()?
    } else {
        Decimal::from_str_exact(&text).ok()?
    };
    (Decimal::ZERO..=Decimal::ONE_HUNDRED)
        .contains(&parsed)
        .then_some(parsed)
}

/// 严格解析 `YYYY-MM-DD` 或 RFC 3339（必须带 Z 或 ±HH:MM）。非法文本返回 None。
pub fn parse_iso8601_unix(raw: &str) -> Option<i64> {
    let value = raw.trim();
    if value.len() == 10 {
        let (year, month, day) = parse_date(value)?;
        return days_from_civil(year, month, day)?.checked_mul(86_400);
    }
    let bytes = value.as_bytes();
    if bytes.len() < 20 || !value.contains(['T', 't']) {
        return None;
    }
    let (date, rest) = value.split_once(['T', 't'])?;
    let (year, month, day) = parse_date(date)?;
    let (time, zone) = if let Some(time) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z'))
    {
        (time, 0i64)
    } else {
        // 找到时间部分末尾的 +HH:MM 或 -HH:MM。
        let sign_pos = rest.rfind(['+', '-'])?;
        let zone_text = &rest[sign_pos..];
        let time = &rest[..sign_pos];
        if zone_text.len() != 6
            || zone_text.as_bytes()[3] != b':'
            || !zone_text.as_bytes()[1..3].iter().all(u8::is_ascii_digit)
            || !zone_text.as_bytes()[4..6].iter().all(u8::is_ascii_digit)
        {
            return None;
        }
        let hours = zone_text[1..3].parse::<i64>().ok()?;
        let minutes = zone_text[4..6].parse::<i64>().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        let offset = hours
            .checked_mul(3_600)?
            .checked_add(minutes.checked_mul(60)?)?;
        let offset = if zone_text.starts_with('-') {
            -offset
        } else {
            offset
        };
        (time, offset)
    };
    let (clock, fraction) = match time.split_once('.') {
        Some((_, "")) => return None,
        Some((clock, fraction)) => (clock, fraction),
        None => (time, ""),
    };
    if clock.len() != 8 || clock.as_bytes()[2] != b':' || clock.as_bytes()[5] != b':' {
        return None;
    }
    let clock_bytes = clock.as_bytes();
    if !clock_bytes[0..2].iter().all(u8::is_ascii_digit)
        || !clock_bytes[3..5].iter().all(u8::is_ascii_digit)
        || !clock_bytes[6..8].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    if !fraction.is_empty() && !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let hour = clock[0..2].parse::<i64>().ok()?;
    let minute = clock[3..5].parse::<i64>().ok()?;
    let second = clock[6..8].parse::<i64>().ok()?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let local = days
        .checked_mul(86_400)?
        .checked_add(hour.checked_mul(3_600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second.min(59))?;
    let utc = local.checked_sub(zone)?;
    (utc >= 0).then_some(utc)
}

fn parse_date(raw: &str) -> Option<(i64, u32, u32)> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year = raw[0..4].parse::<i64>().ok()?;
    let month = raw[5..7].parse::<u32>().ok()?;
    let day = raw[8..10].parse::<u32>().ok()?;
    if year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant civil-from-days 逆算法：返回自 1970-01-01 起的天数。
fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let month = month as i64;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> Decimal {
        Decimal::from_str_exact(text).unwrap()
    }

    #[test]
    fn parses_unlimited_zero_missing_and_reset_period() {
        let value = serde_json::json!({
            "quotaSnapshots": {
                "premium_interactions": {
                    "entitlementRequests": 300,
                    "usedRequests": 297,
                    "remainingPercentage": 1.0,
                    "resetDate": "2027-01-01T00:00:00Z",
                    "isUnlimitedEntitlement": false
                },
                "chat": {
                    "entitlementRequests": -1,
                    "usedRequests": 42,
                    "remainingPercentage": 100,
                    "isUnlimitedEntitlement": true,
                    "resetDate": "2027-01-01T00:00:00+08:00"
                },
                "completions": {
                    "entitlementRequests": 0,
                    "usedRequests": 0,
                    "remainingPercentage": 0,
                    "resetDate": "not-a-date"
                },
                "partial": {
                    "usedRequests": 3,
                    "remainingPercentage": "bad"
                },
                "empty": {}
            }
        });
        let report = parse_copilot_quota(&value).unwrap();
        assert_eq!(report.snapshots.len(), 4);
        let premium = report
            .snapshots
            .iter()
            .find(|s| s.quota_type == "premium_interactions")
            .unwrap();
        assert_eq!(premium.entitlement_requests, Some(300));
        assert_eq!(premium.used_requests, Some(297));
        assert_eq!(premium.remaining_percentage, Some(decimal("1.0")));
        assert_eq!(premium.reset_at_unix, Some(1_798_761_600));
        assert!(!premium.unlimited);

        let chat = report
            .snapshots
            .iter()
            .find(|s| s.quota_type == "chat")
            .unwrap();
        assert_eq!(chat.entitlement_requests, Some(-1));
        assert!(chat.unlimited);
        let mut inconsistent = chat.clone();
        inconsistent.unlimited = false;
        assert!(!inconsistent.valid());
        // 带时区的 RFC 3339 换算为 UTC。
        assert_eq!(chat.reset_at_unix, Some(1_798_732_800));

        let completions = report
            .snapshots
            .iter()
            .find(|s| s.quota_type == "completions")
            .unwrap();
        assert_eq!(completions.entitlement_requests, Some(0));
        assert_eq!(completions.used_requests, Some(0));
        assert_eq!(completions.remaining_percentage, Some(Decimal::ZERO));
        assert_eq!(completions.reset_at_unix, None);

        let partial = report
            .snapshots
            .iter()
            .find(|s| s.quota_type == "partial")
            .unwrap();
        assert_eq!(partial.entitlement_requests, None);
        assert_eq!(partial.used_requests, Some(3));
        assert_eq!(partial.remaining_percentage, None);
        assert!(!partial.unlimited);
        let mut empty = partial.clone();
        empty.used_requests = None;
        empty.reset_at_unix = Some(1_798_761_600);
        assert!(!empty.valid());

        // 只有空对象或无效键时返回无可用数据，不补零。
        assert_eq!(
            parse_copilot_quota(&serde_json::json!({"quotaSnapshots": {"empty": {}}})),
            Err(BalanceError::NoUsableData)
        );
        assert_eq!(
            parse_copilot_quota(
                &serde_json::json!({"quotaSnapshots": {"bad key!": {"usedRequests": 1}}})
            ),
            Err(BalanceError::NoUsableData)
        );
        assert_eq!(
            parse_copilot_quota(&serde_json::json!({"other": {}})),
            Err(BalanceError::MalformedResponse)
        );
    }

    #[test]
    fn reset_date_requires_valid_iso8601_and_handles_leap_years() {
        assert_eq!(parse_iso8601_unix("1970-01-01"), Some(0));
        assert_eq!(
            parse_iso8601_unix("2024-02-29T00:00:00Z"),
            Some(1_709_164_800)
        );
        assert_eq!(parse_iso8601_unix("2023-02-29T00:00:00Z"), None);
        assert_eq!(
            parse_iso8601_unix("2027-01-01T00:00:00.123Z"),
            Some(1_798_761_600)
        );
        assert_eq!(
            parse_iso8601_unix("2027-01-01T00:00:00-05:00"),
            Some(1_798_779_600)
        );
        assert_eq!(parse_iso8601_unix("2027-01-01T24:00:00Z"), None);
        assert_eq!(parse_iso8601_unix("2027-01-01T00:00:00.Z"), None);
        assert_eq!(parse_iso8601_unix("2027-01-01T00:00:00.+08:00"), None);
        assert_eq!(parse_iso8601_unix("2027-01-01T00:00:00"), None);
        assert_eq!(parse_iso8601_unix("see https://evil.example"), None);
    }
}
