//! 托盘面板：同一批本地读取生成摘要与明细，并提供单次刷新确认文案。
//!
//! 只读取本地配置、缓存快照与 Claude 本地样本，不联网、不读取凭据。
//! 明细只含固定标签与脱敏数值，不包含别名、密钥、原始正文或上游错误文本；
//! 每行保留完整账号用于执行前复核。

use agentmochi_adapters::{
    BalanceAmount, BalanceMetric, CLAUDE_FIVE_HOUR_LIMIT_ID, CLAUDE_SEVEN_DAY_LIMIT_ID,
    CreditsInfo, CreditsState, Decimal, GlmKind, GlmLimit, KeyLimitInfo, KeyLimitState,
};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
    settings::{Language, Settings, SettingsStore, localized},
    summary::{
        AccountObservation, CarouselClock, DataState, MAX_SLOTS, Preferences, Summary,
        SummaryInput, SummaryMode, URGENT_MARK, summarize, summarize_with_risk_at_page_lang,
    },
};
use agentmochi_windows::{Detail, Panel, RingStyle};
use std::path::Path;

mod hover;
use crate::risk::{self, AccountRiskView};
use crate::{
    cache,
    claude::ClaudeSample,
    query::key_plan,
    report::{CliMetric, SafeMetric},
    summary::{
        LocalAccount, LocalData, load_preferences, local_accounts,
        summary_input_from_locals_with_active,
    },
};

/// 构建面板：摘要与明细来自同一批本地读取；隐藏摘要时仍返回全部已启用账号明细。
pub fn build_panel(root: &Path, now_unix: i64, notice: &str) -> Panel {
    let settings = SettingsStore::new(root).load_or_default();
    build_panel_with_settings(root, now_unix, notice, &settings)
}

pub fn build_panel_with_settings(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
) -> Panel {
    build_panel_internal(root, now_unix, notice, settings, None, None, None).0
}

/// 指定轮播页生成面板；用于测试和可注入时间验证。
pub fn build_panel_with_settings_and_page(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    carousel_page: Option<usize>,
) -> Panel {
    build_panel_internal(root, now_unix, notice, settings, carousel_page, None, None).0
}

/// 托盘后台使用轮播时钟生成面板：悬停暂停，移开后重新计满间隔。
pub fn build_panel_with_clock(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    clock: &mut CarouselClock,
) -> Panel {
    build_panel_internal(root, now_unix, notice, settings, None, Some(clock), None).0
}

/// 仅供常驻摘要线程复用历史。轮播、到期判断、风险和面板每次重新计算。
pub(crate) fn build_panel_with_clock_and_cache(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    clock: &mut CarouselClock,
    cache: &mut risk::ForecastCache,
) -> Panel {
    build_panel_internal(
        root,
        now_unix,
        notice,
        settings,
        None,
        Some(clock),
        Some(cache),
    )
    .0
}

