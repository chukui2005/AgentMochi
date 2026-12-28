//! A hover can show at most two current readings. Reuse the same assessed
//! values as the ring, without exposing account IDs, history or diagnostics.
use super::{
    AccountRiskView, DataState, Language, LocalAccount, LocalData, Provider, exact, localized,
    money,
};
use crate::{
    cache::SnapshotStatus,
    risk::{MetricKind, MetricRiskView, risk_level_label},
};
use agentmochi_core::risk::RiskValue;
use agentmochi_windows::{HoverReading, HoverSummary};

fn period(kind: MetricKind, lang: Language) -> String {
    let en = lang.is_en();
    match kind {
        MetricKind::Quota(Some(n)) if n > 0 => {
            let (number, zh, unit) = if n.is_multiple_of(1440) {
                (n / 1440, "天", "d")
            } else if n.is_multiple_of(60) {
                (n / 60, "小时", "h")
            } else {
                (n, "分钟", "m")
            };
            if en {
                format!("{number}{unit}")
            } else {
                format!("{number} {zh}")
            }
        }
        MetricKind::Quota(_) => localized(lang, "额度", "Quota"),
        MetricKind::Balance => localized(lang, "余额", "Balance"),
        MetricKind::Key { .. } => localized(lang, "Key 剩余", "Key left"),
        MetricKind::Account => localized(lang, "账户余额", "Balance"),
        MetricKind::Credits => localized(lang, "积分", "Credits"),
        MetricKind::Premium => localized(lang, "高级请求", "Premium"),
        MetricKind::Chat => localized(lang, "对话", "Chat"),
        MetricKind::Completions => localized(lang, "代码补全", "Completions"),
        MetricKind::Requests => localized(lang, "请求", "Requests"),
    }
}

fn reset_in(seconds: i64, lang: Language) -> String {
    if seconds < 60 {
        return localized(lang, "不到 1 分钟后重置", "Resets in <1m");
    }
    // Keep the card stable between minute ticks. Never show zero minutes.
    let minutes = seconds / 60;
    if minutes < 1440 {
        return agentmochi_ui::reset_in(minutes, lang.is_en());
    }
    let duration = super::format_age(seconds, lang);
    if lang.is_en() {
        format!("Resets in {duration}")
    } else {
        format!("{duration}后重置")
    }
}

fn reading(m: &MetricRiskView, now: i64, lang: Language) -> HoverReading {
    let value = match (m.kind, &m.value) {
        (
            MetricKind::Key {
                currency,
                remaining,
            },
            _,
        ) => money(currency.code(), remaining),
        (_, RiskValue::Percent(p)) if lang.is_en() => format!("{}% left", exact(*p)),
        (_, RiskValue::Percent(p)) => format!("剩余 {}%", exact(*p)),
        (_, RiskValue::Amount { currency, amount }) => money(currency, *amount),
        (_, RiskValue::Unlimited) => localized(lang, "无限量", "Unlimited"),
        (_, RiskValue::Missing) => unreachable!("missing readings are filtered out"),
    };
    HoverReading {
        label: period(m.kind, lang),
        value,
        reset: m
            .reset_at_unix
            .map(|t| reset_in(t.saturating_sub(now), lang))
            .unwrap_or_default(),
    }
}

pub(super) fn summary(
    local: &LocalAccount,
    risk: Option<&AccountRiskView>,
    now: i64,
    lang: Language,
) -> HoverSummary {
    let notice = |zh, en| HoverSummary {
        status: localized(lang, zh, en),
        ..HoverSummary::default()
    };
    match local.observation.state {
        DataState::AuthFailed => return notice("授权失效", "Authorization expired"),
        DataState::Stale => return notice("数据已过期", "Stale data"),
        DataState::Unknown => {
            if let Some(status) = super::deepseek_notice(local, lang) {
                return HoverSummary {
                    status,
                    ..HoverSummary::default()
                };
            }
            return match &local.data {
                LocalData::Snapshot(s) if s.status == SnapshotStatus::NeedsAuth => {
                    notice("需要授权", "Authorization needed")
                }
                LocalData::Snapshot(s) if s.status == SnapshotStatus::Error => {
                    notice("读取失败", "Update failed")
                }
                LocalData::Claude(_) => notice("等待新读数", "Awaiting update"),
                _ => notice("暂无读数", "No reading yet"),
            };
        }
        DataState::Ok => {}
    }
    let Some(view) = risk else {
        return notice("暂无读数", "No reading yet");
    };
    let mut items: Vec<_> = view
        .metrics
        .iter()
        .enumerate()
        .filter(|(_, m)| m.value.is_known() && m.reset_at_unix.is_none_or(|t| t > now))
        .collect();
    if items.is_empty() {
        return if local.account.provider == Provider::Glm {
            notice("剩余比例未知", "Remaining quota unknown")
        } else if view
            .metrics
            .iter()
            .any(|m| m.reset_at_unix.is_some_and(|t| t <= now))
        {
            notice("等待新读数", "Awaiting update")
        } else {
            notice("暂无读数", "No reading yet")
        };
    }
    // Show the ring's primary reading, then the other window ahead of
    // optional credits. Order a pair by duration like the split arcs.
    items.sort_by_key(|(i, m)| {
        (
            Some(*i) != view.assessment.primary_index,
            !matches!(m.kind, MetricKind::Quota(_)),
            std::cmp::Reverse(m.risk),
        )
    });
    items.truncate(2);
    let primary = items[0].0;
    items.sort_by_key(|(_, m)| match m.kind {
        MetricKind::Quota(Some(minutes)) => minutes,
        _ => u32::MAX,
    });
    let level = view.assessment.level;
    HoverSummary {
        primary: items.iter().position(|(i, _)| *i == primary).unwrap_or(0),
        status: if level.is_urgent() {
            risk_level_label(lang, level)
        } else {
            String::new()
        },
        readings: items
            .into_iter()
            .map(|(_, m)| reading(m, now, lang))
            .collect(),
    }
}
