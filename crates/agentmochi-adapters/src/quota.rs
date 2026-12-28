//! Claude Code 状态栏事件与 Codex app-server 额度响应解析。
//!
//! 只保留额度字段，不保存或转发原始响应。

use agentmochi_core::model::QuotaWindow;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const CLAUDE_FIVE_HOUR_LIMIT_ID: &str = "five_hour";
pub const CLAUDE_SEVEN_DAY_LIMIT_ID: &str = "seven_day";
pub const CLAUDE_FIVE_HOUR_MINUTES: u32 = 300;
pub const CLAUDE_SEVEN_DAY_MINUTES: u32 = 10_080;

/// Claude Code statusLine 中白名单内的两个窗口。缺值窗口不出现。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeLimits {
    pub windows: Vec<QuotaWindow>,
}

/// 解析 Claude Code statusLine 的 stdin JSON。只读取 `rate_limits.five_hour`
/// 与 `rate_limits.seven_day` 的 `used_percentage`、`resets_at`，其余字段全部忽略。
pub fn parse_claude_limits(input: &str) -> ClaudeLimits {
    let Ok(root) = serde_json::from_str::<Value>(input) else {
        return ClaudeLimits::default();
    };
    let Some(rate_limits) = root.get("rate_limits").and_then(Value::as_object) else {
        return ClaudeLimits::default();
    };
    let mut windows = Vec::new();
    if let Some(window) = parse_claude_window(
        rate_limits.get(CLAUDE_FIVE_HOUR_LIMIT_ID),
        CLAUDE_FIVE_HOUR_LIMIT_ID,
        CLAUDE_FIVE_HOUR_MINUTES,
    ) {
        windows.push(window);
    }
    if let Some(window) = parse_claude_window(
        rate_limits.get(CLAUDE_SEVEN_DAY_LIMIT_ID),
        CLAUDE_SEVEN_DAY_LIMIT_ID,
        CLAUDE_SEVEN_DAY_MINUTES,
    ) {
        windows.push(window);
    }
    ClaudeLimits { windows }
}

fn parse_claude_window(
    value: Option<&Value>,
    limit_id: &str,
    duration_minutes: u32,
) -> Option<QuotaWindow> {
    let object = value?.as_object()?;
    let used_percent = parse_percentage(object.get("used_percentage"))?;
    let reset_at_unix = parse_unix_seconds(object.get("resets_at"));
    Some(QuotaWindow {
        limit_id: limit_id.to_owned(),
        duration_minutes: Some(duration_minutes),
        reset_at_unix,
        used_percent: Some(used_percent),
    })
}

