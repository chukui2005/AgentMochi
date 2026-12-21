//! 统一风险判定：摘要、明细、Toast 与角色共用同一份结果。
//!
//! 默认剩余 ≤20% 警告、≤5% 紧急、≤0 耗尽；金额按币种阈值，未配置时仅非正余额
//! 耗尽。预测提前耗尽为紧急（仅当严格早于未来重置），余额预计不足三天为警告。
//! 预测只使用调用方已隔离并校验过的同账号、指标、单位与周期样本。

use crate::forecast::{BalanceEstimate, ForecastBlocker, QuotaEstimate};
use crate::model::Provider;
use crate::settings::RiskThresholds;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Normal,
    Warning,
    Emergency,
    Exhausted,
}

impl RiskLevel {
    pub fn is_urgent(self) -> bool {
        self != Self::Normal
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warning => "warning",
            Self::Emergency => "emergency",
            Self::Exhausted => "exhausted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RiskValue {
    Percent(Decimal),
    Amount { currency: String, amount: Decimal },
    Unlimited,
    Missing,
}

impl RiskValue {
    pub fn is_known(&self) -> bool {
        !matches!(self, Self::Missing)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PredictionInput {
    Quota(QuotaEstimate),
    Balance(BalanceEstimate),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricRiskInput {
    /// 隔离键：账号 + 指标 + 单位 + 周期（由调用方生成，不用于跨账号比较）。
    pub metric_key: String,
    pub period_key: String,
    pub value: RiskValue,
    pub reset_at_unix: Option<i64>,
    pub prediction: Option<PredictionInput>,
    /// 无法估算时的原因，仅用于明细展示。
    pub forecast_blocker: Option<ForecastBlocker>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RiskReason {
    Threshold {
        level: RiskLevel,
    },
    PredictedExhaustion {
        remaining: Decimal,
        eta_unix: i64,
        reset_at_unix: i64,
    },
    LowBalanceDays {
        currency: String,
        days_remaining: Decimal,
        average_daily: Decimal,
    },
    AuthFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRiskInput {
    pub account_id: u64,
    pub provider: Provider,
    pub trusted: bool,
    pub auth_failed: bool,
    pub metrics: Vec<MetricRiskInput>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskAssessment {
    pub account_id: u64,
    pub provider: Provider,
    pub level: RiskLevel,
    pub trusted: bool,
    pub auth_failed: bool,
    /// 由预测提前耗尽（而非阈值）触发紧急时置位，用于“预测慌张”角色与文案。
    pub predicted_panic: bool,
    pub primary_index: Option<usize>,
    pub primary_value: RiskValue,
    pub reasons: Vec<RiskReason>,
}

impl RiskAssessment {
    pub fn normal(account_id: u64, provider: Provider, trusted: bool) -> Self {
        Self {
            account_id,
            provider,
            level: RiskLevel::Normal,
            trusted,
            auth_failed: false,
            predicted_panic: false,
            primary_index: None,
            primary_value: RiskValue::Missing,
            reasons: Vec::new(),
        }
    }
}

fn threshold_level(value: &RiskValue, thresholds: &RiskThresholds) -> RiskLevel {
    match value {
        RiskValue::Percent(remaining) => {
            if *remaining <= Decimal::ZERO {
                RiskLevel::Exhausted
            } else if *remaining <= thresholds.emergency_percent {
                RiskLevel::Emergency
            } else if *remaining <= thresholds.warning_percent {
                RiskLevel::Warning
            } else {
                RiskLevel::Normal
            }
        }
        RiskValue::Amount { currency, amount } => {
            if *amount <= Decimal::ZERO {
                return RiskLevel::Exhausted;
            }
            let Some(threshold) = thresholds.currency_thresholds.get(currency) else {
                return RiskLevel::Normal;
            };
            if *amount <= threshold.emergency {
                RiskLevel::Emergency
            } else if *amount <= threshold.warning {
                RiskLevel::Warning
            } else {
                RiskLevel::Normal
            }
        }
        RiskValue::Unlimited | RiskValue::Missing => RiskLevel::Normal,
    }
}

struct MetricRisk {
    level: RiskLevel,
    predicted_panic: bool,
    reasons: Vec<RiskReason>,
    value: RiskValue,
}

fn evaluate_metric(metric: &MetricRiskInput, thresholds: &RiskThresholds) -> MetricRisk {
    let mut level = threshold_level(&metric.value, thresholds);
    let mut predicted_panic = false;
    let mut reasons = Vec::new();
    if level != RiskLevel::Normal {
        reasons.push(RiskReason::Threshold { level });
    }
    if let Some(prediction) = &metric.prediction {
        match prediction {
            PredictionInput::Quota(estimate) => {
                if estimate.exhausts_before_reset {
                    if level < RiskLevel::Emergency {
                        level = RiskLevel::Emergency;
                        predicted_panic = true;
                    }
                    if let RiskValue::Percent(remaining) = &metric.value {
                        reasons.push(RiskReason::PredictedExhaustion {
                            remaining: *remaining,
                            eta_unix: estimate.eta_unix,
                            reset_at_unix: estimate.reset_at_unix,
                        });
                    } else {
                        reasons.push(RiskReason::PredictedExhaustion {
                            remaining: estimate.last_remaining,
                            eta_unix: estimate.eta_unix,
                            reset_at_unix: estimate.reset_at_unix,
                        });
                    }
                }
            }
            PredictionInput::Balance(estimate) => {
                if estimate.warning_under_three_days {
                    if level < RiskLevel::Warning {
                        level = RiskLevel::Warning;
                    }
                    if let RiskValue::Amount { currency, .. } = &metric.value {
                        reasons.push(RiskReason::LowBalanceDays {
                            currency: currency.clone(),
                            days_remaining: estimate.days_remaining,
                            average_daily: estimate.average_daily,
                        });
                    }
                }
            }
        }
    }
    MetricRisk {
        level,
        predicted_panic,
        reasons,
        value: metric.value.clone(),
    }
}

fn metric_severity_score(value: &RiskValue) -> (u8, Decimal) {
    match value {
        RiskValue::Percent(remaining) => (0, *remaining),
        RiskValue::Amount { amount, .. } => (1, *amount),
        RiskValue::Unlimited => (2, Decimal::ZERO),
        RiskValue::Missing => (3, Decimal::MAX),
    }
}

fn more_severe(a: &RiskValue, b: &RiskValue) -> bool {
    match (a, b) {
        (RiskValue::Percent(x), RiskValue::Percent(y)) => x < y,
        (
            RiskValue::Amount {
                currency: ca,
                amount: x,
            },
            RiskValue::Amount {
                currency: cb,
                amount: y,
            },
        ) => {
            // 不同币种不比较金额；同级时保留原有稳定顺序。
            ca == cb && x < y
        }
        (RiskValue::Percent(_), RiskValue::Amount { .. }) => true,
        (RiskValue::Amount { .. }, RiskValue::Percent(_)) => false,
        (RiskValue::Unlimited, RiskValue::Missing) => true,
        (RiskValue::Missing, RiskValue::Unlimited) => false,
        (RiskValue::Percent(_) | RiskValue::Amount { .. }, _) => true,
        _ => false,
    }
}

/// 取每个账号最严重的有效指标；不同币种之间不比较金额严重度，只比较级别。
pub fn assess_account(input: &AccountRiskInput, thresholds: &RiskThresholds) -> RiskAssessment {
    if input.auth_failed {
        return RiskAssessment {
            account_id: input.account_id,
            provider: input.provider,
            level: RiskLevel::Emergency,
            trusted: input.trusted,
            auth_failed: true,
            predicted_panic: false,
            primary_index: None,
            primary_value: RiskValue::Missing,
            reasons: vec![RiskReason::AuthFailed],
        };
    }
    if !input.trusted {
        return RiskAssessment::normal(input.account_id, input.provider, false);
    }
    let mut best: Option<(usize, MetricRisk)> = None;
    for (index, metric) in input.metrics.iter().enumerate() {
        if !metric.value.is_known() {
            continue;
        }
        let evaluated = evaluate_metric(metric, thresholds);
        let replace = match &best {
            None => true,
            Some((_, current)) => {
                if evaluated.level != current.level {
                    evaluated.level > current.level
                } else if evaluated.predicted_panic != current.predicted_panic {
                    !evaluated.predicted_panic
                } else {
                    let a = metric_severity_score(&evaluated.value);
                    let b = metric_severity_score(&current.value);
                    if a.0 == b.0 {
                        more_severe(&evaluated.value, &current.value)
                    } else {
                        a.0 < b.0
                    }
                }
            }
        };
        if replace {
            best = Some((index, evaluated));
        }
    }
    let Some((primary_index, primary)) = best else {
        return RiskAssessment::normal(input.account_id, input.provider, true);
    };
    RiskAssessment {
        account_id: input.account_id,
        provider: input.provider,
        level: primary.level,
        trusted: true,
        auth_failed: false,
        predicted_panic: primary.predicted_panic,
        primary_index: Some(primary_index),
        primary_value: primary.value,
        reasons: primary.reasons,
    }
}

pub fn assess_accounts(
    inputs: &[AccountRiskInput],
    thresholds: &RiskThresholds,
) -> BTreeMap<u64, RiskAssessment> {
    inputs
        .iter()
        .map(|input| (input.account_id, assess_account(input, thresholds)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forecast::QuotaForecast;
    use crate::settings::{CurrencyThreshold, Settings};

    fn thresholds() -> RiskThresholds {
        RiskThresholds::from_settings(&Settings::default())
    }

    fn metric(value: RiskValue) -> MetricRiskInput {
        MetricRiskInput {
            metric_key: "k".into(),
            period_key: "p".into(),
            value,
            reset_at_unix: None,
            prediction: None,
            forecast_blocker: None,
        }
    }

    fn account(values: Vec<RiskValue>) -> AccountRiskInput {
        AccountRiskInput {
            account_id: 1,
            provider: Provider::ClaudeCode,
            trusted: true,
            auth_failed: false,
            metrics: values.into_iter().map(metric).collect(),
        }
    }

    #[test]
    fn threshold_boundaries_and_custom_thresholds() {
        let t = thresholds();
        let cases = [
            ("21", RiskLevel::Normal),
            ("20", RiskLevel::Warning),
            ("5", RiskLevel::Emergency),
            ("0", RiskLevel::Exhausted),
            ("-1", RiskLevel::Exhausted),
        ];
        for (raw, expected) in cases {
            let remaining: Decimal = raw.parse().unwrap();
            let result = assess_account(&account(vec![RiskValue::Percent(remaining)]), &t);
            assert_eq!(result.level, expected, "{raw}");
        }
        let mut settings = Settings::default();
        settings.alerts.warning_percent = 30;
        settings.alerts.emergency_percent = 10;
        let custom = RiskThresholds::from_settings(&settings);
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Percent("25".parse().unwrap())]),
                &custom
            )
            .level,
            RiskLevel::Warning
        );
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Percent("8".parse().unwrap())]),
                &custom
            )
            .level,
            RiskLevel::Emergency
        );
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Percent("35".parse().unwrap())]),
                &custom
            )
            .level,
            RiskLevel::Normal
        );
    }

    #[test]
    fn currency_thresholds_are_per_currency_and_unconfigured_only_non_positive() {
        let mut settings = Settings::default();
        settings.alerts.currency_thresholds.insert(
            "CNY".into(),
            CurrencyThreshold {
                warning: Decimal::from(5),
                emergency: Decimal::from(1),
            },
        );
        let t = RiskThresholds::from_settings(&settings);
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Amount {
                    currency: "CNY".into(),
                    amount: Decimal::from(4)
                }]),
                &t
            )
            .level,
            RiskLevel::Warning
        );
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Amount {
                    currency: "CNY".into(),
                    amount: Decimal::from(1)
                }]),
                &t
            )
            .level,
            RiskLevel::Emergency
        );
        // USD 未配置：正余额不告警，非正仅耗尽。
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Amount {
                    currency: "USD".into(),
                    amount: Decimal::from(0)
                }]),
                &t
            )
            .level,
            RiskLevel::Exhausted
        );
        assert_eq!(
            assess_account(
                &account(vec![RiskValue::Amount {
                    currency: "USD".into(),
                    amount: Decimal::from(1)
                }]),
                &t
            )
            .level,
            RiskLevel::Normal
        );
        assert_eq!(
            assess_account(&account(vec![RiskValue::Unlimited]), &t).level,
            RiskLevel::Normal
        );
    }

    #[test]
    fn prediction_only_escalates_when_estimate_says_before_reset() {
        let t = thresholds();
        let quota = |exhausts_before_reset: bool| {
            let QuotaForecast::Estimate(mut estimate) = crate::forecast::forecast_quota(
                &[
                    crate::forecast::QuotaPoint {
                        sampled_unix: 0,
                        remaining_percent: Decimal::from(60),
                        reset_at_unix: 1000,
                    },
                    crate::forecast::QuotaPoint {
                        sampled_unix: 300,
                        remaining_percent: Decimal::from(50),
                        reset_at_unix: 1000,
                    },
                    crate::forecast::QuotaPoint {
                        sampled_unix: 600,
                        remaining_percent: Decimal::from(40),
                        reset_at_unix: 1000,
                    },
                ],
                700,
                600,
            ) else {
                panic!("expected estimate");
            };
            estimate.exhausts_before_reset = exhausts_before_reset;
            PredictionInput::Quota(estimate)
        };
        let input = |prediction| AccountRiskInput {
            account_id: 1,
            provider: Provider::ClaudeCode,
            trusted: true,
            auth_failed: false,
            metrics: vec![MetricRiskInput {
                metric_key: "claude:five_hour".into(),
                period_key: "reset:1000".into(),
                value: RiskValue::Percent(Decimal::from(60)),
                reset_at_unix: Some(1000),
                prediction: Some(prediction),
                forecast_blocker: None,
            }],
        };
        let early = assess_account(&input(quota(true)), &t);
        assert_eq!(early.level, RiskLevel::Emergency);
        assert!(early.predicted_panic);
        assert!(matches!(
            early.reasons.first(),
            Some(RiskReason::PredictedExhaustion { .. })
        ));
        let safe = assess_account(&input(quota(false)), &t);
        assert_eq!(safe.level, RiskLevel::Normal);
        assert!(!safe.predicted_panic);
        // 已有紧急阈值时预测不覆盖为“预测慌张”，仍按阈值紧急/耗尽。
        let mut low = input(quota(true));
        low.metrics[0].value = RiskValue::Percent(Decimal::from(4));
        let mut mixed = input(quota(true));
        let mut actual = low.metrics[0].clone();
        actual.metric_key = "claude:weekly".into();
        mixed.metrics.push(actual);
        for expected in [1, 0] {
            let assessment = assess_account(&mixed, &t);
            assert_eq!(assessment.primary_index, Some(expected));
            assert!(!assessment.predicted_panic);
            mixed.metrics.reverse();
        }
        let low = assess_account(&low, &t);
        assert_eq!(low.level, RiskLevel::Emergency);
        assert!(!low.predicted_panic);
        // 极低值保持耗尽，不因预测降级。
        let mut zero = input(quota(true));
        zero.metrics[0].value = RiskValue::Percent(Decimal::ZERO);
        assert_eq!(assess_account(&zero, &t).level, RiskLevel::Exhausted);
    }

    #[test]
    fn auth_failure_is_emergency_and_untrusted_has_no_threshold_alert() {
        let t = thresholds();
        let mut auth = account(vec![RiskValue::Percent(Decimal::from(80))]);
        auth.auth_failed = true;
        let result = assess_account(&auth, &t);
        assert_eq!(result.level, RiskLevel::Emergency);
        assert!(result.auth_failed);
        assert!(matches!(
            result.reasons.as_slice(),
            [RiskReason::AuthFailed]
        ));
        let mut stale = account(vec![RiskValue::Percent(Decimal::from(1))]);
        stale.trusted = false;
        let result = assess_account(&stale, &t);
        assert_eq!(result.level, RiskLevel::Normal);
        assert!(!result.trusted);
    }

    #[test]
    fn worst_metric_wins_and_ties_prefer_lower_raw_value() {
        let t = thresholds();
        let input = AccountRiskInput {
            account_id: 1,
            provider: Provider::ClaudeCode,
            trusted: true,
            auth_failed: false,
            metrics: vec![
                metric(RiskValue::Percent(Decimal::from(15))),
                metric(RiskValue::Percent(Decimal::from(4))),
                metric(RiskValue::Percent(Decimal::from(60))),
            ],
        };
        let result = assess_account(&input, &t);
        assert_eq!(result.level, RiskLevel::Emergency);
        assert_eq!(result.primary_index, Some(1));
        assert_eq!(result.primary_value, RiskValue::Percent(Decimal::from(4)));
    }

    #[test]
    fn different_currencies_never_compare_amounts() {
        let t = thresholds();
        let input = AccountRiskInput {
            account_id: 1,
            provider: Provider::Deepseek,
            trusted: true,
            auth_failed: false,
            metrics: vec![
                metric(RiskValue::Amount {
                    currency: "USD".into(),
                    amount: Decimal::from(100),
                }),
                metric(RiskValue::Amount {
                    currency: "CNY".into(),
                    amount: Decimal::from(500),
                }),
            ],
        };
        let result = assess_account(&input, &t);
        // 两者都为正常（未配置币种阈值），不能因为 100 < 500 就把 USD 当成更严重。
        assert_eq!(result.primary_index, Some(0));
        assert_eq!(result.level, RiskLevel::Normal);
        // 同一币种内才按原始金额比较。
        let same = AccountRiskInput {
            account_id: 1,
            provider: Provider::Deepseek,
            trusted: true,
            auth_failed: false,
            metrics: vec![
                metric(RiskValue::Amount {
                    currency: "CNY".into(),
                    amount: Decimal::from(50),
                }),
                metric(RiskValue::Amount {
                    currency: "CNY".into(),
                    amount: Decimal::from(5),
                }),
            ],
        };
        assert_eq!(assess_account(&same, &t).primary_index, Some(1));
    }
}
