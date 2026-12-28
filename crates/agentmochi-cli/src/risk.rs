//! CLI 风险与告警接线：从本地快照/Claude 样本与 SQLite 历史构造预测，
//! 用统一风险引擎生成摘要覆盖、明细行和提醒事件。
//!
//! 预测按账号、指标、单位与周期隔离；告警状态存入 `alerts.json`，首次样本只建基线。
//! 所有预测与风险计算沿用 core 的纯函数，窗口层只接收已经格式化好的安全文本。

use agentmochi_adapters::{
    BalanceMetric, CopilotQuotaLimit, Decimal, KeyLimitInfo, parse_iso8601_unix,
};
use agentmochi_core::{
    alerts::{
        AlertEvent, AlertMemory, AlertObservation, AlertPolicy, AlertStore, EventKind,
        ObservationError, Suppression, ValidObservation,
    },
    config::{Config, ConfigStore},
    forecast::{
        BALANCE_DAYS, BalanceEstimate, BalanceForecast, BalancePoint, ForecastBlocker,
        QUOTA_WINDOW_SECONDS, QuotaEstimate, QuotaForecast, QuotaPoint, forecast_balance,
        forecast_quota,
    },
    history::{HistoryError, HistoryOptions, HistoryReader, HistoryStore},
    model::{Account, Provider},
    risk::{
        AccountRiskInput, MetricRiskInput, PredictionInput, RiskAssessment, RiskLevel, RiskReason,
        RiskValue, assess_account,
    },
    settings::{Language, RiskThresholds, Settings, SettingsStore, local_minute_of_day, localized},
    summary::{DataState, RiskCellOverride, Summary, Value as SummaryValue},
};
use agentmochi_windows::UiEvent;
use std::collections::BTreeMap;