fn ring_style(local: &LocalAccount, settings: &Settings, now: i64) -> RingStyle {
    use agentmochi_core::summary::Value;
    if local.observation.state != DataState::Ok {
        return RingStyle::Standard;
    }
    if matches!(local.account.provider, Provider::Deepseek | Provider::Kimi)
        && local
            .observation
            .values
            .iter()
            .any(|v| matches!(v, Value::Amount { .. }))
    {
        return RingStyle::Balance;
    }
    let mut windows = Vec::new();
    match &local.data {
        LocalData::Claude(sample) => {
            for w in &sample.windows {
                if w.reset_at_unix.is_none_or(|r| r > now) {
                    windows.push((w.duration_minutes, w.remaining_percent()));
                }
            }
        }
        LocalData::Snapshot(s) if local.account.provider == Provider::Codex => {
            for m in &s.metrics {
                if let SafeMetric::Cli(CliMetric::Quota {
                    duration_minutes, ..
                }) = m
                    && let Some(Value::Percent(remaining)) = crate::summary::metric_value(m, now)
                {
                    windows.push((*duration_minutes, Some(remaining)));
                }
            }
        }
        _ => {}
    }
    split_style(&mut windows, settings)
}
fn split_style(windows: &mut [(Option<u32>, Option<Decimal>)], settings: &Settings) -> RingStyle {
    use agentmochi_core::summary::{Tone, format_percent};
    windows.sort_by_key(|w| w.0);
    let [(Some(a), Some(short)), (Some(b), Some(long))] = *windows else {
        return RingStyle::Standard;
    };
    if a == 0 || a == b {
        return RingStyle::Standard;
    }
    RingStyle::Split([short, long].map(|v| {
        let tone = if v <= Decimal::from(settings.alerts.emergency_percent) {
            Tone::Red
        } else if v <= Decimal::from(settings.alerts.warning_percent) {
            Tone::Yellow
        } else {
            Tone::Green
        };
        (format_percent(v).0, tone)
    }))
}
#[test]
fn split_is_stable_by_duration() {
    use agentmochi_core::summary::Tone;
    let settings = Settings::default();
    let mut pair = [
        (Some(10080), Some(Decimal::from(4))),
        (Some(300), Some(Decimal::from(77))),
    ];
    assert_eq!(
        split_style(&mut pair, &settings),
        RingStyle::Split([(77, Tone::Green), (4, Tone::Red)])
    );
    pair[0].0 = Some(10080);
    assert_eq!(split_style(&mut pair, &settings), RingStyle::Standard);
    assert_eq!(split_style(&mut pair[..1], &settings), RingStyle::Standard);
}

fn build_panel_internal(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    explicit_page: Option<usize>,
    clock: Option<&mut CarouselClock>,
    forecast_cache: Option<&mut risk::ForecastCache>,
) -> (Panel, usize) {
    let preferences = load_preferences(root);
    let store = ConfigStore::new(root);
    let config = store.load().ok();
    let mut locals = config
        .as_ref()
        .map(|config| local_accounts(root, config, now_unix))
        .unwrap_or_default();
    let active = config
        .as_ref()
        .map(|config| {
            crate::activity::update_activity(root, config, &locals, &preferences, now_unix)
        })
        .unwrap_or_default();
    let sprite_links = if let Some(cfg) = &config {
        crate::summary::apply_session(root, &mut locals, now_unix, cfg.refresh_seconds);
        if settings.privacy {
            Default::default()
        } else {
            crate::sprites::links::collect(root, &locals, now_unix, cfg.refresh_seconds)
        }
    } else {
        Default::default()
    };
    let risks = if let Some(config) = &config {
        risk::assess_locals_with_cache(root, config, &locals, settings, now_unix, forecast_cache)
    } else {
        if let Some(cache) = forecast_cache {
            *cache = risk::ForecastCache::default();
        }
        Default::default()
    };
    let mut ball_account = None;
    let (mut summary, pages) = if preferences.visible {
        let overrides = risk::summary_overrides(&risks);
        let labels: std::collections::BTreeMap<u64, String> = locals
            .iter()
            .map(|local| {
                (
                    local.account.id,
                    if settings.privacy {
                        format!("#{}", local.account.id)
                    } else {
                        local.account.alias.clone()
                    },
                )
            })
            .collect();
        let input = summary_input_from_locals_with_active(&locals, active);
        let (mut summary, pages, selected) = agentmochi_core::summary::summarize_for_panel(
            &input,
            &preferences,
            &settings.default_map(),
            &labels,
            &overrides,
            now_unix,
            explicit_page,
            settings.language,
        );
        ball_account = selected;
        // Keep the CLI and multi-cell progress palette separate from ring risk.
        if preferences.mode == SummaryMode::Ball
            && let Some(cell) = summary.cells.first_mut()
        {
            use agentmochi_core::{risk::RiskLevel, summary::Tone};
            if cell.tone == Tone::Gray {
                cell.percent = None;
            } else if let Some(risk) = selected.and_then(|id| overrides.get(&id)) {
                cell.tone = match risk.level {
                    RiskLevel::Normal => Tone::Green,
                    RiskLevel::Warning => Tone::Yellow,
                    RiskLevel::Emergency | RiskLevel::Exhausted => Tone::Red,
                };
            }
        }
        if explicit_page.is_none()
            && let Some(clock) = clock
        {
            if preferences.mode == SummaryMode::Carousel && pages > 1 {
                let page = clock.page(now_unix, preferences.carousel_seconds, pages);
                summary = summarize_with_risk_at_page_lang(
                    &input,
                    &preferences,
                    &settings.default_map(),
                    &labels,
                    &overrides,
                    now_unix,
                    Some(page),
                    settings.language,
                )
                .0;
            } else if preferences.mode != SummaryMode::Carousel || pages <= 1 {
                clock.reset();
            }
        }
        (summary, pages)
    } else {
        if let Some(clock) = clock {
            clock.reset();
        }
        (
            Summary {
                visible: false,
                ..Summary::default()
            },
            1,
        )
    };
    if settings.privacy {
        for cell in &mut summary.cells {
            cell.text = cell
                .percent
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "•••".into());
        }
    }
    let rows = locals
        .iter()
        .map(|local| {
            detail_for(
                local,
                now_unix,
                settings,
                &preferences,
                risks.get(&local.account.id),
            )
        })
        .collect();
    (
        Panel {
            sprite_links,
            ring_style: locals
                .iter()
                .find(|l| Some(l.account.id) == ball_account)
                .map_or(RingStyle::Standard, |l| ring_style(l, settings, now_unix)),
            ball_account,
            summary,
            preferences,
            rows,
            notice: notice.to_owned(),
            language: settings.language,
        },
        pages,
    )
}

