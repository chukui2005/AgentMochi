//! 风险预测：仅基于同一账号、指标、单位与周期的有效历史样本估算。
//!
//! 订阅取近 30 分钟至少三个连续有效样本，按首末剩余差计算正消耗速率；只有预计
//! 耗尽时刻严格早于仍在未来的重置时间才标记“提前耗尽”。余额取七个完整日的有效
//! 日均消耗，预计可用不足三天时警告。回升、跨周期、长断档或充值/退款导致无法
//! 还原时返回明确阻塞原因，不沿用旧估算。

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

pub const QUOTA_WINDOW_SECONDS: i64 = 30 * 60;
pub const MIN_QUOTA_SAMPLES: usize = 3;
pub const QUOTA_SAMPLE_GAP_LIMIT_SECONDS: i64 = 10 * 60;
pub const BALANCE_DAYS: usize = 7;
pub const BALANCE_WARNING_DAYS: u32 = 3;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastBlocker {
    NotEnoughSamples,
    NonPositiveConsumption,
    RecoveredOrRefund,
    CrossPeriod,
    Gap,
    ResetPassed,
    MissingDays,
}

impl ForecastBlocker {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotEnoughSamples => "not_enough_samples",
            Self::NonPositiveConsumption => "non_positive_consumption",
            Self::RecoveredOrRefund => "recovered_or_refund",
            Self::CrossPeriod => "cross_period",
            Self::Gap => "gap",
            Self::ResetPassed => "reset_passed",
            Self::MissingDays => "missing_days",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaPoint {
    pub sampled_unix: i64,
    pub remaining_percent: Decimal,
    pub reset_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaEstimate {
    pub rate_per_minute: Decimal,
    pub eta_unix: i64,
    pub reset_at_unix: i64,
    pub first_sample_unix: i64,
    pub last_sample_unix: i64,
    pub first_remaining: Decimal,
    pub last_remaining: Decimal,
    pub sample_count: usize,
    pub exhausts_before_reset: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuotaForecast {
    Estimate(QuotaEstimate),
    Unavailable(ForecastBlocker),
}

/// `max_gap_seconds` 由调用方结合刷新周期注入（建议 2 × refresh_seconds），
/// 以避免把长断档前后的样本拼成一条连续序列。
pub fn forecast_quota(points: &[QuotaPoint], now_unix: i64, max_gap_seconds: i64) -> QuotaForecast {
    match quota_window(points, now_unix, max_gap_seconds) {
        Err(reason) => QuotaForecast::Unavailable(reason),
        Ok(window) => forecast_from_window(&window),
    }
}

/// 逐次移出最早的样本，按窗口到期顺序返回预测。仅校验一次连续性，
/// 调用方可以在当前读数过期时停止。断档、跨周期和回升不拼接。
pub fn rolling_quota(
    points: &[QuotaPoint],
    now_unix: i64,
    max_gap_seconds: i64,
) -> impl Iterator<Item = QuotaEstimate> + '_ {
    let window = quota_window(points, now_unix, max_gap_seconds).unwrap_or_default();
    (0..window.len()).map_while(move |start| match forecast_from_window(&window[start..]) {
        QuotaForecast::Estimate(estimate) => Some(estimate),
        QuotaForecast::Unavailable(_) => None,
    })
}

fn quota_window(
    points: &[QuotaPoint],
    now_unix: i64,
    max_gap_seconds: i64,
) -> Result<Vec<&QuotaPoint>, ForecastBlocker> {
    let max_gap = max_gap_seconds.max(SECONDS_PER_MINUTE);
    let window_start = now_unix.saturating_sub(QUOTA_WINDOW_SECONDS);
    let mut window: Vec<_> = points
        .iter()
        .filter(|point| point.sampled_unix >= window_start && point.sampled_unix <= now_unix)
        .collect();
    window.sort_by_key(|point| point.sampled_unix);
    // 同秒只计一次。持久化读数在调用前按最新写入记录合并。
    window.dedup_by_key(|point| point.sampled_unix);
    if window.len() < MIN_QUOTA_SAMPLES {
        return Err(ForecastBlocker::NotEnoughSamples);
    }
    if window[window.len() - 1].reset_at_unix <= now_unix {
        return Err(ForecastBlocker::ResetPassed);
    }
    for pair in window.windows(2).rev() {
        let (point, next) = (pair[0], pair[1]);
        if point.reset_at_unix != next.reset_at_unix {
            return Err(ForecastBlocker::CrossPeriod);
        }
        if next.sampled_unix.saturating_sub(point.sampled_unix) > max_gap {
            return Err(ForecastBlocker::Gap);
        }
        if point.remaining_percent < next.remaining_percent {
            return Err(ForecastBlocker::RecoveredOrRefund);
        }
    }
    Ok(window)
}

fn forecast_from_window(run: &[&QuotaPoint]) -> QuotaForecast {
    if run.len() < MIN_QUOTA_SAMPLES {
        return QuotaForecast::Unavailable(ForecastBlocker::NotEnoughSamples);
    }
    let first = run[0];
    let last = run[run.len() - 1];
    let last_reset = last.reset_at_unix;
    let elapsed_seconds = last.sampled_unix.saturating_sub(first.sampled_unix);
    if elapsed_seconds <= 0 {
        return QuotaForecast::Unavailable(ForecastBlocker::NotEnoughSamples);
    }
    let Some(diff) = first.remaining_percent.checked_sub(last.remaining_percent) else {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    if diff <= Decimal::ZERO {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    }
    let elapsed_minutes =
        Decimal::from(elapsed_seconds).checked_div(Decimal::from(SECONDS_PER_MINUTE));
    let Some(elapsed_minutes) = elapsed_minutes else {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    if elapsed_minutes <= Decimal::ZERO {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    }
    let Some(rate) = diff.checked_div(elapsed_minutes) else {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    if rate <= Decimal::ZERO {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    }
    let remaining = last.remaining_percent.max(Decimal::ZERO);
    let Some(minutes_left) = remaining.checked_div(rate) else {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    let Some(seconds_left_dec) = minutes_left.checked_mul(Decimal::from(SECONDS_PER_MINUTE)) else {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    // 向上取整到秒，避免把“恰好重置时耗尽”误判为提前。
    let seconds_left = decimal_ceil_i64(seconds_left_dec);
    if seconds_left < 0 {
        return QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    }
    let eta_unix = last.sampled_unix.saturating_add(seconds_left);
    QuotaForecast::Estimate(QuotaEstimate {
        rate_per_minute: rate,
        eta_unix,
        reset_at_unix: last_reset,
        first_sample_unix: first.sampled_unix,
        last_sample_unix: last.sampled_unix,
        first_remaining: first.remaining_percent,
        last_remaining: last.remaining_percent,
        sample_count: run.len(),
        exhausts_before_reset: eta_unix < last_reset && eta_unix >= last.sampled_unix,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalancePoint {
    pub sampled_unix: i64,
    pub available: Decimal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceEstimate {
    pub average_daily: Decimal,
    pub current_balance: Decimal,
    pub days_remaining: Decimal,
    pub daily_consumption: Vec<Decimal>,
    pub warning_under_three_days: bool,
    pub eta_unix: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BalanceForecast {
    Estimate(BalanceEstimate),
    Unavailable(ForecastBlocker),
}

/// 七个完整 UTC 日的有效日均消耗。每日至少需要两个不同时间样本，跨日或日间
/// 出现余额回升即视为充值/退款，不沿用旧估算。
pub fn forecast_balance(points: &[BalancePoint], now_unix: i64) -> BalanceForecast {
    let today_start = now_unix.div_euclid(SECONDS_PER_DAY) * SECONDS_PER_DAY;
    let range_start = today_start.saturating_sub((BALANCE_DAYS as i64) * SECONDS_PER_DAY);
    let mut relevant: Vec<BalancePoint> = points
        .iter()
        .filter(|p| p.sampled_unix >= range_start && p.sampled_unix <= now_unix)
        .cloned()
        .collect();
    relevant.sort_by_key(|p| p.sampled_unix);
    // 连续回升：充值/退款导致无法还原。
    for pair in relevant.windows(2) {
        if pair[1].available > pair[0].available {
            return BalanceForecast::Unavailable(ForecastBlocker::RecoveredOrRefund);
        }
    }
    if let (Some(first), Some(last)) = (relevant.first(), relevant.last()) {
        if last.sampled_unix.saturating_sub(first.sampled_unix)
            < ((BALANCE_DAYS as i64) - 1) * SECONDS_PER_DAY
        {
            return BalanceForecast::Unavailable(ForecastBlocker::MissingDays);
        }
    } else {
        return BalanceForecast::Unavailable(ForecastBlocker::NotEnoughSamples);
    }
    let mut daily = Vec::with_capacity(BALANCE_DAYS);
    for day in 0..BALANCE_DAYS {
        let start = range_start + (day as i64) * SECONDS_PER_DAY;
        let end = start + SECONDS_PER_DAY;
        let mut day_points: Vec<&BalancePoint> = relevant
            .iter()
            .filter(|p| p.sampled_unix >= start && p.sampled_unix < end)
            .collect();
        day_points.sort_by_key(|p| p.sampled_unix);
        day_points.dedup_by_key(|p| p.sampled_unix);
        if day_points.len() < 2 {
            return BalanceForecast::Unavailable(ForecastBlocker::MissingDays);
        }
        let first = day_points[0];
        let last = day_points[day_points.len() - 1];
        // 同日内若出现回升，前面已按全局窗口检查过；核查边界样本的短断档。
        if last.sampled_unix.saturating_sub(first.sampled_unix) < SECONDS_PER_MINUTE {
            return BalanceForecast::Unavailable(ForecastBlocker::Gap);
        }
        let Some(consumption) = first.available.checked_sub(last.available) else {
            return BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
        };
        if consumption < Decimal::ZERO {
            return BalanceForecast::Unavailable(ForecastBlocker::RecoveredOrRefund);
        }
        daily.push(consumption);
    }
    let Some(total) = daily
        .iter()
        .try_fold(Decimal::ZERO, |acc, value| acc.checked_add(*value))
    else {
        return BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    let days = Decimal::from(BALANCE_DAYS as i64);
    let Some(average_daily) = total.checked_div(days) else {
        return BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    if average_daily <= Decimal::ZERO {
        return BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    }
    let Some(current_balance) = relevant.last().map(|p| p.available) else {
        return BalanceForecast::Unavailable(ForecastBlocker::NotEnoughSamples);
    };
    // 长断档：最近样本距现在超过两天（跨过完整一天无有效读数）。
    if now_unix.saturating_sub(relevant.last().map(|p| p.sampled_unix).unwrap_or(0))
        > 2 * SECONDS_PER_DAY
    {
        return BalanceForecast::Unavailable(ForecastBlocker::Gap);
    }
    debug_assert!(current_balance >= Decimal::ZERO || days > Decimal::ZERO);
    let Some(days_remaining) = current_balance.checked_div(average_daily) else {
        return BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption);
    };
    let warning_under_three_days = days_remaining < Decimal::from(BALANCE_WARNING_DAYS);
    let eta_unix = days_remaining
        .checked_mul(Decimal::from(SECONDS_PER_DAY))
        .map(decimal_ceil_i64)
        .filter(|seconds| *seconds >= 0)
        .map(|seconds| now_unix.saturating_add(seconds));
    BalanceForecast::Estimate(BalanceEstimate {
        average_daily,
        current_balance,
        days_remaining,
        daily_consumption: daily,
        warning_under_three_days,
        eta_unix,
    })
}

fn decimal_ceil_i64(value: Decimal) -> i64 {
    let rounded = value.ceil();
    rounded
        .to_string()
        .parse::<i64>()
        .unwrap_or(if rounded.is_sign_negative() {
            i64::MIN
        } else {
            i64::MAX
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn dec(raw: &str) -> Decimal {
        Decimal::from_str(raw).unwrap()
    }

    fn quota_points(values: &[(&str, i64)]) -> Vec<QuotaPoint> {
        values
            .iter()
            .map(|(remaining, sampled)| QuotaPoint {
                sampled_unix: *sampled,
                remaining_percent: dec(remaining),
                reset_at_unix: 1_000_000,
            })
            .collect()
    }

    #[test]
    fn rolling_windows_match_individual_forecasts_without_crossing_a_bad_run() {
        let mut points = quota_points(&[
            ("58", 1_000),
            ("55", 1_300),
            ("50", 1_600),
            ("48", 1_900),
            ("42", 2_200),
        ]);
        let estimates: Vec<_> = rolling_quota(&points, 2_800, 360).collect();
        assert_eq!(estimates.len(), 3);
        for (at, estimate) in [2_800, 2_801, 3_101].into_iter().zip(estimates) {
            assert_eq!(
                forecast_quota(&points, at, 360),
                QuotaForecast::Estimate(estimate)
            );
        }
        points[1].remaining_percent = dec("60");
        assert!(rolling_quota(&points, 2_800, 360).next().is_none());
    }

    #[test]
    fn quota_requires_three_contiguous_samples_in_thirty_minutes() {
        let points = quota_points(&[("40", 1_000), ("30", 1_300), ("20", 1_600)]);
        let now = 1_660;
        let forecast = forecast_quota(&points, now, 360);
        let QuotaForecast::Estimate(estimate) = forecast else {
            panic!("expected estimate");
        };
        assert_eq!(estimate.sample_count, 3);
        assert_eq!(estimate.rate_per_minute, dec("2"));
        assert_eq!(estimate.eta_unix, 1_600 + 10 * 60);
        assert!(estimate.exhausts_before_reset);
        // 重置恰好等于预计耗尽时不算提前耗尽（严格早于）。
        let mut reset_equal = points.clone();
        for p in &mut reset_equal {
            p.reset_at_unix = 1_600 + 10 * 60;
        }
        let QuotaForecast::Estimate(estimate) = forecast_quota(&reset_equal, now, 360) else {
            panic!("expected estimate");
        };
        assert!(!estimate.exhausts_before_reset);
        // 只有两个样本。
        assert_eq!(
            forecast_quota(&points[..2], now, 360),
            QuotaForecast::Unavailable(ForecastBlocker::NotEnoughSamples)
        );
        // 超出 30 分钟窗口。
        let old = quota_points(&[("40", 1_000), ("30", 1_300), ("20", 1_600)]);
        assert_eq!(
            forecast_quota(&old, 1_660 + 1_800, 360),
            QuotaForecast::Unavailable(ForecastBlocker::NotEnoughSamples)
        );
    }

    #[test]
    fn quota_rejects_rise_cross_period_gap_and_passed_reset() {
        let rise = quota_points(&[("40", 1_000), ("30", 1_300), ("35", 1_600)]);
        assert_eq!(
            forecast_quota(&rise, 1_660, 360),
            QuotaForecast::Unavailable(ForecastBlocker::RecoveredOrRefund)
        );
        let mut cross = quota_points(&[("40", 1_000), ("30", 1_300), ("20", 1_600)]);
        cross[0].reset_at_unix = 999_999;
        assert_eq!(
            forecast_quota(&cross, 1_660, 360),
            QuotaForecast::Unavailable(ForecastBlocker::CrossPeriod)
        );
        let gap = quota_points(&[("40", 1_000), ("30", 1_500), ("20", 1_900)]);
        assert_eq!(
            forecast_quota(&gap, 2_000, 360),
            QuotaForecast::Unavailable(ForecastBlocker::Gap)
        );
        let mut passed = quota_points(&[("40", 1_000), ("30", 1_300), ("20", 1_600)]);
        for p in &mut passed {
            p.reset_at_unix = 1_660;
        }
        assert_eq!(
            forecast_quota(&passed, 1_660, 360),
            QuotaForecast::Unavailable(ForecastBlocker::ResetPassed)
        );
        // 平坦/回升没有正消耗。
        let flat = quota_points(&[("30", 1_000), ("30", 1_300), ("30", 1_600)]);
        assert_eq!(
            forecast_quota(&flat, 1_660, 360),
            QuotaForecast::Unavailable(ForecastBlocker::NonPositiveConsumption)
        );
    }

    fn balance_points() -> Vec<BalancePoint> {
        // 7 个完整 UTC 日（相对于 now=10*86400 + 3600）：每天 2 个样本，
        // 每日消耗固定 10。
        let today = 10 * SECONDS_PER_DAY;
        let mut points = Vec::new();
        for day in 3..10i64 {
            let start = day * SECONDS_PER_DAY;
            let balance = 200 - (day - 3) * 10;
            points.push(BalancePoint {
                sampled_unix: start + 3600,
                available: Decimal::from(balance),
            });
            points.push(BalancePoint {
                sampled_unix: start + 20 * 3600,
                available: Decimal::from(balance - 10),
            });
        }
        points.push(BalancePoint {
            sampled_unix: today + 1800,
            available: Decimal::from(120),
        });
        points
    }

    #[test]
    fn balance_uses_seven_complete_days_and_warns_under_three_days() {
        let points = balance_points();
        let now = 10 * SECONDS_PER_DAY + 3600;
        let BalanceForecast::Estimate(estimate) = forecast_balance(&points, now) else {
            panic!("expected estimate");
        };
        assert_eq!(estimate.average_daily, dec("10"));
        assert_eq!(estimate.daily_consumption.len(), 7);
        assert_eq!(estimate.current_balance, dec("120"));
        assert_eq!(estimate.days_remaining, dec("12"));
        assert!(!estimate.warning_under_three_days);
        assert_eq!(estimate.eta_unix, Some(now + 12 * SECONDS_PER_DAY));

        let mut low = points;
        let last = low.last_mut().unwrap();
        last.available = dec("25");
        let BalanceForecast::Estimate(estimate) = forecast_balance(&low, now) else {
            panic!("expected estimate");
        };
        assert_eq!(estimate.days_remaining, dec("2.5"));
        assert!(estimate.warning_under_three_days);
        // 恰好三天不警告（不足三天才警告）。
        low.last_mut().unwrap().available = dec("30");
        let BalanceForecast::Estimate(estimate) = forecast_balance(&low, now) else {
            panic!("expected estimate");
        };
        assert_eq!(estimate.days_remaining, dec("3"));
        assert!(!estimate.warning_under_three_days);
    }

    #[test]
    fn balance_rejects_recharge_missing_days_and_no_consumption() {
        let now = 10 * SECONDS_PER_DAY + 3600;
        let mut recharge = balance_points();
        recharge[3].available += dec("50");
        assert_eq!(
            forecast_balance(&recharge, now),
            BalanceForecast::Unavailable(ForecastBlocker::RecoveredOrRefund)
        );
        let mut missing = balance_points();
        missing.retain(|p| {
            let day = p.sampled_unix.div_euclid(SECONDS_PER_DAY);
            day != 5
        });
        assert_eq!(
            forecast_balance(&missing, now),
            BalanceForecast::Unavailable(ForecastBlocker::MissingDays)
        );
        let mut flat = balance_points();
        for p in &mut flat {
            p.available = dec("100");
        }
        assert_eq!(
            forecast_balance(&flat, now),
            BalanceForecast::Unavailable(ForecastBlocker::NonPositiveConsumption)
        );
        let mut old = balance_points();
        for p in &mut old {
            p.sampled_unix -= 3 * SECONDS_PER_DAY;
        }
        // 跨过三天后，窗口内完整日大量缺失，同样停止估算。
        assert_eq!(
            forecast_balance(&old, now + 3 * SECONDS_PER_DAY),
            BalanceForecast::Unavailable(ForecastBlocker::MissingDays)
        );
    }
}
