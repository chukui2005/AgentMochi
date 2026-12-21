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
use agentmochi_windows::{Detail, Panel};
use std::path::Path;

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
    build_panel_internal(root, now_unix, notice, settings, None, None).0
}

/// 指定轮播页生成面板；用于测试和可注入时间验证。
pub fn build_panel_with_settings_and_page(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    carousel_page: Option<usize>,
) -> Panel {
    build_panel_internal(root, now_unix, notice, settings, carousel_page, None).0
}

/// 托盘后台使用轮播时钟生成面板：悬停暂停，移开后重新计满间隔。
pub fn build_panel_with_clock(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    clock: &mut CarouselClock,
) -> Panel {
    build_panel_internal(root, now_unix, notice, settings, None, Some(clock)).0
}

fn build_panel_internal(
    root: &Path,
    now_unix: i64,
    notice: &str,
    settings: &Settings,
    explicit_page: Option<usize>,
    clock: Option<&mut CarouselClock>,
) -> (Panel, usize) {
    let preferences = load_preferences(root);
    let store = ConfigStore::new(root);
    let config = store.load().ok();
    let locals = config
        .as_ref()
        .map(|config| local_accounts(root, config, now_unix))
        .unwrap_or_default();
    let active = config
        .as_ref()
        .map(|config| {
            crate::activity::update_activity(root, config, &locals, &preferences, now_unix)
        })
        .unwrap_or_default();
    let risks = config
        .as_ref()
        .map(|config| risk::assess_locals(root, config, &locals, settings, now_unix))
        .unwrap_or_default();
    let mut ball_account = None;
    let (summary, pages) = if preferences.visible {
        let overrides = risk::summary_overrides(&risks);
        let labels: std::collections::BTreeMap<u64, String> = locals
            .iter()
            .map(|local| (local.account.id, local.account.alias.clone()))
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
            "面板暂不支持刷新 Codex；请在终端运行 agentmochi refresh <账号 ID> --codex-exe <绝对路径>",
            "Refreshing Codex from the panel is not supported; run agentmochi refresh <account-id> --codex-exe <absolute path> in a terminal",
        ),
        Provider::GithubCopilot => localized(
            language,
            "面板暂不支持刷新 GitHub Copilot；请在终端运行 agentmochi refresh <账号 ID> --copilot-runtime <绝对 copilot-runtime.exe 路径>",
            "Refreshing GitHub Copilot from the panel is not supported; run agentmochi refresh <account-id> --copilot-runtime <absolute copilot-runtime.exe path> in a terminal",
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
    lines.push(format!(
        "{}：{}",
        localized(language, "状态", "Status"),
        state_label(local.observation.state, language)
    ));
    lines.push(match local.observation.last_success_unix {
        Some(sampled) => format!(
            "{}：{} {}",
            localized(language, "采样", "Sampled"),
            localized(language, "距今", "age"),
            format_age(now_unix.saturating_sub(sampled), language)
        ),
        None => localized(
            language,
            "采样：暂无成功记录",
            "Sampled: no successful sample yet",
        ),
    });
    let is_default = settings.default_account(local.account.provider) == Some(local.account.id);
    lines.push(localized(
        language,
        &format!(
            "默认摘要账号：{}（切换查看只改变麻薯查看对象，不改变第三方登录、配置或计费）",
            if is_default { "是" } else { "否" }
        ),
        &format!(
            "Default summary account: {} (switching view only changes what AgentMochi shows; third-party login, config and billing stay unchanged)",
            if is_default { "yes" } else { "no" }
        ),
    ));
    match &local.data {
        LocalData::Claude(sample) => push_claude_lines(&mut lines, sample, now_unix, language),
        LocalData::Snapshot(snapshot) => {
            push_snapshot_lines(&mut lines, snapshot, now_unix, language)
        }
        LocalData::None => {
            if confirmation.is_some() {
                if local.account.provider == Provider::ClaudeCode {
                    lines.push(
                        localized(
                            language,
                            "尚无 Claude Code 本地样本；在 statusLine 接入 agentmochi claude-bridge 后可刷新",
                            "No Claude Code local sample yet; connect agentmochi claude-bridge in statusLine, then refresh",
                        ),
                    );
                } else {
                    lines.push(localized(
                        language,
                        "尚无本地快照；确认后可刷新或运行 agentmochi refresh",
                        "No local snapshot yet; confirm to refresh or run agentmochi refresh",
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
    Detail {
        account: local.account.clone(),
        urgent,
        lines,
        confirmation,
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
    if language.is_en() {
        if seconds < 60 {
            return format!("{seconds}s");
        }
        if seconds < 3_600 {
            return format!("{}m", seconds / 60);
        }
        if seconds < 86_400 {
            return format!("{}h", seconds / 3_600);
        }
        return format!("{}d", seconds / 86_400);
    }
    if seconds < 60 {
        format!("{seconds} 秒")
    } else if seconds < 3_600 {
        let minutes = seconds / 60;
        let rest = seconds % 60;
        if rest == 0 {
            format!("{minutes} 分")
        } else {
            format!("{minutes} 分 {rest} 秒")
        }
    } else if seconds < 86_400 {
        let hours = seconds / 3_600;
        let minutes = (seconds % 3_600) / 60;
        if minutes == 0 {
            format!("{hours} 小时")
        } else {
            format!("{hours} 小时 {minutes} 分")
        }
    } else {
        let days = seconds / 86_400;
        let hours = (seconds % 86_400) / 3_600;
        if hours == 0 {
            format!("{days} 天")
        } else {
            format!("{days} 天 {hours} 小时")
        }
    }
}

fn window_label(limit_id: &str) -> &'static str {
    match limit_id {
        CLAUDE_FIVE_HOUR_LIMIT_ID => "5 小时窗口",
        CLAUDE_SEVEN_DAY_LIMIT_ID => "7 天窗口",
        _ => "窗口",
    }
}

fn push_claude_lines(
    lines: &mut Vec<String>,
    sample: &ClaudeSample,
    now_unix: i64,
    language: Language,
) {
    if sample.windows.is_empty() {
        lines.push("无有效窗口".to_owned());
        return;
    }
    for window in &sample.windows {
        let label = window_label(&window.limit_id);
        let reset_passed = window.reset_at_unix.is_some_and(|reset| reset <= now_unix);
        if reset_passed {
            lines.push(format!("{label}：已重置，等待新样本"));
        } else if let Some(remaining) = window.remaining_percent() {
            let used = window
                .used_percent
                .map(exact)
                .unwrap_or_else(|| "未知".to_owned());
            lines.push(format!(
                "{label}：剩余 {}%（已用 {used}%）",
                exact(remaining)
            ));
        } else {
            lines.push(format!("{label}：未知"));
        }
        match window.reset_at_unix {
            Some(reset) if reset > now_unix => {
                lines.push(format!(
                    "{label}重置倒计时：{}",
                    format_age(reset - now_unix, language)
                ));
            }
            Some(_) => {}
            None => lines.push(format!("{label}重置时间：未知")),
        }
    }
}

fn push_snapshot_lines(
    lines: &mut Vec<String>,
    snapshot: &cache::Snapshot,
    now_unix: i64,
    language: Language,
) {
    if snapshot.metrics.is_empty() {
        lines.push("尚无有效指标".to_owned());
        return;
    }
    for metric in &snapshot.metrics {
        match metric {
            SafeMetric::Balance(BalanceMetric::Balance(amount)) => {
                push_balance_lines(lines, amount);
            }
            SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => {
                push_key_limit_lines(lines, info);
            }
            SafeMetric::Balance(BalanceMetric::Credits(info)) => {
                push_credits_lines(lines, info);
            }
            SafeMetric::Glm(limit) => push_glm_lines(lines, limit, now_unix, language),
            SafeMetric::Copilot(limit) => push_copilot_lines(lines, limit, now_unix, language),
            SafeMetric::Cli(CliMetric::Quota {
                limit_id,
                reset_at_unix,
                used_percent,
                remaining_percent,
                expired,
                ..
            }) => push_quota_lines(
                lines,
                limit_id,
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
            }) => push_credits_state_lines(lines, *state, *has_credits, *unlimited, *balance),
        }
    }
}

fn push_balance_lines(lines: &mut Vec<String>, amount: &BalanceAmount) {
    let currency = amount.currency.code();
    match amount.available {
        Some(value) => lines.push(format!("可用余额：{}", money(currency, value))),
        None => lines.push("可用余额：未知".to_owned()),
    }
    if let Some(value) = amount.granted {
        lines.push(format!(
            "赠金：{}（已含在可用余额内）",
            money(currency, value)
        ));
    }
    if let Some(value) = amount.topped_up {
        lines.push(format!(
            "充值金：{}（已含在可用余额内）",
            money(currency, value)
        ));
    }
    if let Some(value) = amount.cash {
        lines.push(format!("现金余额：{}", money(currency, value)));
    }
    if let Some(value) = amount.voucher {
        lines.push(format!("代金券余额：{}", money(currency, value)));
    }
    if let Some(usable) = amount.usable {
        lines.push(format!(
            "服务标记可用：{}",
            if usable { "是" } else { "否" }
        ));
    }
}

fn push_key_limit_lines(lines: &mut Vec<String>, info: &KeyLimitInfo) {
    let currency = info.currency.code();
    match info.limit_state {
        KeyLimitState::Unlimited => lines.push("Key 限额：未设上限".to_owned()),
        KeyLimitState::Limited => match info.limit {
            Some(limit) => lines.push(format!("Key 限额：{}", money(currency, limit))),
            None => lines.push("Key 限额：未知".to_owned()),
        },
        KeyLimitState::Unknown => lines.push("Key 限额：未知".to_owned()),
    }
    if let Some(remaining) = info.remaining {
        lines.push(format!("Key 剩余：{}", money(currency, remaining)));
    }
    if let Some(used) = info.used {
        lines.push(format!("Key 已用：{}", money(currency, used)));
    }
    if let Some(reset) = &info.reset {
        lines.push(format!("Key 重置周期：{reset}"));
    }
}

fn push_credits_lines(lines: &mut Vec<String>, info: &CreditsInfo) {
    let currency = info.currency.code();
    if let Some(total) = info.total {
        lines.push(format!("账户总额：{}", money(currency, total)));
    }
    if let Some(used) = info.used {
        lines.push(format!("账户已用：{}", money(currency, used)));
    }
    if let Some(remaining) = info.remaining {
        lines.push(format!("账户剩余：{}", money(currency, remaining)));
    }
    if info.total.is_none() && info.used.is_none() && info.remaining.is_none() {
        lines.push("账户额度：未知".to_owned());
    }
}

fn push_glm_lines(lines: &mut Vec<String>, limit: &GlmLimit, now_unix: i64, language: Language) {
    let label = match limit.kind {
        GlmKind::TokensLimit => "Tokens 限额",
        GlmKind::TimeLimit => "时间限额",
    };
    if let Some(percentage) = limit.percentage {
        lines.push(format!(
            "{label}原始百分比：{}%（服务原始值，方向未实测，不推算剩余）",
            exact(percentage)
        ));
    }
    if let Some(current) = limit.current_value {
        lines.push(format!("{label}当前值：{current}"));
    }
    if let Some(total) = limit.total {
        lines.push(format!("{label}工具调用总次数：{total}"));
    }
    if let Some(unit) = limit.unit {
        lines.push(format!("{label}单位：{unit}"));
    }
    if let Some(number) = limit.number {
        lines.push(format!("{label}周期数：{number}"));
    }
    if let Some(reset) = limit.reset_at_unix {
        if reset > now_unix {
            lines.push(format!(
                "{label}重置倒计时：{}",
                format_age(reset - now_unix, language)
            ));
        } else {
            lines.push(format!("{label}重置：已到期"));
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
    let label = window_label(limit_id);
    let reset_passed = reset_at_unix.is_some_and(|reset| reset <= now_unix);
    if expired == Some(true) || reset_passed {
        lines.push(format!("{label}：已重置，等待新样本"));
    } else {
        let remaining = remaining_percent
            .or_else(|| used_percent.and_then(|used| Decimal::ONE_HUNDRED.checked_sub(used)));
        match remaining {
            Some(remaining) => {
                let used = used_percent.map(exact).unwrap_or_else(|| "未知".to_owned());
                lines.push(format!(
                    "{label}：剩余 {}%（已用 {used}%）",
                    exact(remaining)
                ));
            }
            None => lines.push(format!("{label}：未知")),
        }
    }
    if let Some(reset) = reset_at_unix
        && reset > now_unix
    {
        lines.push(format!(
            "{label}重置倒计时：{}",
            format_age(reset - now_unix, language)
        ));
    }
}

fn push_credits_state_lines(
    lines: &mut Vec<String>,
    state: CreditsState,
    has_credits: Option<bool>,
    unlimited: Option<bool>,
    balance: Option<Decimal>,
) {
    let label = match state {
        CreditsState::Missing => "缺失",
        CreditsState::Unlimited => "无限量",
        CreditsState::Zero => "零",
        CreditsState::Available => "可用",
        CreditsState::Unknown => "未知",
    };
    lines.push(format!("积分状态：{label}"));
    if let Some(unlimited) = unlimited {
        lines.push(format!(
            "无限量标记：{}",
            if unlimited { "是" } else { "否" }
        ));
    }
    if let Some(has_credits) = has_credits {
        lines.push(format!(
            "有积分标记：{}",
            if has_credits { "是" } else { "否" }
        ));
    }
    if let Some(balance) = balance {
        lines.push(format!("积分余额：{}", exact(balance)));
    }
}