/// 复用 core 的单账号告急判断：只看该账号自己的观测与告急标记。
pub fn is_urgent(observation: &AccountObservation) -> bool {
    let input = SummaryInput {
        accounts: vec![observation.clone()],
        active: Vec::new(),
    };
    let preferences = Preferences {
        visible: true,
        slots: MAX_SLOTS,
        pins: Vec::new(),
        urgent_first: false,
        ..Preferences::default()
    };
    summarize(&input, &preferences)
        .cells
        .first()
        .is_some_and(|cell| cell.text.starts_with(URGENT_MARK))
}

/// 单次刷新授权说明。仅 Claude 本地样本与四家 Key 服务支持；其余返回 None。
pub fn refresh_confirmation(account: &Account) -> Option<String> {
    match account.provider {
        Provider::ClaudeCode => Some(format!(
            "刷新账号 #{}：只重读本机 Claude Code 桥接的本地额度样本，不联网、不读取凭据，仅本次授权。",
            account.id
        )),
        Provider::Deepseek | Provider::Kimi | Provider::Openrouter | Provider::Glm => {
            let plan = key_plan(account.provider)?;
            Some(format!(
                "刷新账号 #{}：{}；将读取本机 DPAPI 凭据并联网查询一次，仅本次授权，不写入后台监控授权。",
                account.id, plan.notice
            ))
        }
        Provider::Codex | Provider::GithubCopilot | Provider::Cursor | Provider::Siliconflow => {
            None
        }
    }
}

fn refresh_guidance(provider: Provider, language: Language) -> String {
    match provider {
        Provider::Codex => localized(
            language,
            "可在「连接与授权」中查询 Codex 用量或管理自动监控。",
            "Open Connections to check Codex usage or manage automatic monitoring.",
        ),
        Provider::GithubCopilot => localized(
            language,
            "可在「连接与授权」中选择 copilot-runtime.exe，查询用量或管理自动监控。",
            "Open Connections to select copilot-runtime.exe, check usage or manage automatic monitoring.",
        ),
        Provider::Cursor => localized(
            language,
            "Cursor 个人套餐暂无官方公开剩余额度 API；团队 Admin API 数据不作为个人剩余。",
            "Cursor has no official public personal remaining-quota API; team Admin API data is not treated as personal remaining quota.",
        ),
        Provider::Siliconflow => localized(
            language,
            "SiliconFlow 中国站旧 /v1/user/info 已于 2026-08-14 停服，暂无可确认公开替代接口。",
            "SiliconFlow China retired /v1/user/info on 2026-08-14; no confirmed public replacement API is available.",
        ),
        _ => String::new(),
    }
}