/// Codex 额度响应解析结果。窗口复用 core 的 [`QuotaWindow`]，积分单列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexQuotaReport {
    pub windows: Vec<QuotaWindow>,
    pub credits: Vec<QuotaCredits>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditsState {
    Missing,
    Unlimited,
    Zero,
    Available,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuotaCredits {
    pub limit_id: String,
    pub state: CreditsState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_credits: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlimited: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<Decimal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuotaParseError {
    #[error("响应没有可用的额度数据")]
    NoUsableData,
}

/// 解析 `account/rateLimits/read` 的 `result`。默认快照与 `rateLimitsByLimitId`
/// 按 limitId 去重；单个窗口或快照损坏时保留其余有效项。
pub fn parse_codex_rate_limits(result: &Value) -> Result<CodexQuotaReport, QuotaParseError> {
    let object = result.as_object().ok_or(QuotaParseError::NoUsableData)?;
    let mut entries: Vec<LimitEntry> = Vec::new();

    if let Some(default) = object.get("rateLimits").and_then(Value::as_object) {
        let limit_id = snapshot_limit_id(default).unwrap_or_else(|| "default".to_owned());
        merge_snapshot(&mut entries, &limit_id, default);
    }

    if let Some(map) = object.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (key, value) in map {
            let Some(limit_id) = safe_limit_id(key) else {
                continue;
            };
            let Some(snapshot) = value.as_object() else {
                continue;
            };
            merge_snapshot(&mut entries, &limit_id, snapshot);
        }
    }

    let mut windows = Vec::new();
    let mut credits = Vec::new();
    for entry in entries {
        let has_windows = entry.primary.is_some() || entry.secondary.is_some();
        let has_credits = entry
            .credits
            .as_ref()
            .is_some_and(|credits| credits.state != CreditsState::Missing);
        if !has_windows && !has_credits {
            continue;
        }
        if let Some(primary) = entry.primary {
            windows.push(primary);
        }
        if let Some(secondary) = entry.secondary {
            windows.push(secondary);
        }
        if let Some(credits_info) = entry.credits {
            credits.push(credits_info);
        } else if has_windows {
            credits.push(missing_credits(&entry.limit_id));
        }
    }

    // 窗口长度、重置时间和空积分对象只供明细使用，不能独立证明读到了额度。
    if !windows.iter().any(|window| window.used_percent.is_some())
        && !credits
            .iter()
            .any(|info| info.unlimited == Some(true) || info.balance.is_some())
    {
        return Err(QuotaParseError::NoUsableData);
    }
    Ok(CodexQuotaReport { windows, credits })
}

struct LimitEntry {
    limit_id: String,
    primary: Option<QuotaWindow>,
    secondary: Option<QuotaWindow>,
    credits: Option<QuotaCredits>,
}

fn merge_snapshot(entries: &mut Vec<LimitEntry>, limit_id: &str, snapshot: &Map<String, Value>) {
    let index = match entries.iter().position(|entry| entry.limit_id == limit_id) {
        Some(index) => index,
        None => {
            entries.push(LimitEntry {
                limit_id: limit_id.to_owned(),
                primary: None,
                secondary: None,
                credits: None,
            });
            entries.len() - 1
        }
    };
    let entry = &mut entries[index];
    let primary = parse_codex_window(snapshot.get("primary"), limit_id);
    let secondary = parse_codex_window(snapshot.get("secondary"), limit_id);
    entry.primary = merge_window(entry.primary.take(), primary);
    entry.secondary = merge_window(entry.secondary.take(), secondary);
    if let Some(credits_value) = snapshot.get("credits").filter(|value| !value.is_null()) {
        let incoming = parse_credits(limit_id, Some(credits_value));
        entry.credits = merge_credits(entry.credits.take(), incoming);
    }
}

fn merge_window(
    existing: Option<QuotaWindow>,
    incoming: Option<QuotaWindow>,
) -> Option<QuotaWindow> {
    match (existing, incoming) {
        (None, incoming) => incoming,
        (existing, None) => existing,
        (Some(existing), Some(incoming)) => {
            if window_score(&incoming) > window_score(&existing) {
                Some(incoming)
            } else {
                Some(existing)
            }
        }
    }
}

fn window_score(window: &QuotaWindow) -> u8 {
    u8::from(window.used_percent.is_some()) * 4
        + u8::from(window.reset_at_unix.is_some()) * 2
        + u8::from(window.duration_minutes.is_some())
}

fn merge_credits(existing: Option<QuotaCredits>, incoming: QuotaCredits) -> Option<QuotaCredits> {
    let Some(existing) = existing else {
        return Some(incoming);
    };
    let existing_rank = credits_rank(existing.state);
    let incoming_rank = credits_rank(incoming.state);
    if incoming_rank > existing_rank
        || (incoming_rank == existing_rank
            && existing.balance.is_none()
            && incoming.balance.is_some())
    {
        Some(incoming)
    } else {
        Some(existing)
    }
}

fn credits_rank(state: CreditsState) -> u8 {
    match state {
        CreditsState::Missing => 0,
        CreditsState::Unknown => 1,
        CreditsState::Zero => 2,
        CreditsState::Available => 3,
        CreditsState::Unlimited => 4,
    }
}

fn missing_credits(limit_id: &str) -> QuotaCredits {
    QuotaCredits {
        limit_id: limit_id.to_owned(),
        state: CreditsState::Missing,
        has_credits: None,
        unlimited: None,
        balance: None,
    }
}

fn parse_codex_window(value: Option<&Value>, limit_id: &str) -> Option<QuotaWindow> {
    let object = value?.as_object()?;
    let used_percent = parse_percentage(object.get("usedPercent"));
    let duration_minutes = parse_duration_minutes(object.get("windowDurationMins"));
    let reset_at_unix = parse_unix_seconds(object.get("resetsAt"));
    if used_percent.is_none() && duration_minutes.is_none() && reset_at_unix.is_none() {
        return None;
    }
    Some(QuotaWindow {
        limit_id: limit_id.to_owned(),
        duration_minutes,
        reset_at_unix,
        used_percent,
    })
}

fn parse_credits(limit_id: &str, value: Option<&Value>) -> QuotaCredits {
    let Some(object) = value.and_then(Value::as_object) else {
        return missing_credits(limit_id);
    };
    let has_credits = object.get("hasCredits").and_then(Value::as_bool);
    let unlimited = object.get("unlimited").and_then(Value::as_bool);
    let balance = object.get("balance").and_then(decimal_from_value);
    let state = if unlimited == Some(true) {
        CreditsState::Unlimited
    } else if balance == Some(Decimal::ZERO) {
        CreditsState::Zero
    } else if balance.is_some() {
        CreditsState::Available
    } else if has_credits == Some(false) {
        CreditsState::Zero
    } else {
        CreditsState::Unknown
    };
    QuotaCredits {
        limit_id: limit_id.to_owned(),
        state,
        has_credits,
        unlimited,
        balance,
    }
}

fn snapshot_limit_id(snapshot: &Map<String, Value>) -> Option<String> {
    snapshot
        .get("limitId")
        .and_then(Value::as_str)
        .and_then(safe_limit_id)
}

/// limitId 进入输出前只允许安全 ASCII 字符，避免任意文本进入快照。
fn safe_limit_id(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 64 {
        return None;
    }
    value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        .then(|| value.to_owned())
}

fn parse_percentage(value: Option<&Value>) -> Option<Decimal> {
    let used = decimal_from_value(value?)?;
    (Decimal::ZERO..=Decimal::ONE_HUNDRED)
        .contains(&used)
        .then_some(used)
}

fn parse_duration_minutes(value: Option<&Value>) -> Option<u32> {
    let text = integer_text(value?)?;
    let minutes = text.parse::<u64>().ok()?;
    (minutes > 0).then(|| u32::try_from(minutes).ok()).flatten()
}

fn parse_unix_seconds(value: Option<&Value>) -> Option<i64> {
    // UTC 9999-12-31 23:59:59。毫秒时间戳不能当成数万年后的重置点。
    const MAX_UNIX_SECONDS: i64 = 253_402_300_799;
    let text = integer_text(value?)?;
    let seconds = text.parse::<i64>().ok()?;
    (0..=MAX_UNIX_SECONDS).contains(&seconds).then_some(seconds)
}

fn integer_text(value: &Value) -> Option<&str> {
    match value {
        Value::Number(number) => Some(number.as_str()),
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        _ => None,
    }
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

    #[test]
    fn claude_reads_only_whitelisted_window_fields() {
        let input = r#"{
            "session_id": "private-session",
            "context_window": {"used_percentage": 99, "secret": "do-not-keep"},
            "rate_limits": {
                "five_hour": {"used_percentage": 63.5, "resets_at": 1700003600, "extra": "x"},
                "seven_day": {"used_percentage": 88, "resets_at": 1700600000}
            }
        }"#;
        let limits = parse_claude_limits(input);
        assert_eq!(limits.windows.len(), 2);
        assert_eq!(limits.windows[0].limit_id, "five_hour");
        assert_eq!(limits.windows[0].duration_minutes, Some(300));
        assert_eq!(limits.windows[0].used_percent, Some(decimal("63.5")));
        assert_eq!(limits.windows[0].reset_at_unix, Some(1_700_003_600));
        assert_eq!(limits.windows[1].limit_id, "seven_day");
        assert_eq!(limits.windows[1].duration_minutes, Some(10_080));
        assert_eq!(limits.windows[1].used_percent, Some(decimal("88")));
        assert_eq!(limits.windows[1].reset_at_unix, Some(1_700_600_000));
    }

    #[test]
    fn claude_missing_or_invalid_values_are_not_zero_filled() {
        let missing = r#"{"rate_limits":{"five_hour":{"resets_at":1700003600}}}"#;
        assert!(parse_claude_limits(missing).windows.is_empty());

        let invalid = r#"{"rate_limits":{
            "five_hour":{"used_percentage":-1,"resets_at":1700003600},
            "seven_day":{"used_percentage":100.1,"resets_at":"soon"}
        }}"#;
        assert!(parse_claude_limits(invalid).windows.is_empty());

        let partial = r#"{"rate_limits":{
            "five_hour":{"used_percentage":0},
            "seven_day":{"used_percentage":88,"resets_at":-5}
        }}"#;
        let limits = parse_claude_limits(partial);
        assert_eq!(limits.windows.len(), 2);
        assert_eq!(limits.windows[0].used_percent, Some(Decimal::ZERO));
        assert_eq!(limits.windows[0].reset_at_unix, None);
        assert_eq!(limits.windows[1].reset_at_unix, None);
        assert_eq!(limits.windows[0].remaining_percent(), Some(decimal("100")));
        assert_eq!(limits.windows[1].remaining_percent(), Some(decimal("12")));
    }

    #[test]
    fn codex_dedupes_by_limit_id_and_keeps_actual_window_lengths() {
        let result = serde_json::json!({
            "rateLimits": {
                "limitId": "codex",
                "primary": {"usedPercent": 63, "windowDurationMins": 300, "resetsAt": 1700003600},
                "secondary": {"usedPercent": 88, "windowDurationMins": 10080, "resetsAt": 1700600000},
                "credits": {"hasCredits": true, "unlimited": false, "balance": "12.5"}
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 1, "windowDurationMins": 300, "resetsAt": 1700003600}
                },
                "other-model": {
                    "primary": {"usedPercent": 10, "windowDurationMins": 600, "resetsAt": 1700004000},
                    "credits": {"hasCredits": true, "unlimited": true, "balance": null}
                }
            }
        });
        let report = parse_codex_rate_limits(&result).unwrap();
        assert_eq!(report.windows.len(), 3);
        let codex_windows: Vec<_> = report
            .windows
            .iter()
            .filter(|window| window.limit_id == "codex")
            .collect();
        assert_eq!(codex_windows.len(), 2);
        assert_eq!(codex_windows[0].duration_minutes, Some(300));
        assert_eq!(codex_windows[0].used_percent, Some(decimal("63")));
        assert_eq!(codex_windows[1].duration_minutes, Some(10_080));
        assert_eq!(codex_windows[1].used_percent, Some(decimal("88")));
        let other = report
            .windows
            .iter()
            .find(|window| window.limit_id == "other-model")
            .unwrap();
        assert_eq!(other.duration_minutes, Some(600));
        assert_eq!(report.credits.len(), 2);
        assert_eq!(report.credits[0].state, CreditsState::Available);
        assert_eq!(report.credits[0].balance, Some(decimal("12.5")));
        assert_eq!(report.credits[1].state, CreditsState::Unlimited);
        assert_eq!(report.credits[1].unlimited, Some(true));
    }

    #[test]
    fn codex_credits_distinguish_missing_unlimited_zero_and_partial() {
        let result = serde_json::json!({
            "rateLimitsByLimitId": {
                "missing": {"primary": {"usedPercent": 5, "windowDurationMins": 300}},
                "unlimited": {"credits": {"hasCredits": true, "unlimited": true, "balance": null}},
                "zero": {"credits": {"hasCredits": true, "unlimited": false, "balance": "0"}},
                "partial": {
                    "primary": {"usedPercent": "bad", "windowDurationMins": 900, "resetsAt": 1700000000},
                    "secondary": {"usedPercent": 150, "windowDurationMins": 0, "resetsAt": "bad"}
                }
            }
        });
        let report = parse_codex_rate_limits(&result).unwrap();
        let credits: Vec<_> = report
            .credits
            .iter()
            .map(|credits| (credits.limit_id.as_str(), credits.state))
            .collect();
        assert!(credits.contains(&("missing", CreditsState::Missing)));
        assert!(credits.contains(&("unlimited", CreditsState::Unlimited)));
        assert!(credits.contains(&("zero", CreditsState::Zero)));
        let partial = report
            .windows
            .iter()
            .find(|window| window.limit_id == "partial")
            .unwrap();
        assert_eq!(partial.used_percent, None);
        assert_eq!(partial.remaining_percent(), None);
        assert_eq!(partial.duration_minutes, Some(900));
        assert_eq!(partial.reset_at_unix, Some(1_700_000_000));
        // 完全无效的 secondary 不进入结果，也不补零。
        assert_eq!(
            report
                .windows
                .iter()
                .filter(|window| window.limit_id == "partial")
                .count(),
            1
        );
    }

    #[test]
    fn codex_empty_or_invalid_payload_is_no_usable_data() {
        assert_eq!(
            parse_codex_rate_limits(&serde_json::json!({})),
            Err(QuotaParseError::NoUsableData)
        );
        assert_eq!(
            parse_codex_rate_limits(&serde_json::json!({"rateLimits": null})),
            Err(QuotaParseError::NoUsableData)
        );
        assert_eq!(
            parse_codex_rate_limits(&serde_json::json!({"rateLimitsByLimitId": {"bad id!": {}}})),
            Err(QuotaParseError::NoUsableData)
        );
    }
}