use crate::{
    cache,
    report::{CliMetric, SafeMetric},
    settings::load_settings,
    summary::{LocalAccount, LocalData, local_accounts},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForecastView {
    Quota(QuotaEstimate),
    Balance(BalanceEstimate),
    Unavailable(ForecastBlocker),
    NotApplicable,
}

/// Identity for rendering an assessed metric without parsing a localized
/// label or a history key. Quota durations are in minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricKind {
    Balance,
    /// Show the exact monetary allowance, even when risk uses a derived ratio.
    Key {
        remaining: Decimal,
        currency: agentmochi_adapters::Currency,
    },
    Account,
    Quota(Option<u32>),
    Credits,
    Premium,
    Completions,
    Chat,
    Requests,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricRiskView {
    pub kind: MetricKind,
    pub metric_key: String,
    pub period_key: String,
    pub label_zh: String,
    pub label_en: String,
    pub value: RiskValue,
    pub reset_at_unix: Option<i64>,
    pub reset_text: Option<String>,
    pub forecast: ForecastView,
    pub risk: RiskLevel,
    pub predicted_panic: bool,
    pub reasons: Vec<RiskReason>,
}

impl MetricRiskView {
    pub fn label(&self, language: Language) -> &str {
        if language.is_en() {
            &self.label_en
        } else {
            &self.label_zh
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRiskView {
    pub account_id: u64,
    pub provider: Provider,
    pub assessment: RiskAssessment,
    pub metrics: Vec<MetricRiskView>,
}

struct HistoryPoint {
    sampled: i64,
    metrics: Vec<SafeMetric>,
}

mod forecast_cache;
pub(crate) use forecast_cache::ForecastCache;

#[cfg(test)]
mod forecast_history_tests;

const DAY: i64 = 86_400;

#[derive(Default)]
struct ForecastHistory {
    quotas: Vec<HistoryPoint>,
    balances: BTreeMap<&'static str, BalanceSeries>,
}

/// 余额预测只使用每天的首末值、当前值和任意一次回升的证据。
/// 先合并同一秒的更正，再压缩，中间发生充值后又被花掉也不能漏报。
#[derive(Default)]
struct BalanceSeries {
    points: Vec<BalancePoint>,
    pending: Option<BalancePoint>,
    recovered: bool,
}

impl BalanceSeries {
    fn record(&mut self, sampled: i64, available: Decimal, snapshot: Option<i64>) {
        // 当前快照最后插入，优先于同秒历史。乱序快照两侧分别保留首末值。
        if self.recovered || snapshot == Some(sampled) {
            return;
        }
        let Some(prev) = self.pending.replace(BalancePoint {
            sampled_unix: sampled,
            available,
        }) else {
            return;
        };
        if prev.sampled_unix == sampled {
            return;
        }
        let len = self.points.len();
        if self
            .points
            .last()
            .is_some_and(|last| prev.available > last.available)
        {
            // 保留这对相邻样本；核心预测器优先判断回升，后续样本不能抵消它。
            self.recovered = true;
        } else if len >= 2 {
            let first = self.points[len - 2].sampled_unix;
            if first.div_euclid(DAY) == prev.sampled_unix.div_euclid(DAY)
                && snapshot.is_none_or(|time| time <= first || time >= prev.sampled_unix)
            {
                self.points.pop();
            }
        }
        self.points.push(prev);
    }

    fn series(&self) -> Vec<BalancePoint> {
        let mut points = self.points.clone();
        points.extend(self.pending.clone());
        points
    }
}

fn forecast_start(data: &LocalData, provider: Provider, now: i64) -> Option<i64> {
    let quota_start = now.saturating_sub(QUOTA_WINDOW_SECONDS).max(0);
    match data {
        LocalData::None => None,
        LocalData::Claude(sample) => sample
            .windows
            .iter()
            .any(|w| {
                w.reset_at_unix.is_some_and(|time| time > now) && w.remaining_percent().is_some()
            })
            .then_some(quota_start),
        LocalData::Snapshot(snapshot) => {
            let mut start = None;
            for metric in crate::summary::monitor_metrics(provider, snapshot) {
                match metric {
                    SafeMetric::Balance(BalanceMetric::Balance(b)) if b.available.is_some() => {
                        let today = now.div_euclid(DAY).saturating_mul(DAY);
                        return Some(today.saturating_sub(BALANCE_DAYS as i64 * DAY).max(0));
                    }
                    SafeMetric::Cli(CliMetric::Quota {
                        reset_at_unix,
                        expired,
                        used_percent,
                        remaining_percent,
                        ..
                    }) if *expired != Some(true)
                        && reset_at_unix.is_some_and(|t| t > now)
                        && (used_percent.is_some() || remaining_percent.is_some()) =>
                    {
                        start = Some(quota_start)
                    }
                    SafeMetric::Copilot(limit)
                        if !limit.unlimited
                            && limit.remaining_percentage.is_some()
                            && limit.reset_at_unix.is_some_and(|t| t > now) =>
                    {
                        start = Some(quota_start)
                    }
                    _ => {}
                }
            }
            start
        }
    }
}

fn history_points(
    store: &HistoryStore,
    reader: &mut Option<HistoryReader>,
    local: &LocalAccount,
    now_unix: i64,
) -> Result<ForecastHistory, HistoryError> {
    let provider = local.account.provider;
    let Some(since) = forecast_start(&local.data, provider, now_unix) else {
        return Ok(ForecastHistory::default());
    };
    let reader = match reader {
        Some(reader) => reader,
        None => reader.insert(store.reader()?),
    };
    let snapshot = match &local.data {
        LocalData::Snapshot(snapshot) => snapshot.last_success_unix,
        _ => None,
    };
    let mut history = ForecastHistory::default();
    let quota_start = now_unix.saturating_sub(QUOTA_WINDOW_SECONDS);
    // 一秒一次、多窗口的正常读数也应容纳；异常大记录不保留残缺序列。
    let mut quota_bytes = 0_usize;
    const MAX_QUOTA_BYTES: usize = 4 * 1024 * 1024;
    reader.visit_forecast_samples(provider, local.account.id, since, now_unix, |sample| {
        if quota_bytes > MAX_QUOTA_BYTES {
            return;
        }
        let sampled = sample.sampled_unix;
        let Ok(mut metrics) = serde_json::from_str::<Vec<SafeMetric>>(&sample.metrics_json) else {
            return;
        };
        metrics.retain(|metric| match metric {
            SafeMetric::Balance(BalanceMetric::Balance(b)) => {
                if let Some(available) = b.available {
                    history
                        .balances
                        .entry(b.currency.code())
                        .or_default()
                        .record(sampled, available, snapshot);
                }
                false
            }
            SafeMetric::Cli(CliMetric::Quota { .. }) | SafeMetric::Copilot(_) => {
                sampled >= quota_start
            }
            _ => false,
        });
        if !metrics.is_empty() {
            quota_bytes += sample.metrics_json.len();
            history.quotas.push(HistoryPoint { sampled, metrics });
        }
    })?;
    if quota_bytes > MAX_QUOTA_BYTES {
        return Err(HistoryError::Invalid);
    }
    Ok(history)
}

/// SQLite 已按 (秒, id) 排序，常规插入和同秒覆盖均 O(1)。
/// 只有单独补入的快照可能早于历史末尾。
fn upsert_point<T>(points: &mut Vec<T>, new: T, sampled: impl Fn(&T) -> i64) {
    let when = sampled(&new);
    if let Some(last) = points.last_mut() {
        if when == sampled(last) {
            *last = new;
            return;
        }
        if when < sampled(last) {
            match points.binary_search_by_key(&when, sampled) {
                Ok(index) => points[index] = new,
                Err(index) => points.insert(index, new),
            }
            return;
        }
    }
    points.push(new);
}

fn upsert_quota(points: &mut Vec<QuotaPoint>, sampled: i64, remaining: Decimal, reset: i64) {
    upsert_point(
        points,
        QuotaPoint {
            sampled_unix: sampled,
            remaining_percent: remaining,
            reset_at_unix: reset,
        },
        |p| p.sampled_unix,
    );
}

fn upsert_balance(points: &mut Vec<BalancePoint>, sampled: i64, available: Decimal) {
    upsert_point(
        points,
        BalancePoint {
            sampled_unix: sampled,
            available,
        },
        |p| p.sampled_unix,
    );
}

fn window_label(limit_id: &str, duration: Option<u32>) -> (String, String) {
    match (limit_id, duration) {
        ("five_hour", _) => ("5 小时窗口".to_owned(), "5-hour window".to_owned()),
        ("seven_day", _) => ("7 天窗口".to_owned(), "7-day window".to_owned()),
        _ => (format!("窗口 {limit_id}"), format!("Window {limit_id}")),
    }
}

fn quota_metric_from_safe(
    metric: &SafeMetric,
    limit_id: &str,
    duration: Option<u32>,
    now_unix: i64,
) -> Option<(Decimal, Option<i64>, bool)> {
    match metric {
        SafeMetric::Cli(CliMetric::Quota {
            limit_id: id,
            duration_minutes,
            reset_at_unix,
            used_percent,
            remaining_percent,
            expired,
        }) if id == limit_id && *duration_minutes == duration => {
            let reset_passed = reset_at_unix.is_some_and(|reset| reset <= now_unix);
            if *expired == Some(true) || reset_passed {
                return None;
            }
            let remaining = remaining_percent
                .or_else(|| used_percent.and_then(|used| Decimal::ONE_HUNDRED.checked_sub(used)))?;
            Some((
                remaining.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED),
                *reset_at_unix,
                false,
            ))
        }
        _ => None,
    }
}

fn copilot_series(history: &[HistoryPoint], quota_type: &str) -> Vec<QuotaPoint> {
    let mut points = Vec::new();
    for hp in history {
        for metric in &hp.metrics {
            if let SafeMetric::Copilot(CopilotQuotaLimit {
                quota_type: kind,
                remaining_percentage: Some(remaining),
                reset_at_unix: Some(reset),
                unlimited: false,
                ..
            }) = metric
                && kind == quota_type
                && *reset > 0
            {
                upsert_quota(
                    &mut points,
                    hp.sampled,
                    (*remaining).clamp(Decimal::ZERO, Decimal::ONE_HUNDRED),
                    *reset,
                );
            }
        }
    }
    points
}

fn quota_series_from_history(
    history: &[HistoryPoint],
    limit_id: &str,
    duration: Option<u32>,
    now_unix: i64,
    codex_reset: Option<i64>,
) -> Vec<QuotaPoint> {
    let mut points = Vec::new();
    for hp in history {
        for metric in &hp.metrics {
            if let Some((remaining, Some(reset), _)) =
                quota_metric_from_safe(metric, limit_id, duration, now_unix)
            {
                // 同一 Codex 窗口以本次读数为锚，仅在预测副本中消除 1 秒取整差异。
                let reset = codex_reset
                    .filter(|anchor| matches!(duration, Some(1..)) && anchor.abs_diff(reset) <= 1)
                    .unwrap_or(reset);
                upsert_quota(&mut points, hp.sampled, remaining, reset);
            }
        }
    }
    points
}

fn quota_forecast_view(
    points: &[QuotaPoint],
    reset_at_unix: Option<i64>,
    now_unix: i64,
    max_gap: i64,
) -> ForecastView {
    let Some(reset) = reset_at_unix else {
        return ForecastView::NotApplicable;
    };
    if reset <= now_unix {
        return ForecastView::Unavailable(ForecastBlocker::ResetPassed);
    }
    match forecast_quota(points, now_unix, max_gap) {
        QuotaForecast::Estimate(estimate) => ForecastView::Quota(estimate),
        QuotaForecast::Unavailable(blocker) => ForecastView::Unavailable(blocker),
    }
}

fn balance_forecast_view(points: &[BalancePoint], now_unix: i64) -> ForecastView {
    match forecast_balance(points, now_unix) {
        BalanceForecast::Estimate(estimate) => ForecastView::Balance(estimate),
        BalanceForecast::Unavailable(blocker) => ForecastView::Unavailable(blocker),
    }
}

fn key_limit_percent(info: &KeyLimitInfo) -> Option<Decimal> {
    let remaining = info.remaining?;
    let limit = info.limit.filter(|limit| *limit > Decimal::ZERO)?;
    let percent = if remaining >= limit {
        Decimal::ONE_HUNDRED
    } else if remaining <= Decimal::ZERO {
        Decimal::ZERO
    } else {
        remaining
            .checked_div(limit)
            .and_then(|ratio| ratio.checked_mul(Decimal::ONE_HUNDRED))
            .filter(|value| *value > Decimal::ZERO)
            .map(|value| value.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED))
            .unwrap_or_else(|| Decimal::new(1, 28))
    };
    Some(percent)
}

fn build_metrics(
    local: &LocalAccount,
    forecast_history: &ForecastHistory,
    config: &Config,
    now_unix: i64,
) -> Vec<MetricRiskView> {
    let history = &forecast_history.quotas;
    let max_gap = i64::from(config.refresh_seconds.max(1))
        .saturating_mul(2)
        .max(60);
    let mut metrics = Vec::new();
    let snapshot_time = match &local.data {
        LocalData::Snapshot(snapshot) => snapshot.last_success_unix,
        LocalData::Claude(sample) => Some(sample.observed_at_unix),
        LocalData::None => None,
    };
    match &local.data {
        LocalData::Snapshot(snapshot) => {
            for metric in crate::summary::monitor_metrics(local.account.provider, snapshot) {
                match metric {
                    SafeMetric::Balance(BalanceMetric::Balance(amount)) => {
                        let currency = amount.currency.code();
                        let Some(available) = amount.available else {
                            continue;
                        };
                        let mut series = forecast_history
                            .balances
                            .get(currency)
                            .map(BalanceSeries::series)
                            .unwrap_or_default();
                        if let Some(sampled) = snapshot_time {
                            upsert_balance(&mut series, sampled, available);
                        }
                        let forecast = balance_forecast_view(&series, now_unix);
                        metrics.push(MetricRiskView {
                            kind: MetricKind::Balance,
                            metric_key: format!("balance:{currency}"),
                            period_key: format!("balance:{currency}"),
                            label_zh: format!("可用余额 {currency}"),
                            label_en: format!("Available balance {currency}"),
                            value: RiskValue::Amount {
                                currency: currency.to_owned(),
                                amount: available,
                            },
                            reset_at_unix: None,
                            reset_text: None,
                            forecast,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                    SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => {
                        let currency = info.currency.code();
                        let Some(remaining) = info.remaining else {
                            continue;
                        };
                        let reset_at = info.reset.as_deref().and_then(parse_iso8601_unix);
                        let reset_text = info.reset.clone();
                        let (value, forecast) = match key_limit_percent(info) {
                            Some(percent) => {
                                (RiskValue::Percent(percent), ForecastView::NotApplicable)
                            }
                            None => (
                                RiskValue::Amount {
                                    currency: currency.to_owned(),
                                    amount: remaining,
                                },
                                ForecastView::NotApplicable,
                            ),
                        };
                        metrics.push(MetricRiskView {
                            kind: MetricKind::Key {
                                remaining,
                                currency: info.currency,
                            },
                            metric_key: format!("key_limit:{currency}"),
                            period_key: format!(
                                "key_limit:{currency}:{}",
                                reset_text.as_deref().unwrap_or("none")
                            ),
                            label_zh: "Key 剩余".to_owned(),
                            label_en: "Key remaining".to_owned(),
                            value,
                            reset_at_unix: reset_at,
                            reset_text,
                            forecast,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                    SafeMetric::Balance(BalanceMetric::Credits(info)) => {
                        let currency = info.currency.code();
                        let Some(remaining) = info.remaining else {
                            continue;
                        };
                        metrics.push(MetricRiskView {
                            kind: MetricKind::Account,
                            metric_key: format!("credits:{currency}"),
                            period_key: format!("credits:{currency}"),
                            label_zh: "账户剩余".to_owned(),
                            label_en: "Account remaining".to_owned(),
                            value: RiskValue::Amount {
                                currency: currency.to_owned(),
                                amount: remaining,
                            },
                            reset_at_unix: None,
                            reset_text: None,
                            forecast: ForecastView::NotApplicable,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                    SafeMetric::Copilot(limit) => {
                        let quota_type = &limit.quota_type;
                        let reset_at = limit.reset_at_unix;
                        let (value, forecast) = if limit.unlimited {
                            (RiskValue::Unlimited, ForecastView::NotApplicable)
                        } else if let Some(remaining) = limit.remaining_percentage {
                            let mut series = copilot_series(history, quota_type);
                            if let (Some(reset), Some(sampled)) = (reset_at, snapshot_time) {
                                upsert_quota(
                                    &mut series,
                                    sampled,
                                    remaining.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED),
                                    reset,
                                );
                            }
                            let forecast =
                                quota_forecast_view(&series, reset_at, now_unix, max_gap);
                            (
                                RiskValue::Percent(
                                    remaining.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED),
                                ),
                                forecast,
                            )
                        } else {
                            (
                                RiskValue::Missing,
                                quota_forecast_view(&[], reset_at, now_unix, max_gap),
                            )
                        };
                        metrics.push(MetricRiskView {
                            kind: match quota_type.as_str() {
                                "premium_interactions" => MetricKind::Premium,
                                "completions" => MetricKind::Completions,
                                "chat" => MetricKind::Chat,
                                _ => MetricKind::Requests,
                            },
                            metric_key: format!("copilot:{quota_type}"),
                            period_key: format!(
                                "copilot:{quota_type}:reset:{}",
                                reset_at
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "none".into())
                            ),
                            label_zh: format!("Copilot {quota_type}"),
                            label_en: format!("Copilot {quota_type}"),
                            value,
                            reset_at_unix: reset_at,
                            reset_text: None,
                            forecast,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                    SafeMetric::Glm(_) => {}
                    SafeMetric::Cli(CliMetric::Quota {
                        limit_id,
                        duration_minutes,
                        reset_at_unix,
                        used_percent,
                        remaining_percent,
                        expired,
                    }) => {
                        let (label_zh, label_en) = window_label(limit_id, *duration_minutes);
                        let reset_passed = reset_at_unix.is_some_and(|reset| reset <= now_unix);
                        let remaining = if *expired == Some(true) || reset_passed {
                            None
                        } else {
                            remaining_percent
                                .or_else(|| {
                                    used_percent
                                        .and_then(|used| Decimal::ONE_HUNDRED.checked_sub(used))
                                })
                                .map(|value| value.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED))
                        };
                        let (value, forecast) = match remaining {
                            Some(remaining) => {
                                let mut series = quota_series_from_history(
                                    history,
                                    limit_id,
                                    *duration_minutes,
                                    now_unix,
                                    reset_at_unix
                                        .filter(|_| local.account.provider == Provider::Codex),
                                );
                                if let (Some(reset), Some(sampled)) = (reset_at_unix, snapshot_time)
                                {
                                    upsert_quota(&mut series, sampled, remaining, *reset);
                                }
                                let forecast =
                                    quota_forecast_view(&series, *reset_at_unix, now_unix, max_gap);
                                (RiskValue::Percent(remaining), forecast)
                            }
                            None => (
                                RiskValue::Missing,
                                quota_forecast_view(&[], *reset_at_unix, now_unix, max_gap),
                            ),
                        };
                        metrics.push(MetricRiskView {
                            kind: MetricKind::Quota(*duration_minutes),
                            metric_key: format!(
                                "quota:{limit_id}:{}",
                                duration_minutes
                                    .map(|d| d.to_string())
                                    .unwrap_or_else(|| "none".into())
                            ),
                            period_key: format!(
                                "quota:{limit_id}:reset:{}",
                                reset_at_unix
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "none".into())
                            ),
                            label_zh,
                            label_en,
                            value,
                            reset_at_unix: *reset_at_unix,
                            reset_text: None,
                            forecast,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                    SafeMetric::Cli(CliMetric::CodexCredits { .. }) => {
                        let value = match crate::summary::metric_value(metric, now_unix) {
                            Some(SummaryValue::Unlimited) => RiskValue::Unlimited,
                            Some(SummaryValue::Amount { currency, amount }) => {
                                RiskValue::Amount { currency, amount }
                            }
                            _ => continue,
                        };
                        metrics.push(MetricRiskView {
                            kind: MetricKind::Credits,
                            metric_key: "codex_credits".to_owned(),
                            period_key: "codex_credits".to_owned(),
                            label_zh: "Codex 积分".to_owned(),
                            label_en: "Codex credits".to_owned(),
                            value,
                            reset_at_unix: None,
                            reset_text: None,
                            forecast: ForecastView::NotApplicable,
                            risk: RiskLevel::Normal,
                            predicted_panic: false,
                            reasons: Vec::new(),
                        });
                    }
                }
            }
        }
        LocalData::Claude(sample) => {
            for window in &sample.windows {
                let (label_zh, label_en) = window_label(&window.limit_id, window.duration_minutes);
                let reset_passed = window.reset_at_unix.is_some_and(|reset| reset <= now_unix);
                let remaining = if reset_passed {
                    None
                } else {
                    window
                        .remaining_percent()
                        .map(|value| value.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED))
                };
                let (value, forecast) = match remaining {
                    Some(remaining) => {
                        let mut series = quota_series_from_history(
                            history,
                            &window.limit_id,
                            window.duration_minutes,
                            now_unix,
                            None,
                        );
                        if let Some(reset) = window.reset_at_unix {
                            upsert_quota(&mut series, sample.observed_at_unix, remaining, reset);
                        }
                        let forecast =
                            quota_forecast_view(&series, window.reset_at_unix, now_unix, max_gap);
                        (RiskValue::Percent(remaining), forecast)
                    }
                    None => (
                        RiskValue::Missing,
                        quota_forecast_view(&[], window.reset_at_unix, now_unix, max_gap),
                    ),
                };
                metrics.push(MetricRiskView {
                    kind: MetricKind::Quota(window.duration_minutes),
                    metric_key: format!(
                        "quota:{}:{}",
                        window.limit_id,
                        window
                            .duration_minutes
                            .map(|d| d.to_string())
                            .unwrap_or_else(|| "none".into())
                    ),
                    period_key: format!(
                        "quota:{}:reset:{}",
                        window.limit_id,
                        window
                            .reset_at_unix
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "none".into())
                    ),
                    label_zh,
                    label_en,
                    value,
                    reset_at_unix: window.reset_at_unix,
                    reset_text: None,
                    forecast,
                    risk: RiskLevel::Normal,
                    predicted_panic: false,
                    reasons: Vec::new(),
                });
            }
        }
        LocalData::None => {}
    }
    metrics
}

fn metric_input(metric: &MetricRiskView) -> MetricRiskInput {
    let prediction = match &metric.forecast {
        ForecastView::Quota(estimate) => Some(PredictionInput::Quota(estimate.clone())),
        ForecastView::Balance(estimate) => Some(PredictionInput::Balance(estimate.clone())),
        _ => None,
    };
    let blocker = match &metric.forecast {
        ForecastView::Unavailable(blocker) => Some(*blocker),
        _ => None,
    };
    MetricRiskInput {
        metric_key: metric.metric_key.clone(),
        period_key: metric.period_key.clone(),
        value: metric.value.clone(),
        reset_at_unix: metric.reset_at_unix,
        prediction,
        forecast_blocker: blocker,
    }
}

fn finalize_account_risk(
    local: &LocalAccount,
    thresholds: &RiskThresholds,
    mut metrics: Vec<MetricRiskView>,
) -> AccountRiskView {
    let trusted = local.observation.state == DataState::Ok;
    let auth_failed = local.observation.state == DataState::AuthFailed;
    for metric in &mut metrics {
        let input = AccountRiskInput {
            account_id: local.account.id,
            provider: local.account.provider,
            trusted,
            auth_failed,
            metrics: vec![metric_input(metric)],
        };
        let assessment = assess_account(&input, thresholds);
        metric.risk = assessment.level;
        metric.predicted_panic = assessment.predicted_panic;
        metric.reasons = assessment.reasons;
    }
    let input = AccountRiskInput {
        account_id: local.account.id,
        provider: local.account.provider,
        trusted,
        auth_failed,
        metrics: metrics.iter().map(metric_input).collect(),
    };
    let assessment = assess_account(&input, thresholds);
    AccountRiskView {
        account_id: local.account.id,
        provider: local.account.provider,
        assessment,
        metrics,
    }
}

/// 评估一批已读取的本地账号；纯本地读取，不联网、不写文件。
pub(crate) fn assess_locals(
    root: &std::path::Path,
    config: &Config,
    locals: &[LocalAccount],
    settings: &Settings,
    now_unix: i64,
) -> BTreeMap<u64, AccountRiskView> {
    assess_locals_with_cache(root, config, locals, settings, now_unix, None)
}

pub(crate) fn assess_locals_with_cache(
    root: &std::path::Path,
    config: &Config,
    locals: &[LocalAccount],
    settings: &Settings,
    now_unix: i64,
    mut cache: Option<&mut ForecastCache>,
) -> BTreeMap<u64, AccountRiskView> {
    let thresholds = RiskThresholds::from_settings(settings);
    let mut map = BTreeMap::new();
    let options = HistoryOptions::new(
        settings.history_retention_days,
        settings.diagnostic_retention_days,
    );
    let store = HistoryStore::with_options(root, options);
    if let Some(cache) = cache.as_deref_mut() {
        cache.prepare(&store, locals, now_unix);
    }
    let mut reader = None;
    let empty = ForecastHistory::default();
    for local in locals {
        let mut fresh = None;
        let history = match cache
            .as_deref()
            .and_then(|cache| cache.get(local.account.id))
        {
            Some(hit) => hit,
            None => {
                fresh = history_points(&store, &mut reader, local, now_unix).ok();
                fresh.as_ref().unwrap_or(&empty)
            }
        };
        let metrics = build_metrics(local, history, config, now_unix);
        if let (Some(cache), Some(fresh)) = (cache.as_deref_mut(), fresh) {
            cache.remember(local, fresh);
        }
        let view = finalize_account_risk(local, &thresholds, metrics);
        map.insert(local.account.id, view);
    }
    if let Some(cache) = cache
        && cache.changed_during_load(&store)
    {
        // 跨账号读取期间发生写入。丢弃这批结果，只重读一次，不无限重试。
        *cache = ForecastCache::default();
        drop(reader);
        return assess_locals(root, config, locals, settings, now_unix);
    }
    map
}

/// 读取配置与本地数据，生成风险视图（摘要/明细/CLI 共用）。
pub fn assess_root(root: &std::path::Path, now_unix: i64) -> BTreeMap<u64, AccountRiskView> {
    let store = ConfigStore::new(root);
    let Ok(config) = store.load() else {
        return BTreeMap::new();
    };
    let settings = load_settings(root);
    let locals = local_accounts(root, &config, now_unix);
    assess_locals(root, &config, &locals, &settings, now_unix)
}

pub fn summary_overrides(
    risks: &BTreeMap<u64, AccountRiskView>,
) -> BTreeMap<u64, RiskCellOverride> {
    let mut map = BTreeMap::new();
    for (id, view) in risks {
        if !view.assessment.trusted || view.assessment.auth_failed {
            continue;
        }
        let primary = view
            .assessment
            .primary_index
            .and_then(|index| view.metrics.get(index))
            .map(|metric| risk_to_summary_value(&metric.value));
        map.insert(
            *id,
            RiskCellOverride {
                level: view.assessment.level,
                primary_value: primary,
                predicted_panic: view.assessment.predicted_panic,
            },
        );
    }
    map
}

fn risk_to_summary_value(value: &RiskValue) -> SummaryValue {
    match value {
        RiskValue::Percent(value) => SummaryValue::Percent(*value),
        RiskValue::Amount { currency, amount } => SummaryValue::Amount {
            currency: currency.clone(),
            amount: *amount,
        },
        RiskValue::Unlimited => SummaryValue::Unlimited,
        RiskValue::Missing => SummaryValue::Missing,
    }
}

pub fn raw_value_text(language: Language, value: &RiskValue) -> String {
    match value {
        RiskValue::Percent(value) => format!("{}%", value.normalize()),
        RiskValue::Amount { currency, amount } => {
            if currency.is_empty() {
                format!("{}", amount.normalize())
            } else {
                format!("{} {}", amount.normalize(), currency)
            }
        }
        RiskValue::Unlimited => localized(language, "无限量", "unlimited").to_string(),
        RiskValue::Missing => localized(language, "未知", "unknown").to_string(),
    }
}

/// Unix 秒转 UTC `YYYY-MM-DD HH:MM UTC`，用于展示重置时间与预计耗尽时间。
pub fn format_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let seconds = unix.rem_euclid(86_400);
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

pub fn forecast_lines(language: Language, metric: &MetricRiskView) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(reset) = metric.reset_at_unix {
        lines.push(localized(
            language,
            &format!("重置时间：{}", format_utc(reset)),
            &format!("Reset time: {}", format_utc(reset)),
        ));
    } else if let Some(text) = &metric.reset_text {
        lines.push(localized(
            language,
            &format!("重置周期：{text}"),
            &format!("Reset period: {text}"),
        ));
    } else {
        lines.push(localized(language, "重置时间：未知", "Reset time: unknown"));
    }
    match &metric.forecast {
        ForecastView::Quota(estimate) => {
            lines.push(localized(
                language,
                &format!(
                    "估算依据：近 30 分钟 {} 个连续同周期样本，首 {}% → 末 {}%，消耗速率 {}/分钟",
                    estimate.sample_count,
                    estimate.first_remaining.normalize(),
                    estimate.last_remaining.normalize(),
                    estimate.rate_per_minute.normalize()
                ),
                &format!(
                    "Estimate basis: {} contiguous same-period samples in last 30 min, first {}% -> last {}%, rate {}/min",
                    estimate.sample_count,
                    estimate.first_remaining.normalize(),
                    estimate.last_remaining.normalize(),
                    estimate.rate_per_minute.normalize()
                ),
            ));
            lines.push(localized(
                language,
                &format!(
                    "预计耗尽：{}（{}）",
                    format_utc(estimate.eta_unix),
                    if estimate.exhausts_before_reset {
                        "严格早于重置"
                    } else {
                        "不早于重置"
                    }
                ),
                &format!(
                    "Estimated exhaustion: {} ({})",
                    format_utc(estimate.eta_unix),
                    if estimate.exhausts_before_reset {
                        "strictly before reset"
                    } else {
                        "not before reset"
                    }
                ),
            ));
        }
        ForecastView::Balance(estimate) => {
            lines.push(localized(
                language,
                &format!(
                    "估算依据：七个完整日日均消耗 {}（每日 {}）",
                    estimate.average_daily.normalize(),
                    estimate
                        .daily_consumption
                        .iter()
                        .map(|value| value.normalize().to_string())
                        .collect::<Vec<_>>()
                        .join("、")
                ),
                &format!(
                    "Estimate basis: 7 complete days average daily consumption {} (daily {})",
                    estimate.average_daily.normalize(),
                    estimate
                        .daily_consumption
                        .iter()
                        .map(|value| value.normalize().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
            lines.push(localized(
                language,
                &format!(
                    "预计可用：{} 天（{}）",
                    estimate.days_remaining.normalize(),
                    if estimate.warning_under_three_days {
                        "不足三天"
                    } else {
                        "不少于三天"
                    }
                ),
                &format!(
                    "Estimated days remaining: {} ({})",
                    estimate.days_remaining.normalize(),
                    if estimate.warning_under_three_days {
                        "under three days"
                    } else {
                        "at least three days"
                    }
                ),
            ));
        }
        ForecastView::Unavailable(blocker) => {
            let zh = match blocker {
                ForecastBlocker::NotEnoughSamples => {
                    "样本不足，至少需要同周期近 30 分钟三个连续有效样本或七个完整日数据"
                }
                ForecastBlocker::NonPositiveConsumption => "近期没有正消耗，无法估算耗尽时间",
                ForecastBlocker::RecoveredOrRefund => "检测到回升、充值或退款，已停止沿用旧估算",
                ForecastBlocker::CrossPeriod => "重置周期已变化，已停止沿用旧周期估算",
                ForecastBlocker::Gap => "样本断档过长，已停止沿用旧估算",
                ForecastBlocker::ResetPassed => "重置时间已过，等待新样本确认",
                ForecastBlocker::MissingDays => "七个完整日中存在缺失日，无法估算日均消耗",
            };
            let en = match blocker {
                ForecastBlocker::NotEnoughSamples => {
                    "Not enough contiguous same-period samples (30 min) or complete days (7)"
                }
                ForecastBlocker::NonPositiveConsumption => {
                    "No positive consumption recently; cannot estimate exhaustion"
                }
                ForecastBlocker::RecoveredOrRefund => {
                    "Recovery, top-up or refund detected; old estimate discarded"
                }
                ForecastBlocker::CrossPeriod => {
                    "Reset period changed; old-period estimate discarded"
                }
                ForecastBlocker::Gap => "Long sample gap; old estimate discarded",
                ForecastBlocker::ResetPassed => "Reset time passed; waiting for a new sample",
                ForecastBlocker::MissingDays => "Missing complete day(s) in the last seven days",
            };
            lines.push(localized(
                language,
                &format!("无法估算：{zh}"),
                &format!("No estimate: {en}"),
            ));
        }
        ForecastView::NotApplicable => lines.push(localized(
            language,
            "无法估算：缺少可比较的同周期重置时间",
            "No estimate: no comparable period reset time",
        )),
    }
    lines
}

pub fn reason_text(language: Language, reason: &RiskReason) -> String {
    match reason {
        RiskReason::Threshold { level } => localized(
            language,
            &format!("达到{}阈值", risk_level_label(language, *level)),
            &format!("reached {} threshold", risk_level_label(language, *level)),
        ),
        RiskReason::PredictedExhaustion {
            remaining,
            eta_unix,
            reset_at_unix,
        } => localized(
            language,
            &format!(
                "按当前速率预计 {} 耗尽，早于 {} 重置（当前 {}%）",
                format_utc(*eta_unix),
                format_utc(*reset_at_unix),
                remaining.normalize()
            ),
            &format!(
                "estimated to exhaust at {}, before reset at {} (current {}%)",
                format_utc(*eta_unix),
                format_utc(*reset_at_unix),
                remaining.normalize()
            ),
        ),
        RiskReason::LowBalanceDays {
            currency,
            days_remaining,
            average_daily,
        } => localized(
            language,
            &format!(
                "七日日均消耗 {} {currency}，预计可用 {} 天，不足三天",
                average_daily.normalize(),
                days_remaining.normalize()
            ),
            &format!(
                "7-day average daily spend {} {currency}; about {} days left, under three days",
                average_daily.normalize(),
                days_remaining.normalize()
            ),
        ),
        RiskReason::AuthFailed => localized(
            language,
            "授权失效，请重新登录后刷新",
            "Authorization failed; sign in again and refresh",
        )
        .to_string(),
    }
}

pub fn risk_level_label(language: Language, level: RiskLevel) -> String {
    match level {
        RiskLevel::Normal => localized(language, "正常", "normal"),
        RiskLevel::Warning => localized(language, "警告", "warning"),
        RiskLevel::Emergency => localized(language, "紧急", "emergency"),
        RiskLevel::Exhausted => localized(language, "耗尽", "exhausted"),
    }
}

/// 面板明细中的风险与预测行（每个指标附带原始值与估算依据）。
pub fn detail_lines(language: Language, view: &AccountRiskView) -> Vec<String> {
    let mut lines = Vec::new();
    let assessment = &view.assessment;
    if assessment.auth_failed {
        lines.push(localized(
            language,
            "风险：紧急（已登录后授权失效）",
            "Risk: emergency (authorization failed after sign-in)",
        ));
    } else if assessment.trusted {
        lines.push(localized(
            language,
            &format!(
                "风险：{}（{}）",
                risk_level_label(language, assessment.level),
                if assessment.reasons.is_empty() {
                    "未触发阈值或预测".to_owned()
                } else {
                    assessment
                        .reasons
                        .iter()
                        .map(|reason| reason_text(language, reason))
                        .collect::<Vec<_>>()
                        .join("；")
                }
            ),
            &format!(
                "Risk: {} ({})",
                risk_level_label(language, assessment.level),
                if assessment.reasons.is_empty() {
                    "no threshold or prediction triggered".to_owned()
                } else {
                    assessment
                        .reasons
                        .iter()
                        .map(|reason| reason_text(language, reason))
                        .collect::<Vec<_>>()
                        .join("; ")
                }
            ),
        ));
    }
    for metric in &view.metrics {
        let label = if language.is_en() {
            &metric.label_en
        } else {
            &metric.label_zh
        };
        lines.push(localized(
            language,
            &format!(
                "{label}：原始值 {}，风险 {}",
                raw_value_text(language, &metric.value),
                risk_level_label(language, metric.risk)
            ),
            &format!(
                "{label}: raw value {}, risk {}",
                raw_value_text(language, &metric.value),
                risk_level_label(language, metric.risk)
            ),
        ));
        for reason in &metric.reasons {
            lines.push(localized(
                language,
                &format!("  原因：{}", reason_text(language, reason)),
                &format!("  Reason: {}", reason_text(language, reason)),
            ));
        }
        lines.extend(forecast_lines(language, metric));
    }
    lines
}

pub fn suppression_for(
    settings: &Settings,
    muted_until_unix: Option<i64>,
    fullscreen: bool,
    system_dnd: bool,
    local_minute: u16,
) -> Suppression {
    Suppression {
        fullscreen,
        system_dnd,
        quiet_hours_active: settings.alerts.quiet_hours.enabled
            && settings.alerts.quiet_hours.contains(local_minute),
        muted_until_unix,
    }
}

fn event_title(_language: Language, provider: Provider, alias: &str) -> String {
    let service = provider_display(provider);
    format!("AgentMochi · {service} · {alias}")
}

pub fn provider_display(provider: Provider) -> &'static str {
    match provider {
        Provider::ClaudeCode => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Cursor => "Cursor",
        Provider::GithubCopilot => "GitHub Copilot",
        Provider::Deepseek => "DeepSeek",
        Provider::Kimi => "Kimi",
        Provider::Glm => "智谱 GLM",
        Provider::Siliconflow => "SiliconFlow",
        Provider::Openrouter => "OpenRouter（平台）",
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn event_body(
    language: Language,
    event: &AlertEvent,
    view: &AccountRiskView,
    alias: &str,
) -> String {
    let title = localized(
        language,
        &format!("账号：{alias}（{}）", provider_display(view.provider)),
        &format!("Account: {alias} ({})", provider_display(view.provider)),
    );
    match event.kind {
        EventKind::Recovered => {
            let mut text = localized(
                language,
                &format!("{title} 新的有效读数已恢复正常。"),
                &format!("{title} recovered to normal with a new valid reading."),
            );
            if let Some(metric) = view
                .assessment
                .primary_index
                .and_then(|index| view.metrics.get(index))
            {
                text.push_str(&localized(
                    language,
                    &format!(
                        "当前 {}：{}",
                        metric.label(language),
                        raw_value_text(language, &metric.value)
                    ),
                    &format!(
                        " Current {}: {}",
                        metric.label(language),
                        raw_value_text(language, &metric.value)
                    ),
                ));
            }
            truncate_chars(&text, 250)
        }
        EventKind::Error => {
            let zh = if matches!(
                view.assessment.reasons.first(),
                Some(RiskReason::AuthFailed)
            ) || view.assessment.auth_failed
            {
                format!("{title} 授权失效，请重新登录后刷新。")
            } else {
                format!("{title} 查询或授权异常，旧读数不参与告警；请稍后重试。")
            };
            let en = if view.assessment.auth_failed {
                format!("{title} authorization failed; sign in again and refresh.")
            } else {
                format!("{title} query/authorization error; stale reading is not used for alerts.")
            };
            truncate_chars(&localized(language, &zh, &en), 250)
        }
        EventKind::Sleepy | EventKind::Wilted | EventKind::Panic => {
            let prefix = match event.kind {
                EventKind::Sleepy => localized(language, "困倦提醒", "Sleepy warning"),
                EventKind::Wilted => localized(language, "额度告急", "Quota critical"),
                EventKind::Panic => localized(language, "预测慌张", "Prediction panic"),
                _ => String::new(),
            };
            let mut parts = vec![format!("{title} · {prefix}")];
            if let Some(metric) = view
                .assessment
                .primary_index
                .and_then(|index| view.metrics.get(index))
            {
                parts.push(format!(
                    "{}：{}",
                    metric.label(language),
                    raw_value_text(language, &metric.value)
                ));
                if let Some(reset) = metric.reset_at_unix {
                    parts.push(localized(
                        language,
                        &format!("重置 {}", format_utc(reset)),
                        &format!("reset {}", format_utc(reset)),
                    ));
                }
                if let ForecastView::Quota(estimate) = &metric.forecast {
                    parts.push(localized(
                        language,
                        &format!(
                            "按近 30 分钟 {} 样本 {}%→{}%，预计 {} 耗尽{}",
                            estimate.sample_count,
                            estimate.first_remaining.normalize(),
                            estimate.last_remaining.normalize(),
                            format_utc(estimate.eta_unix),
                            if estimate.exhausts_before_reset {
                                "（早于重置）"
                            } else {
                                ""
                            }
                        ),
                        &format!(
                            "{} samples in 30 min {}%->{}%, est. exhaustion {}{}",
                            estimate.sample_count,
                            estimate.first_remaining.normalize(),
                            estimate.last_remaining.normalize(),
                            format_utc(estimate.eta_unix),
                            if estimate.exhausts_before_reset {
                                " (before reset)"
                            } else {
                                ""
                            }
                        ),
                    ));
                } else if let ForecastView::Balance(estimate) = &metric.forecast {
                    parts.push(localized(
                        language,
                        &format!(
                            "七日均耗 {}，预计可用 {} 天",
                            estimate.average_daily.normalize(),
                            estimate.days_remaining.normalize()
                        ),
                        &format!(
                            "7-day avg {}, about {} days left",
                            estimate.average_daily.normalize(),
                            estimate.days_remaining.normalize()
                        ),
                    ));
                } else if matches!(
                    metric.forecast,
                    ForecastView::Unavailable(ForecastBlocker::RecoveredOrRefund)
                ) {
                    parts.push(localized(
                        language,
                        "近期有回升/充值，旧预测已停止",
                        "recovery/top-up detected; old estimate stopped",
                    ));
                }
            }
            truncate_chars(&parts.join(" · "), 250)
        }
    }
}

pub fn ui_event_for(
    event: &AlertEvent,
    view: &AccountRiskView,
    alias: &str,
    language: Language,
) -> UiEvent {
    UiEvent {
        account_id: event.account_id,
        provider: event.provider,
        kind: event.kind,
        title: truncate_chars(&event_title(language, event.provider, alias), 62),
        body: event_body(language, event, view, alias),
        language,
    }
}

/// 处理一次账号刷新后的风险与告警；`emit` 为真时把可展示事件返回给托盘 UI。
#[allow(clippy::too_many_arguments)]
pub(crate) fn observe_account_alerts_with(
    root: &std::path::Path,
    local: &LocalAccount,
    view: &AccountRiskView,
    settings: &Settings,
    now_unix: i64,
    emit: bool,
    fullscreen: bool,
    system_dnd: bool,
) -> Vec<UiEvent> {
    let assessment = &view.assessment;
    let primary = assessment
        .primary_index
        .and_then(|index| view.metrics.get(index));
    let (valid, error) = match (&local.data, local.observation.state) {
        // 新快照或 Claude 样本处于新鲜有效状态：交给状态机比较级别变化。
        (_, DataState::Ok) => match primary {
            Some(primary) => {
                // DeepSeek 耗尽是整个账号的状态。币种顺序或零额项数量变化不应重复提醒。
                // 未耗尽时仍按各币种独立判断阈值和冷却时间。
                let (metric, period) = if local.account.provider == Provider::Deepseek
                    && assessment.level == RiskLevel::Exhausted
                {
                    ("balance:all", "balance:all")
                } else {
                    (primary.metric_key.as_str(), primary.period_key.as_str())
                };
                (
                    Some(ValidObservation {
                        metric_key: metric.to_owned(),
                        period_key: period.to_owned(),
                        level: assessment.level,
                        predicted_panic: assessment.predicted_panic,
                    }),
                    None,
                )
            }
            // 窗口已过重置时间且尚无新样本：暂停旧预测，等待新数据，不报错也不恢复。
            None => return Vec::new(),
        },
        // 快照明确授权失效/查询失败：单独记录错误事件。
        (LocalData::Snapshot(_), DataState::AuthFailed) => {
            (None, Some(ObservationError::AuthFailed))
        }
        (LocalData::Snapshot(snapshot), _) if snapshot.status == cache::SnapshotStatus::Error => {
            (None, Some(ObservationError::Error))
        }
        // 快照需要授权但尚无成功基线：按缺少有效数据等待，首次建立的失败不弹窗。
        (LocalData::Snapshot(snapshot), DataState::Unknown)
            if snapshot.status == cache::SnapshotStatus::NeedsAuth =>
        {
            (None, Some(ObservationError::AuthFailed))
        }
        // 过期旧值、被动的 Claude 样本过期/重置等待、尚未取得数据：不产生通知事件，
        // 保留上次有效状态，等待新的有效读数。
        _ => return Vec::new(),
    };
    let store = AlertStore::new(root);
    // 即使两个渠道都关闭也要消耗状态变化，重新打开时不补发。
    let emit = emit && (settings.alerts.toast_enabled || settings.alerts.character_enabled);
    let suppression = if emit {
        // 账号静音由 AlertStore 在同一把写锁下检查。
        suppression_for(
            settings,
            None,
            fullscreen,
            system_dnd,
            local_minute_of_day(),
        )
    } else {
        Suppression::default()
    };
    let policy = AlertPolicy {
        now_unix,
        cooldown_seconds: i64::from(settings.alerts.cooldown_minutes).saturating_mul(60),
        suppression,
    };
    let observation = AlertObservation {
        provider: local.account.provider,
        account_id: local.account.id,
        sampled_unix: local.observation.last_success_unix.unwrap_or(now_unix),
        valid,
        error,
    };
    let Ok(update) = store.observe(&observation, &policy) else {
        return Vec::new();
    };
    if !emit {
        return Vec::new();
    }
    update
        .events
        .iter()
        .map(|event| {
            let mut ui = ui_event_for(event, view, &local.account.alias, settings.language);
            if settings.privacy {
                ui.redact(provider_display(ui.provider), settings.language);
            }
            ui
        })
        .collect()
}

/// 刷新后按账号重新读取本地状态并处理告警；后台线程与托盘动作共用。
pub fn process_account_alert(
    root: &std::path::Path,
    account: &Account,
    emit: bool,
) -> Vec<UiEvent> {
    let (fullscreen, system_dnd) = if emit {
        (
            agentmochi_windows::desktop_fullscreen(),
            agentmochi_windows::desktop_dnd(),
        )
    } else {
        (false, false)
    };
    process_account_alert_with(root, account, emit, fullscreen, system_dnd)
}

/// 可注入桌面抑制状态的入口（测试与托盘共用同一逻辑）。
pub fn process_account_alert_with(
    root: &std::path::Path,
    account: &Account,
    emit: bool,
    fullscreen: bool,
    system_dnd: bool,
) -> Vec<UiEvent> {
    process_account_alert_at(
        root,
        account,
        crate::quota::now_unix(),
        emit,
        fullscreen,
        system_dnd,
    )
}

/// 以注入时间处理刷新后的告警，供手动刷新回放与测试使用。
pub fn process_account_alert_at(
    root: &std::path::Path,
    account: &Account,
    now: i64,
    emit: bool,
    fullscreen: bool,
    system_dnd: bool,
) -> Vec<UiEvent> {
    let store = ConfigStore::new(root);
    let Ok(config) = store.load() else {
        return Vec::new();
    };
    let settings = SettingsStore::new(root).load_or_default();
    let locals = local_accounts(root, &config, now);
    let Some(local) = locals.iter().find(|local| &local.account == account) else {
        return Vec::new();
    };
    let risks = assess_locals(root, &config, std::slice::from_ref(local), &settings, now);
    let Some(view) = risks.get(&account.id) else {
        return Vec::new();
    };
    observe_account_alerts_with(
        root, local, view, &settings, now, emit, fullscreen, system_dnd,
    )
}

pub fn alert_memory(root: &std::path::Path) -> AlertMemory {
    AlertStore::new(root).load_or_default()
}

pub fn mute_account(
    root: &std::path::Path,
    provider: Provider,
    account_id: u64,
    seconds: i64,
) -> bool {
    AlertStore::new(root)
        .mute(provider, account_id, crate::quota::now_unix(), seconds)
        .is_ok()
}

pub(crate) fn summary_with_risk(
    root: &std::path::Path,
    config: &Config,
    locals: &[LocalAccount],
    preferences: &agentmochi_core::summary::Preferences,
    settings: &Settings,
    now_unix: i64,
) -> (Summary, BTreeMap<u64, AccountRiskView>) {
    let risks = assess_locals(root, config, locals, settings, now_unix);
    let overrides = summary_overrides(&risks);
    let labels: BTreeMap<u64, String> = locals
        .iter()
        .map(|local| (local.account.id, local.account.alias.clone()))
        .collect();
    let active = crate::activity::update_activity(root, config, locals, preferences, now_unix);
    let input = crate::summary::summary_input_from_locals_with_active(locals, active);
    let summary = agentmochi_core::summary::summarize_with_risk_at_page_lang(
        &input,
        preferences,
        &settings.default_map(),
        &labels,
        &overrides,
        now_unix,
        None,
        settings.language,
    )
    .0;
    (summary, risks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_forecast_only_joins_matching_windows_with_reset_rounding() {
        let now = 20_000;
        let reset = now + 3_600;
        let point = |sampled, remaining: u32, end| HistoryPoint {
            sampled,
            metrics: vec![SafeMetric::Cli(CliMetric::Quota {
                limit_id: "codex".into(),
                duration_minutes: Some(300),
                reset_at_unix: Some(end),
                used_percent: None,
                remaining_percent: Some(remaining.into()),
                expired: None,
            })],
        };
        let history = [point(now - 600, 80, reset + 1), point(now - 300, 70, reset)];
        let series =
            |id, duration, anchor| quota_series_from_history(&history, id, duration, now, anchor);
        assert!(series("other", Some(300), Some(reset)).is_empty());
        assert!(series("codex", Some(10_080), Some(reset)).is_empty());
        assert!(series("codex", None, Some(reset)).is_empty());
        let forecast = |anchor| {
            let mut points = series("codex", Some(300), anchor);
            upsert_quota(&mut points, now, 60.into(), anchor.unwrap_or(reset));
            forecast_quota(&points, now, 600)
        };
        assert!(
            matches!(forecast(Some(reset)), QuotaForecast::Estimate(e) if e.exhausts_before_reset)
        );
        // 不向更远的重置时刻扩散，也不改变使用严格周期的其他服务。
        for anchor in [Some(reset - 1), None] {
            assert_eq!(
                forecast(anchor),
                QuotaForecast::Unavailable(ForecastBlocker::CrossPeriod)
            );
        }
    }
}