fn detail_for(
    local: &LocalAccount,
    now_unix: i64,
    settings: &Settings,
    _preferences: &Preferences,
    risk_view: Option<&AccountRiskView>,
) -> Detail {
    let language = settings.language;
    let confirmation = refresh_confirmation(&local.account);
    let mut lines = Vec::new();
    lines.push(reading(
        language,
        "状态",
        "Status",
        deepseek_notice(local, language)
            .unwrap_or_else(|| state_label(local.observation.state, language)),
    ));
    lines.push(match local.observation.last_success_unix {
        Some(sampled) => {
            let age = format_age(now_unix.saturating_sub(sampled), language);
            if language.is_en() {
                format!("Sampled: {age} ago")
            } else {
                format!("采样：距今 {age}")
            }
        }
        None => localized(
            language,
            "采样：暂无成功记录",
            "Sampled: no successful sample yet",
        ),
    });
    let is_default = settings.default_account(local.account.provider) == Some(local.account.id);
    lines.push(reading(
        language,
        "默认摘要账号",
        "Default summary account",
        yes_no(language, is_default),
    ));
    match &local.data {
        LocalData::Claude(sample) => push_claude_lines(&mut lines, sample, now_unix, language),
        LocalData::Snapshot(snapshot) => push_snapshot_lines(
            &mut lines,
            local.account.provider,
            snapshot,
            now_unix,
            language,
        ),
        LocalData::None => {
            if confirmation.is_some() {
                if local.account.provider == Provider::ClaudeCode {
                    lines.push(
                        localized(
                            language,
                            "先配置 Claude Code 状态栏桥接，再刷新账号。",
                            "No Claude Code local sample yet; connect agentmochi claude-bridge in statusLine, then refresh",
                        ),
                    );
                } else {
                    lines.push(localized(
                        language,
                        "点击“刷新账号”并确认，即可查询本次用量。",
                        "Select Refresh and confirm to check usage once.",
                    ));
                }
            }
        }
    }
    if confirmation.is_none() {
        let guidance = refresh_guidance(local.account.provider, language);
        if !guidance.is_empty() {
            lines.push(guidance);
        }
    }
    if let Some(risk_view) = risk_view {
        lines.extend(risk::detail_lines(language, risk_view));
    }
    let urgent = risk_view
        .map(|view| view.assessment.level.is_urgent() || view.assessment.auth_failed)
        .unwrap_or_else(|| is_urgent(&local.observation));
    if settings.privacy {
        lines.truncate(1);
        lines.push(localized(
            language,
            "隐私模式已开启，已隐藏账号名称和具体读数。",
            "Privacy mode hides names and individual readings.",
        ));
    }
    Detail {
        private: settings.privacy,
        account: local.account.clone(),
        urgent,
        hover: if settings.privacy {
            Default::default()
        } else {
            hover::summary(local, risk_view, now_unix, language).into()
        },
        lines,
        confirmation: if settings.privacy { None } else { confirmation },
    }
}

fn deepseek_notice(local: &LocalAccount, language: Language) -> Option<String> {
    use crate::summary::DeepseekBalance;
    match crate::summary::deepseek_issue(local)? {
        DeepseekBalance::Unavailable => Some(localized(language, "API 不可用", "API unavailable")),
        DeepseekBalance::Pending => Some(localized(language, "余额待确认", "Balance unconfirmed")),
        _ => None,
    }
}

fn state_label(state: DataState, language: Language) -> String {
    match state {
        DataState::Ok => localized(language, "正常", "OK"),
        DataState::Stale => localized(language, "过期", "Stale"),
        DataState::AuthFailed => localized(
            language,
            "授权失效（保留上次成功读数）",
            "Authorization failed (last good reading kept)",
        ),
        DataState::Unknown => localized(language, "未知", "Unknown"),
    }
}

fn exact(value: Decimal) -> String {
    value.normalize().to_string()
}

fn money(currency: &str, amount: Decimal) -> String {
    let symbol = match currency {
        "CNY" => "¥".to_owned(),
        "USD" => "$".to_owned(),
        other if !other.is_empty() => format!("{other} "),
        _ => String::new(),
    };
    let sign = if amount < Decimal::ZERO { "-" } else { "" };
    format!("{sign}{symbol}{}", exact(amount.abs()))
}

fn format_age(seconds: i64, language: Language) -> String {
    let seconds = seconds.max(0);
    let [s, m, h, d] = if language.is_en() {
        ["s", "m", "h", "d"]
    } else {
        [" 秒", " 分", " 小时", " 天"]
    };
    let (value, unit, remainder, subunit) = match seconds {
        0..60 => return format!("{seconds}{s}"),
        60..3600 => (seconds / 60, m, seconds % 60, s),
        3600..86400 => (seconds / 3600, h, seconds / 60 % 60, m),
        _ => (seconds / 86400, d, seconds / 3600 % 24, h),
    };
    if remainder == 0 {
        format!("{value}{unit}")
    } else {
        format!("{value}{unit} {remainder}{subunit}")
    }
}

#[test]
fn localized_reset_keeps_the_second_unit_and_unknowns() {
    let mut lines = Vec::new();
    push_quota_lines(
        &mut lines,
        CLAUDE_FIVE_HOUR_LIMIT_ID,
        Some(3900),
        Some(25.into()),
        None,
        None,
        0,
        Language::EnUs,
    );
    assert_eq!(
        lines,
        [
            "5-hour window: 75% left (25% used)",
            "5-hour window resets in: 1h 5m"
        ]
    );
    assert_eq!(format_age(3900, Language::ZhCn), "1 小时 5 分");
    lines.clear();
    push_quota_lines(
        &mut lines,
        "other",
        Some(0),
        None,
        None,
        None,
        0,
        Language::EnUs,
    );
    push_credits_state_lines(
        &mut lines,
        CreditsState::Unknown,
        None,
        None,
        None,
        Language::EnUs,
    );
    assert_eq!(
        lines,
        [
            "Window: reset, awaiting a new reading",
            "Credit status: unknown"
        ]
    );
}

fn window_label(limit_id: &str, language: Language) -> &'static str {
    match (limit_id, language.is_en()) {
        (CLAUDE_FIVE_HOUR_LIMIT_ID, false) => "5 小时窗口",
        (CLAUDE_SEVEN_DAY_LIMIT_ID, false) => "7 天窗口",
        (CLAUDE_FIVE_HOUR_LIMIT_ID, true) => "5-hour window",
        (CLAUDE_SEVEN_DAY_LIMIT_ID, true) => "7-day window",
        (_, false) => "窗口",
        (_, true) => "Window",
    }
}

fn push_claude_lines(
    lines: &mut Vec<String>,
    sample: &ClaudeSample,
    now_unix: i64,
    language: Language,
) {
    if sample.windows.is_empty() {
        lines.push(localized(language, "无有效窗口", "No valid quota windows"));
        return;
    }
    for window in &sample.windows {
        push_quota_lines(
            lines,
            &window.limit_id,
            window.reset_at_unix,
            window.used_percent,
            window.remaining_percent(),
            None,
            now_unix,
            language,
        );
        if window.reset_at_unix.is_none() {
            let label = window_label(&window.limit_id, language);
            lines.push(if language.is_en() {
                format!("{label} reset time: unknown")
            } else {
                format!("{label}重置时间：未知")
            });
        }
    }
}

fn push_snapshot_lines(
    lines: &mut Vec<String>,
    provider: Provider,
    snapshot: &cache::Snapshot,
    now_unix: i64,
    language: Language,
) {
    if snapshot.metrics.is_empty() {
        lines.push(localized(language, "尚无有效指标", "No readings available"));
        return;
    }
    let mut api_usable = None;
    for metric in &snapshot.metrics {
        match metric {
            SafeMetric::Balance(BalanceMetric::Balance(amount)) => {
                if provider == Provider::Deepseek {
                    api_usable = api_usable.or(amount.usable);
                }
                push_balance_lines(lines, provider, amount, language);
            }
            SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => {
                push_key_limit_lines(lines, info, language);
            }
            SafeMetric::Balance(BalanceMetric::Credits(info)) => {
                push_credits_lines(lines, info, language);
            }
            SafeMetric::Glm(limit) => push_glm_lines(lines, limit, now_unix, language),
            SafeMetric::Copilot(limit) => push_copilot_lines(lines, limit, now_unix, language),
            SafeMetric::Cli(CliMetric::Quota {
                limit_id,
                duration_minutes,
                reset_at_unix,
                used_percent,
                remaining_percent,
                expired,
                ..
            }) => push_quota_lines(
                lines,
                match duration_minutes {
                    Some(300) => CLAUDE_FIVE_HOUR_LIMIT_ID,
                    Some(10080) => CLAUDE_SEVEN_DAY_LIMIT_ID,
                    _ => limit_id,
                },
                *reset_at_unix,
                *used_percent,
                *remaining_percent,
                *expired,
                now_unix,
                language,
            ),
            SafeMetric::Cli(CliMetric::CodexCredits {
                state,
                has_credits,
                unlimited,
                balance,
                ..
            }) => push_credits_state_lines(
                lines,
                *state,
                *has_credits,
                *unlimited,
                *balance,
                language,
            ),
        }
    }
    if let Some(usable) = api_usable {
        lines.push(reading(
            language,
            "API 可用",
            "API available",
            yes_no(language, usable),
        ));
    }
}

fn reading(language: Language, zh: &str, en: &str, value: impl std::fmt::Display) -> String {
    if language.is_en() {
        format!("{en}: {value}")
    } else {
        format!("{zh}：{value}")
    }
}

fn yes_no(language: Language, value: bool) -> &'static str {
    match (language.is_en(), value) {
        (false, true) => "是",
        (false, false) => "否",
        (true, true) => "yes",
        (true, false) => "no",
    }
}

fn push_balance_lines(
    lines: &mut Vec<String>,
    provider: Provider,
    amount: &BalanceAmount,
    language: Language,
) {
    let currency = amount.currency.code();
    let available = match amount.available {
        Some(v) => money(currency, v),
        None if provider == Provider::Deepseek => {
            format!("{currency} {}", localized(language, "未知", "unknown"))
        }
        None => localized(language, "未知", "unknown"),
    };
    let (label_zh, label_en) = if provider == Provider::Deepseek && amount.usable == Some(false) {
        ("账面余额", "Reported balance")
    } else {
        ("可用余额", "Available balance")
    };
    lines.push(reading(language, label_zh, label_en, available));
    for (value, zh, en) in [
        (amount.granted, "赠金", "Granted"),
        (amount.topped_up, "充值金", "Top-ups"),
    ] {
        if let Some(value) = value {
            if provider == Provider::Deepseek && amount.available.is_none() {
                lines.push(reading(language, zh, en, money(currency, value)));
                continue;
            }
            let amount = money(currency, value);
            lines.push(if language.is_en() {
                format!(
                    "{en}: {amount} (included in {})",
                    label_en.to_ascii_lowercase()
                )
            } else {
                format!("{zh}：{amount}（已含在{label_zh}内）")
            });
        }
    }
    if let Some(value) = amount.cash {
        lines.push(reading(
            language,
            "现金余额",
            "Cash balance",
            money(currency, value),
        ));
    }
    if let Some(value) = amount.voucher {
        lines.push(reading(
            language,
            "代金券余额",
            "Voucher balance",
            money(currency, value),
        ));
    }
}

fn push_key_limit_lines(lines: &mut Vec<String>, info: &KeyLimitInfo, language: Language) {
    let currency = info.currency.code();
    let limit = match (info.limit_state, info.limit) {
        (KeyLimitState::Unlimited, _) => localized(language, "未设上限", "unlimited"),
        (KeyLimitState::Limited, Some(v)) => money(currency, v),
        _ => localized(language, "未知", "unknown"),
    };
    lines.push(reading(language, "Key 限额", "Key limit", limit));
    if let Some(v) = info.remaining {
        lines.push(reading(
            language,
            "Key 剩余",
            "Key remaining",
            money(currency, v),
        ));
    }
    if let Some(v) = info.used {
        lines.push(reading(
            language,
            "Key 已用",
            "Key used",
            money(currency, v),
        ));
    }
    if let Some(reset) = &info.reset {
        lines.push(reading(language, "Key 重置周期", "Key reset period", reset));
    }
}

fn push_credits_lines(lines: &mut Vec<String>, info: &CreditsInfo, language: Language) {
    let currency = info.currency.code();
    let start = lines.len();
    for (value, zh, en) in [
        (info.total, "账户总额", "Account total"),
        (info.used, "账户已用", "Account used"),
        (info.remaining, "账户剩余", "Account remaining"),
    ] {
        if let Some(value) = value {
            lines.push(reading(language, zh, en, money(currency, value)));
        }
    }
    if lines.len() == start {
        lines.push(localized(
            language,
            "账户额度：未知",
            "Account quota: unknown",
        ));
    }
}

fn push_glm_lines(lines: &mut Vec<String>, limit: &GlmLimit, now_unix: i64, language: Language) {
    let (zh, en) = match limit.kind {
        GlmKind::TokensLimit => ("Tokens 限额", "Token limit"),
        GlmKind::TimeLimit => ("时间限额", "Time limit"),
    };
    if let Some(percentage) = limit.percentage {
        let raw = exact(percentage);
        lines.push(if language.is_en() {
            format!("{en} raw percentage: {raw}% (provider value, direction unverified, remaining quota unknown)")
        } else {
            format!("{zh}原始百分比：{raw}%（服务原始值，方向未实测，不推算剩余）")
        });
    }
    let field = |a: &str, b: &str, value: String| {
        if language.is_en() {
            format!("{en} {b}: {value}")
        } else {
            format!("{zh}{a}：{value}")
        }
    };
    if let Some(current) = limit.current_value {
        lines.push(field("当前值", "current value", current.to_string()));
    }
    if let Some(total) = limit.total {
        lines.push(field(
            "工具调用总次数",
            "total tool calls",
            total.to_string(),
        ));
    }
    if let Some(unit) = limit.unit {
        lines.push(field("单位", "unit", unit.to_string()));
    }
    if let Some(number) = limit.number {
        lines.push(field("周期数", "period count", number.to_string()));
    }
    if let Some(reset) = limit.reset_at_unix {
        if reset > now_unix {
            lines.push(field(
                "重置倒计时",
                "resets in",
                format_age(reset - now_unix, language),
            ));
        } else {
            lines.push(field(
                "重置",
                "reset",
                localized(language, "已到期", "passed"),
            ));
        }
    }
}

fn push_copilot_lines(
    lines: &mut Vec<String>,
    limit: &agentmochi_adapters::CopilotQuotaLimit,
    now_unix: i64,
    language: Language,
) {
    lines.push(localized(
        language,
        &format!("Copilot 权益：{}", limit.quota_type),
        &format!("Copilot entitlement: {}", limit.quota_type),
    ));
    if limit.unlimited {
        lines.push(localized(
            language,
            "权益：无限量（entitlementRequests = -1）",
            "Entitlement: unlimited (entitlementRequests = -1)",
        ));
    } else {
        match (limit.used_requests, limit.entitlement_requests) {
            (Some(used), Some(entitlement)) => lines.push(localized(
                language,
                &format!("已用请求：{used} / 权益 {entitlement}"),
                &format!("Used requests: {used} / entitlement {entitlement}"),
            )),
            (Some(used), None) => lines.push(localized(
                language,
                &format!("已用请求：{used}（权益未知）"),
                &format!("Used requests: {used} (entitlement unknown)"),
            )),
            (None, Some(entitlement)) => lines.push(localized(
                language,
                &format!("权益请求数：{entitlement}（已用未知）"),
                &format!("Entitlement requests: {entitlement} (used unknown)"),
            )),
            (None, None) => lines.push(localized(
                language,
                "权益与已用请求：未知",
                "Entitlement and used requests: unknown",
            )),
        }
    }
    match limit.remaining_percentage {
        Some(remaining) => lines.push(localized(
            language,
            &format!("剩余：{}%", exact(remaining)),
            &format!("Remaining: {}%", exact(remaining)),
        )),
        None => lines.push(localized(language, "剩余：未知", "Remaining: unknown")),
    }
    match limit.reset_at_unix {
        Some(reset) if reset > now_unix => lines.push(localized(
            language,
            &format!("重置倒计时：{}", format_age(reset - now_unix, language)),
            &format!("Resets in: {}", format_age(reset - now_unix, language)),
        )),
        Some(_) => lines.push(localized(
            language,
            "重置时间：已到期",
            "Reset time: passed",
        )),
        None => lines.push(localized(language, "重置时间：未知", "Reset time: unknown")),
    }
}

#[allow(clippy::too_many_arguments)]
fn push_quota_lines(
    lines: &mut Vec<String>,
    limit_id: &str,
    reset_at_unix: Option<i64>,
    used_percent: Option<Decimal>,
    remaining_percent: Option<Decimal>,
    expired: Option<bool>,
    now_unix: i64,
    language: Language,
) {
    let label = window_label(limit_id, language);
    let reset_passed = reset_at_unix.is_some_and(|reset| reset <= now_unix);
    let en = language.is_en();
    if expired == Some(true) || reset_passed {
        lines.push(if en {
            format!("{label}: reset, awaiting a new reading")
        } else {
            format!("{label}：已重置，等待新样本")
        });
    } else {
        let remaining = remaining_percent.or_else(|| {
            used_percent
                .filter(|v| (Decimal::ZERO..=Decimal::ONE_HUNDRED).contains(v))
                .map(|used| Decimal::ONE_HUNDRED - used)
        });
        match remaining {
            Some(remaining) => {
                let remaining = exact(remaining);
                let used = used_percent
                    .map(|v| format!("{}%", exact(v)))
                    .unwrap_or_else(|| localized(language, "未知", "unknown"));
                lines.push(if en {
                    format!("{label}: {remaining}% left ({used} used)")
                } else {
                    format!("{label}：剩余 {remaining}%（已用 {used}）")
                });
            }
            None => lines.push(reading(
                language,
                label,
                label,
                localized(language, "未知", "unknown"),
            )),
        }
    }
    if let Some(reset) = reset_at_unix
        && reset > now_unix
    {
        let time = format_age(reset - now_unix, language);
        lines.push(if en {
            format!("{label} resets in: {time}")
        } else {
            format!("{label}重置倒计时：{time}")
        });
    }
}

fn push_credits_state_lines(
    lines: &mut Vec<String>,
    state: CreditsState,
    has_credits: Option<bool>,
    unlimited: Option<bool>,
    balance: Option<Decimal>,
    language: Language,
) {
    let (zh, en) = match state {
        CreditsState::Missing => ("缺失", "missing"),
        CreditsState::Unlimited => ("无限量", "unlimited"),
        CreditsState::Zero => ("零", "zero"),
        CreditsState::Available => ("可用", "available"),
        CreditsState::Unknown => ("未知", "unknown"),
    };
    lines.push(reading(
        language,
        "积分状态",
        "Credit status",
        if language.is_en() { en } else { zh },
    ));
    if let Some(value) = unlimited {
        lines.push(reading(
            language,
            "无限量标记",
            "Unlimited credits",
            yes_no(language, value),
        ));
    }
    if let Some(value) = has_credits {
        lines.push(reading(
            language,
            "有积分标记",
            "Has credits",
            yes_no(language, value),
        ));
    }
    if let Some(value) = balance {
        lines.push(reading(
            language,
            "积分余额",
            "Credit balance",
            exact(value),
        ));
    }
}
