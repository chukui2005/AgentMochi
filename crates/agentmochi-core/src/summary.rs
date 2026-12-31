//! 任务栏摘要：纯排序、格式化、告急阈值与折叠计数。
//!
//! 只依赖领域模型与十进制值，不读文件、不联网、不启动线程；CLI、托盘与
//! 离线测试共用同一份计算。排序先比较原值再格式化，金额按两位有效数字显示，
//! 未知、过期与首次缺凭据一律灰色且不抢位；可用服务占位后仍有空位时才补未知。

use crate::{model::Provider, settings::Language};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 默认可见格数，也是最大格数。
pub const DEFAULT_SLOTS: u8 = 3;
pub const MIN_SLOTS: u8 = 2;
pub const MAX_SLOTS: u8 = 3;
/// 最多置顶两家服务。
pub const MAX_PINS: usize = 2;
/// 固定模式独立保存 2–4 家服务，不复用置顶的两家上限。
pub const MIN_FIXED_SERVICES: usize = 2;
pub const MAX_FIXED_SERVICES: usize = 4;
/// 轮播默认 10 秒，允许 3–60 秒。
pub const DEFAULT_CAROUSEL_SECONDS: u32 = 10;
pub const MIN_CAROUSEL_SECONDS: u32 = 3;
pub const MAX_CAROUSEL_SECONDS: u32 = 60;
/// 活跃默认 180 秒过期，窗口可配置。
pub const DEFAULT_ACTIVE_WINDOW_SECONDS: u32 = 180;
pub const MIN_ACTIVE_WINDOW_SECONDS: u32 = 1;
pub const MAX_ACTIVE_WINDOW_SECONDS: u32 = 86_400;
/// 活跃模式最多显示两家服务。
pub const MAX_ACTIVE_SERVICES: usize = 2;
/// 剩余比例默认阈值：≤20% 警告、≤5% 紧急、≤0 耗尽。
pub const URGENT_BELOW_OR_EQUAL_PERCENT: u32 = 20;
pub const EMERGENCY_BELOW_OR_EQUAL_PERCENT: u32 = 5;
/// 高于此值为绿，20 至 50 为黄，低于 20 为红；20% 仍为黄色但带告急符号。
pub const GREEN_ABOVE_PERCENT: u32 = 50;
/// 多项告急合并格的标记。
pub const URGENT_MARK: &str = "!";
/// 曾成功后授权失效的固定文案；不把旧读数当作当前值。
pub const AUTH_REQUIRED_TEXT: &str = "!授权失效";
/// 安静模式的可点击圆点标记；不绘制为普通服务格。
pub const QUIET_DOT_MARK: &str = "dot";
/// 固定/轮播模式的空状态引导格标记。
pub const GUIDE_MARK: &str = "guide";

/// Appearance of the single taskbar entry, independent of account selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndicatorStyle {
    #[default]
    Ring,
    Inline,
    Progress,
}

impl IndicatorStyle {
    pub fn is_ring(&self) -> bool {
        *self == Self::Ring
    }
}

/// Independent of the retired multi-cell summary modes, including Carousel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMode {
    #[default]
    Auto,
    Rotate,
    Parallel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderLayout {
    pub mode: ProviderMode,
    /// Legacy provider filters retain one representative per service until edited.
    pub providers: Vec<Provider>,
    /// None follows all accounts (or the legacy filter). An explicit empty
    /// selection must not expose other accounts after removal or import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_ids: Option<Vec<u64>>,
}

impl ProviderLayout {
    pub fn is_default(&self) -> bool {
        self.mode == ProviderMode::Auto && self.follows_all()
    }

    pub fn follows_all(&self) -> bool {
        self.providers.is_empty() && self.account_ids.is_none()
    }

    pub fn includes(&self, provider: Provider, id: u64) -> bool {
        match &self.account_ids {
            Some(ids) => ids.contains(&id),
            None => self.providers.is_empty() || self.providers.contains(&provider),
        }
    }

    pub fn validate(&self) -> bool {
        if let Some(ids) = &self.account_ids {
            let mut seen = std::collections::HashSet::new();
            return self.providers.is_empty()
                && ids.len() <= crate::accounts::MAX_ACCOUNTS
                && ids.iter().all(|&id| id != 0 && seen.insert(id));
        }
        self.providers.len() <= Provider::ALL.len()
            && unique_providers(&self.providers).len() == self.providers.len()
    }
}

/// 任务栏摘要显示模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryMode {
    #[default]
    #[serde(alias = "smart_mode")]
    Smart,
    #[serde(alias = "quiet_mode")]
    Quiet,
    #[serde(alias = "fixed_mode")]
    Fixed,
    #[serde(
        rename = "dot_matrix",
        alias = "dots",
        alias = "dot",
        alias = "matrix",
        alias = "dot_matrix_mode",
        alias = "dots_mode"
    )]
    DotMatrix,
    #[serde(alias = "carousel_mode")]
    Carousel,
    #[serde(alias = "active_mode")]
    Active,
    Ball,
}

impl SummaryMode {
    pub const ALL: [SummaryMode; 7] = [
        Self::Smart,
        Self::Quiet,
        Self::Fixed,
        Self::DotMatrix,
        Self::Carousel,
        Self::Active,
        Self::Ball,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ball" | "单球" => Some(Self::Ball),
            "smart" | "smart_mode" | "intelligent" | "智能" => Some(Self::Smart),
            "quiet" | "quiet_mode" | "silent" | "dot_only" | "安静" => Some(Self::Quiet),
            "fixed" | "fixed_mode" | "固定" => Some(Self::Fixed),
            "dot_matrix" | "dot-matrix" | "dot_matrix_mode" | "dots_mode" | "dots" | "dot"
            | "matrix" | "点阵" => Some(Self::DotMatrix),
            "carousel" | "carousel_mode" | "rotate" | "轮播" => Some(Self::Carousel),
            "active" | "active_mode" | "activity" | "活跃" => Some(Self::Active),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Ball => "ball",
            Self::Smart => "smart",
            Self::Quiet => "quiet",
            Self::Fixed => "fixed",
            Self::DotMatrix => "dot_matrix",
            Self::Carousel => "carousel",
            Self::Active => "active",
        }
    }
}

/// 解析 CLI、设置窗口与服务标记使用的服务名。
pub fn parse_provider_name(raw: &str) -> Option<Provider> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "claude_code" | "claude-code" | "claude" | "cl" | "cc" | "claude code" => {
            Some(Provider::ClaudeCode)
        }
        "codex" | "cx" => Some(Provider::Codex),
        "cursor" | "cu" => Some(Provider::Cursor),
        "github_copilot" | "github-copilot" | "copilot" | "gh" | "github copilot" => {
            Some(Provider::GithubCopilot)
        }
        "deepseek" | "ds" | "深度求索" => Some(Provider::Deepseek),
        "kimi" | "km" | "moonshot" => Some(Provider::Kimi),
        "glm" | "gl" | "zhipu" | "智谱" => Some(Provider::Glm),
        "siliconflow" | "sf" | "硅基流动" => Some(Provider::Siliconflow),
        "openrouter" | "or" => Some(Provider::Openrouter),
        _ => None,
    }
}

/// 状态色；`Gray` 表示未知、过期或首次缺凭据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Green,
    Yellow,
    Red,
    Gray,
}

/// 单个摘要格：短服务标记、含告急符号或合并文案的文本、取整百分比与状态色。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub mark: String,
    pub text: String,
    pub percent: Option<u8>,
    pub tone: Tone,
}

/// 任务栏视图：可见格、未露出的服务数与是否显示。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Summary {
    pub cells: Vec<Cell>,
    pub folded: usize,
    pub visible: bool,
}

/// 风险级别；`Ord` 顺序即严重程度（耗尽在前）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Exhausted,
    Emergency,
    Warning,
    Normal,
}

impl Urgency {
    pub fn is_urgent(self) -> bool {
        self != Self::Normal
    }
}

/// 观测数据的时效与成败。首次缺凭据与网络错误归入 `Unknown`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataState {
    Ok,
    Stale,
    /// 曾成功后授权失效，按紧急处理并保留上次有效读数。
    AuthFailed,
    Unknown,
}

/// 单个指标值。未知与失败用 `Missing`，不补零。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// 剩余百分比，先比较原值再格式化。
    Percent(Decimal),
    /// 余额类金额；不同币种不比较金额。
    Amount {
        currency: String,
        amount: Decimal,
    },
    /// 明确返回无限量权益；不伪装成 100% 或已耗尽。
    Unlimited,
    Missing,
}

/// 单个账号的本地观测。`values` 可含多个窗口或指标，由摘要选取最严重一项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountObservation {
    pub provider: Provider,
    pub account_id: u64,
    pub state: DataState,
    pub values: Vec<Value>,
    pub last_success_unix: Option<i64>,
}

/// 摘要输入；`active` 为 4.5 预留，按最近活动时间排序。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SummaryInput {
    pub accounts: Vec<AccountObservation>,
    pub active: Vec<Provider>,
}

/// 统一风险引擎对单个账号摘要格的覆盖结果；只用于受信任的新鲜有效读数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskCellOverride {
    pub level: crate::risk::RiskLevel,
    pub primary_value: Option<Value>,
    pub predicted_panic: bool,
}

/// 任务栏偏好；默认可见、智能模式、三格抢位、告急优先、无置顶。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub visible: bool,
    pub slots: u8,
    pub pins: Vec<Provider>,
    pub urgent_first: bool,
    pub mode: SummaryMode,
    pub indicator_style: IndicatorStyle,
    pub provider_layout: ProviderLayout,
    /// 固定模式独立保存的 2–4 家服务及顺序。
    pub fixed: Vec<Provider>,
    /// 轮播默认只选置顶；开启后包含全部状态正常的启用服务。
    pub carousel_all: bool,
    pub carousel_seconds: u32,
    pub active_window_seconds: u32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            visible: true,
            slots: DEFAULT_SLOTS,
            pins: Vec::new(),
            urgent_first: true,
            mode: SummaryMode::Smart,
            indicator_style: IndicatorStyle::Ring,
            provider_layout: ProviderLayout::default(),
            fixed: Vec::new(),
            carousel_all: false,
            carousel_seconds: DEFAULT_CAROUSEL_SECONDS,
            active_window_seconds: DEFAULT_ACTIVE_WINDOW_SECONDS,
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> bool {
        (MIN_SLOTS..=MAX_SLOTS).contains(&self.slots)
            && self.provider_layout.validate()
            && self.pins.len() <= MAX_PINS
            && unique_providers(&self.pins).len() == self.pins.len()
            && (self.fixed.is_empty()
                || (MIN_FIXED_SERVICES..=MAX_FIXED_SERVICES).contains(&self.fixed.len()))
            && unique_providers(&self.fixed).len() == self.fixed.len()
            && (MIN_CAROUSEL_SECONDS..=MAX_CAROUSEL_SECONDS).contains(&self.carousel_seconds)
            && (MIN_ACTIVE_WINDOW_SECONDS..=MAX_ACTIVE_WINDOW_SECONDS)
                .contains(&self.active_window_seconds)
    }
}

fn unique_providers(providers: &[Provider]) -> Vec<Provider> {
    let mut unique = Vec::new();
    for provider in providers {
        if !unique.contains(provider) {
            unique.push(*provider);
        }
    }
    unique
}

/// 可注入时间的轮播时钟：首次显示从第一项开始，悬停暂停并保持当前项，
/// 移开后重新计满一个间隔再前进。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CarouselClock {
    anchor_unix: Option<i64>,
    base_page: usize,
    current_page: usize,
    paused: bool,
}

impl CarouselClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self, now_unix: i64) {
        if self.paused {
            self.paused = false;
            self.anchor_unix = Some(now_unix);
            self.base_page = self.current_page;
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    /// 返回当前轮播页；`pages <= 1` 时始终为 0。
    pub fn page(&mut self, now_unix: i64, interval_seconds: u32, pages: usize) -> usize {
        if pages <= 1 {
            self.current_page = 0;
            return 0;
        }
        if self.paused {
            self.current_page = self.current_page.min(pages - 1);
            return self.current_page;
        }
        let anchor = *self.anchor_unix.get_or_insert(now_unix);
        let interval =
            i64::from(interval_seconds.clamp(MIN_CAROUSEL_SECONDS, MAX_CAROUSEL_SECONDS));
        let elapsed = now_unix.saturating_sub(anchor).max(0);
        let steps = (elapsed / interval) as usize;
        self.current_page = (self.base_page + steps) % pages;
        self.current_page
    }
}

/// 告急阈值：≤0% 耗尽、≤5% 紧急、≤20% 警告，其余正常。
pub fn urgency_for_percent(remaining: Decimal) -> Urgency {
    if remaining <= Decimal::ZERO {
        Urgency::Exhausted
    } else if remaining <= Decimal::from(EMERGENCY_BELOW_OR_EQUAL_PERCENT) {
        Urgency::Emergency
    } else if remaining <= Decimal::from(URGENT_BELOW_OR_EQUAL_PERCENT) {
        Urgency::Warning
    } else {
        Urgency::Normal
    }
}

/// 状态色：>50% 绿、20% 至 50% 黄、<20% 红。
pub fn tone_for_percent(remaining: Decimal) -> Tone {
    if remaining > Decimal::from(GREEN_ABOVE_PERCENT) {
        Tone::Green
    } else if remaining >= Decimal::from(URGENT_BELOW_OR_EQUAL_PERCENT) {
        Tone::Yellow
    } else {
        Tone::Red
    }
}

/// 稳定的服务标识。界面用它查找厂商图标，缺图时显示缩写。
pub fn provider_mark(provider: Provider) -> &'static str {
    match provider {
        Provider::ClaudeCode => "CL",
        Provider::Codex => "CX",
        Provider::Cursor => "CU",
        Provider::GithubCopilot => "GH",
        Provider::Deepseek => "DS",
        Provider::Kimi => "KM",
        Provider::Glm => "GL",
        Provider::Siliconflow => "SF",
        Provider::Openrouter => "OR",
    }
}

/// 剩余百分比的显示值：四舍五入取整，极小正值显示 `<1%` 而非耗尽。
pub fn format_percent(remaining: Decimal) -> (u8, String) {
    if remaining <= Decimal::ZERO {
        return (0, "0%".to_owned());
    }
    if remaining < Decimal::ONE {
        return (1, "<1%".to_owned());
    }
    let rounded = remaining.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    let percent = rounded
        .to_string()
        .parse::<u8>()
        .unwrap_or(MAX_DISPLAY_PERCENT)
        .min(MAX_DISPLAY_PERCENT);
    (percent, format!("{percent}%"))
}

const MAX_DISPLAY_PERCENT: u8 = 100;

/// 余额显示：两位有效数字并带币种符号，极端值使用紧凑科学计数。
pub fn format_amount(currency: &str, amount: Decimal) -> String {
    let sign = if amount < Decimal::ZERO { "-" } else { "" };
    let symbol = match currency {
        "CNY" => "¥".to_owned(),
        "USD" => "$".to_owned(),
        other if !other.is_empty() => format!("{other} "),
        _ => String::new(),
    };
    format!("{sign}{symbol}{}", two_significant_digits(amount.abs()))
}

/// 两位有效数字。全程按十进制字符串处理，不对指数做整数幂运算，避免溢出。
fn two_significant_digits(value: Decimal) -> String {
    if value.is_zero() {
        return "0".to_owned();
    }
    let text = value.abs().to_string();
    let (integer, fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (text.as_str(), ""),
    };
    let integer = integer.trim_start_matches('0');
    let (digits, exponent) = if !integer.is_empty() {
        let mut digits = integer.to_owned();
        digits.push_str(fraction);
        let exponent = i32::try_from(integer.len()).unwrap_or(i32::MAX) - 1;
        (digits, exponent)
    } else {
        let Some(position) = fraction.find(|c: char| c != '0') else {
            return "0".to_owned();
        };
        let exponent = -i32::try_from(position + 1).unwrap_or(i32::MAX);
        (fraction[position..].to_owned(), exponent)
    };

    let bytes = digits.as_bytes();
    let mut mantissa: Vec<u8> = Vec::with_capacity(2);
    let mut exponent = exponent;
    if bytes.len() <= 2 {
        mantissa.extend_from_slice(bytes);
    } else {
        mantissa.push(bytes[0]);
        let mut second = bytes[1];
        if bytes[2] >= b'5' {
            if second == b'9' {
                if mantissa[0] == b'9' {
                    mantissa[0] = b'1';
                    exponent = exponent.saturating_add(1);
                } else {
                    mantissa[0] += 1;
                }
                second = b'0';
            } else {
                second += 1;
            }
        }
        mantissa.push(second);
    }
    // 去掉多余的尾随零，保留两位以内的有效数字。
    while mantissa.len() > 1 && mantissa.last() == Some(&b'0') {
        mantissa.pop();
    }
    let mantissa = String::from_utf8(mantissa).unwrap_or_else(|_| "0".to_owned());

    if !(-4..6).contains(&exponent) {
        let mut out = String::new();
        out.push_str(&mantissa[..1]);
        if mantissa.len() > 1 {
            out.push('.');
            out.push_str(&mantissa[1..]);
        }
        out.push('e');
        out.push_str(&exponent.to_string());
        return out;
    }
    let mut out = String::new();
    if exponent < 0 {
        out.push_str("0.");
        for _ in 0..(-exponent - 1) {
            out.push('0');
        }
        out.push_str(&mantissa);
        return out;
    }
    let integer_digits = usize::try_from(exponent + 1).unwrap_or(usize::MAX);
    if mantissa.len() <= integer_digits {
        out.push_str(&mantissa);
        for _ in mantissa.len()..integer_digits {
            out.push('0');
        }
    } else {
        out.push_str(&mantissa[..integer_digits]);
        out.push('.');
        out.push_str(&mantissa[integer_digits..]);
    }
    out
}

pub(crate) fn provider_rank(provider: Provider) -> u8 {
    match provider {
        Provider::ClaudeCode => 0,
        Provider::Codex => 1,
        Provider::Cursor => 2,
        Provider::GithubCopilot => 3,
        Provider::Deepseek => 4,
        Provider::Kimi => 5,
        Provider::Glm => 6,
        Provider::Siliconflow => 7,
        Provider::Openrouter => 8,
    }
}

/// 严重度键：越小越严重。金额不跨币种比较，仅非正值视为耗尽。
fn value_rank(value: &Value) -> (u8, u8, Decimal) {
    match value {
        Value::Percent(remaining) => (urgency_for_percent(*remaining) as u8, 0, *remaining),
        Value::Amount { amount, .. } if *amount <= Decimal::ZERO => {
            (Urgency::Exhausted as u8, 1, Decimal::ZERO)
        }
        Value::Amount { .. } => (Urgency::Normal as u8, 1, Decimal::ZERO),
        Value::Unlimited => (Urgency::Normal as u8, 3, Decimal::ZERO),
        Value::Missing => (Urgency::Normal as u8, 2, Decimal::ZERO),
    }
}

fn most_severe(values: &[Value]) -> Option<&Value> {
    values
        .iter()
        .filter(|value| !matches!(value, Value::Missing))
        .min_by_key(|value| value_rank(value))
}

fn state_rank(state: DataState) -> u8 {
    match state {
        DataState::Ok => 0,
        DataState::Stale => 1,
        DataState::AuthFailed => 2,
        DataState::Unknown => 3,
    }
}

#[derive(Clone, Debug)]
struct AccountView {
    provider: Provider,
    account_id: u64,
    state: DataState,
    urgency: Option<Urgency>,
    percent: Option<u8>,
    tone: Tone,
    text: String,
    rank: (u8, u8, Decimal),
    last_success_unix: Option<i64>,
}

impl AccountView {
    fn is_urgent(&self) -> bool {
        self.urgency.is_some_and(Urgency::is_urgent)
    }

    /// 账号排序：告急在前，其次可用数据、严重度、最近成功时间降序与稳定 ID。
    fn order_key(&self) -> (u8, u8, u8, u8, Decimal, i64, u64) {
        let tier = match self.urgency {
            Some(urgency) if urgency.is_urgent() => 0,
            Some(_) => 1,
            None => 2,
        };
        (
            tier,
            self.rank.0,
            self.rank.1,
            state_rank(self.state),
            self.rank.2,
            self.last_success_unix.unwrap_or(-1).saturating_neg(),
            self.account_id,
        )
    }
}

fn unknown_view(observation: &AccountObservation, state: DataState) -> AccountView {
    AccountView {
        provider: observation.provider,
        account_id: observation.account_id,
        state,
        urgency: None,
        percent: None,
        tone: Tone::Gray,
        text: "未知".to_owned(),
        rank: value_rank(&Value::Missing),
        last_success_unix: observation.last_success_unix,
    }
}

fn evaluate(observation: &AccountObservation) -> AccountView {
    match observation.state {
        DataState::Ok => match most_severe(&observation.values) {
            Some(Value::Percent(remaining)) => {
                let urgency = urgency_for_percent(*remaining);
                let (percent, text) = format_percent(*remaining);
                let text = if urgency.is_urgent() {
                    format!("!{text}")
                } else {
                    text
                };
                AccountView {
                    provider: observation.provider,
                    account_id: observation.account_id,
                    state: DataState::Ok,
                    urgency: Some(urgency),
                    percent: Some(percent),
                    tone: tone_for_percent(*remaining),
                    text,
                    rank: value_rank(&Value::Percent(*remaining)),
                    last_success_unix: observation.last_success_unix,
                }
            }
            Some(Value::Amount { currency, amount }) => {
                let exhausted = *amount <= Decimal::ZERO;
                let urgency = if exhausted {
                    Urgency::Exhausted
                } else {
                    Urgency::Normal
                };
                let text = format_amount(currency, *amount);
                let text = if exhausted { format!("!{text}") } else { text };
                AccountView {
                    provider: observation.provider,
                    account_id: observation.account_id,
                    state: DataState::Ok,
                    urgency: Some(urgency),
                    percent: None,
                    tone: if exhausted { Tone::Red } else { Tone::Green },
                    text,
                    rank: value_rank(&Value::Amount {
                        currency: currency.clone(),
                        amount: *amount,
                    }),
                    last_success_unix: observation.last_success_unix,
                }
            }
            Some(Value::Unlimited) => AccountView {
                provider: observation.provider,
                account_id: observation.account_id,
                state: DataState::Ok,
                urgency: Some(Urgency::Normal),
                percent: None,
                tone: Tone::Green,
                text: "∞".to_owned(),
                rank: value_rank(&Value::Unlimited),
                last_success_unix: observation.last_success_unix,
            },
            _ => unknown_view(observation, DataState::Unknown),
        },
        DataState::Stale => match most_severe(&observation.values) {
            Some(Value::Percent(remaining)) => {
                let (percent, text) = format_percent(*remaining);
                AccountView {
                    provider: observation.provider,
                    account_id: observation.account_id,
                    state: DataState::Stale,
                    urgency: None,
                    percent: Some(percent),
                    tone: Tone::Gray,
                    text: format!("{text}?"),
                    rank: value_rank(&Value::Percent(*remaining)),
                    last_success_unix: observation.last_success_unix,
                }
            }
            Some(Value::Amount { currency, amount }) => AccountView {
                provider: observation.provider,
                account_id: observation.account_id,
                state: DataState::Stale,
                urgency: None,
                percent: None,
                tone: Tone::Gray,
                text: format!("{}?", format_amount(currency, *amount)),
                rank: value_rank(&Value::Amount {
                    currency: currency.clone(),
                    amount: *amount,
                }),
                last_success_unix: observation.last_success_unix,
            },
            Some(Value::Unlimited) => AccountView {
                provider: observation.provider,
                account_id: observation.account_id,
                state: DataState::Stale,
                urgency: None,
                percent: None,
                tone: Tone::Gray,
                text: "∞?".to_owned(),
                rank: value_rank(&Value::Unlimited),
                last_success_unix: observation.last_success_unix,
            },
            _ => unknown_view(observation, DataState::Stale),
        },
        // 曾成功后授权失效属紧急：只显示授权失效提示，不把旧读数标成当前。
        DataState::AuthFailed => AccountView {
            provider: observation.provider,
            account_id: observation.account_id,
            state: DataState::AuthFailed,
            urgency: Some(Urgency::Emergency),
            percent: None,
            tone: Tone::Red,
            text: AUTH_REQUIRED_TEXT.to_owned(),
            rank: (Urgency::Emergency as u8, 2, Decimal::ZERO),
            last_success_unix: observation.last_success_unix,
        },
        DataState::Unknown => unknown_view(observation, DataState::Unknown),
    }
}

fn evaluate_with_risk(observation: &AccountObservation, risk: &RiskCellOverride) -> AccountView {
    use crate::risk::RiskLevel;
    if observation.state != DataState::Ok {
        return evaluate(observation);
    }
    let Some(value) = &risk.primary_value else {
        return evaluate(observation);
    };
    let urgency = match risk.level {
        RiskLevel::Normal => Urgency::Normal,
        RiskLevel::Warning => Urgency::Warning,
        RiskLevel::Emergency => Urgency::Emergency,
        RiskLevel::Exhausted => Urgency::Exhausted,
    };
    let prefix = if urgency.is_urgent() { URGENT_MARK } else { "" };
    match value {
        Value::Percent(remaining) => {
            let (percent, text) = format_percent(*remaining);
            // 基准色仍按剩余比例（>50% 绿、20%–50% 黄、<20% 红）；告急由 `!` 与风险行表达。
            let tone = tone_for_percent(*remaining);
            AccountView {
                provider: observation.provider,
                account_id: observation.account_id,
                state: DataState::Ok,
                urgency: Some(urgency),
                percent: Some(percent),
                tone,
                text: format!("{prefix}{text}"),
                rank: value_rank(&Value::Percent(*remaining)),
                last_success_unix: observation.last_success_unix,
            }
        }
        Value::Amount { currency, amount } => {
            let (tone, urgency) = match risk.level {
                RiskLevel::Emergency | RiskLevel::Exhausted => (Tone::Red, urgency),
                RiskLevel::Warning => (Tone::Yellow, urgency),
                RiskLevel::Normal => (
                    if *amount <= Decimal::ZERO {
                        Tone::Red
                    } else {
                        Tone::Green
                    },
                    urgency,
                ),
            };
            AccountView {
                provider: observation.provider,
                account_id: observation.account_id,
                state: DataState::Ok,
                urgency: Some(urgency),
                percent: None,
                tone,
                text: format!("{prefix}{}", format_amount(currency, *amount)),
                rank: value_rank(&Value::Amount {
                    currency: currency.clone(),
                    amount: *amount,
                }),
                last_success_unix: observation.last_success_unix,
            }
        }
        Value::Unlimited => AccountView {
            provider: observation.provider,
            account_id: observation.account_id,
            state: DataState::Ok,
            urgency: Some(Urgency::Normal),
            percent: None,
            tone: Tone::Green,
            text: "∞".to_owned(),
            rank: value_rank(&Value::Unlimited),
            last_success_unix: observation.last_success_unix,
        },
        Value::Missing => evaluate(observation),
    }
}

fn unique_pins(pins: &[Provider]) -> Vec<Provider> {
    let mut unique: Vec<Provider> = Vec::new();
    for provider in pins {
        if unique.len() >= MAX_PINS {
            break;
        }
        if !unique.contains(provider) {
            unique.push(*provider);
        }
    }
    unique
}

/// 拖动置顶服务时交换其位置；只接受现有置顶列表中的服务，保持最多两家。
pub fn reorder_pins(pins: &[Provider], from: Provider, to: Provider) -> Option<Vec<Provider>> {
    let from_index = pins.iter().position(|provider| *provider == from)?;
    let to_index = pins.iter().position(|provider| *provider == to)?;
    if from_index == to_index {
        return Some(pins.to_vec());
    }
    let mut next = pins.to_vec();
    let moved = next.remove(from_index);
    next.insert(to_index, moved);
    Some(next)
}

fn cell_from_view(provider: Provider, view: &AccountView) -> Cell {
    Cell {
        mark: provider_mark(provider).to_owned(),
        text: view.text.clone(),
        percent: view.percent,
        tone: view.tone,
    }
}

fn guide_cell(language: Language, zh: &str, en: &str) -> Cell {
    Cell {
        mark: GUIDE_MARK.to_owned(),
        text: crate::settings::localized(language, zh, en),
        percent: None,
        tone: Tone::Gray,
    }
}

fn build_urgent_cell(
    urgent: &[&AccountView],
    views: &[AccountView],
    labels: &BTreeMap<u64, String>,
    language: Language,
) -> Option<Cell> {
    if urgent.is_empty() {
        return None;
    }
    let cell = if urgent.len() == 1 {
        let view = urgent[0];
        let multiple_accounts = views
            .iter()
            .filter(|candidate| candidate.provider == view.provider)
            .count()
            > 1;
        let text = if multiple_accounts {
            labels
                .get(&view.account_id)
                .map(|label| {
                    let rest = view.text.strip_prefix(URGENT_MARK).unwrap_or(&view.text);
                    format!("{URGENT_MARK}{label} {rest}")
                })
                .unwrap_or_else(|| view.text.clone())
        } else {
            view.text.clone()
        };
        Cell {
            mark: provider_mark(view.provider).to_owned(),
            text,
            percent: view.percent,
            tone: view.tone,
        }
    } else {
        Cell {
            mark: URGENT_MARK.to_owned(),
            text: match language {
                Language::ZhCn => format!("{} 个告急", urgent.len()),
                Language::EnUs => format!("{} alerts", urgent.len()),
            },
            percent: None,
            tone: Tone::Red,
        }
    };
    Some(cell)
}

fn smart_order(
    services: &[(Provider, AccountView)],
    pins: &[Provider],
    active: &[Provider],
    urgent_first: bool,
) -> Vec<Provider> {
    let mut order: Vec<Provider> = Vec::new();
    for provider in active {
        if services
            .iter()
            .any(|(candidate, view)| candidate == provider && view.state == DataState::Ok)
            && !order.contains(provider)
        {
            order.push(*provider);
        }
    }
    for provider in pins {
        if !order.contains(provider) {
            order.push(*provider);
        }
    }
    let mut available: Vec<&(Provider, AccountView)> = services
        .iter()
        .filter(|(_, view)| view.state == DataState::Ok)
        .collect();
    if urgent_first {
        available.sort_by_key(|(provider, view)| {
            (
                view.rank,
                view.last_success_unix.unwrap_or(-1).saturating_neg(),
                provider_rank(*provider),
            )
        });
    } else {
        // 关闭抢位后不因告急程度重排，只按最近成功时间与服务稳定顺序。
        available.sort_by_key(|(provider, view)| {
            (
                view.last_success_unix.unwrap_or(-1).saturating_neg(),
                provider_rank(*provider),
            )
        });
    }
    for (provider, _) in available {
        if !order.contains(provider) {
            order.push(*provider);
        }
    }
    let mut fallback: Vec<&(Provider, AccountView)> = services
        .iter()
        .filter(|(_, view)| view.state != DataState::Ok)
        .collect();
    fallback.sort_by_key(|(provider, view)| (state_rank(view.state), provider_rank(*provider)));
    for (provider, _) in fallback {
        if !order.contains(provider) {
            order.push(*provider);
        }
    }
    order
}

fn place_order(
    cells: &mut Vec<Cell>,
    placed: &mut Vec<Provider>,
    order: Vec<Provider>,
    services: &[(Provider, AccountView)],
    capacity: usize,
) {
    for provider in order {
        if cells.len() >= capacity {
            break;
        }
        if placed.contains(&provider) {
            continue;
        }
        let Some((_, view)) = services
            .iter()
            .find(|(candidate, _)| *candidate == provider)
        else {
            continue;
        };
        placed.push(provider);
        cells.push(cell_from_view(provider, view));
    }
}

/// 生成任务栏摘要。纯函数：同一输入总是得到同一视图，不读取文件或时间。
pub fn summarize(input: &SummaryInput, preferences: &Preferences) -> Summary {
    summarize_with_context(input, preferences, &BTreeMap::new(), &BTreeMap::new())
}

/// 按每家默认摘要账号生成摘要；其他启用账号仍独立参与告急与折叠。
pub fn summarize_with_defaults(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
) -> Summary {
    summarize_with_context(input, preferences, defaults, &BTreeMap::new())
}

/// 生成摘要，并可携带账号标签用于告急时识别同服务多账号。
pub fn summarize_with_context(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
) -> Summary {
    summarize_with_risk(input, preferences, defaults, labels, &BTreeMap::new())
}

/// 生成摘要，并按统一风险判定选择主指标、风险级别与告警符号。
pub fn summarize_with_risk(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
    risk: &BTreeMap<u64, RiskCellOverride>,
) -> Summary {
    summarize_with_risk_at_page_lang(
        input,
        preferences,
        defaults,
        labels,
        risk,
        0,
        None,
        Language::ZhCn,
    )
    .0
}

/// 以注入时间生成摘要；轮播页由时间与间隔推导，便于离线复现。
pub fn summarize_with_risk_at(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
    risk: &BTreeMap<u64, RiskCellOverride>,
    now_unix: i64,
) -> Summary {
    summarize_with_risk_at_page_lang(
        input,
        preferences,
        defaults,
        labels,
        risk,
        now_unix,
        None,
        Language::ZhCn,
    )
    .0
}

/// 生成摘要并指定轮播页；返回摘要与轮播总页数。
#[allow(clippy::too_many_arguments)]
pub fn summarize_with_risk_at_page_lang(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
    risk: &BTreeMap<u64, RiskCellOverride>,
    now_unix: i64,
    carousel_page: Option<usize>,
    language: Language,
) -> (Summary, usize) {
    let (summary, pages, _) = summarize_for_panel(
        input,
        preferences,
        defaults,
        labels,
        risk,
        now_unix,
        carousel_page,
        language,
    );
    (summary, pages)
}

/// In Ball mode the IDs correspond one-to-one to the returned cells. Keep
/// the entire rotation here so the UI can advance without fetching data.
#[allow(clippy::too_many_arguments)]
pub fn summarize_for_panel(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
    risk: &BTreeMap<u64, RiskCellOverride>,
    now_unix: i64,
    carousel_page: Option<usize>,
    language: Language,
) -> (Summary, usize, Vec<u64>) {
    let slots = preferences.slots.clamp(MIN_SLOTS, MAX_SLOTS) as usize;
    let pins = unique_pins(&preferences.pins);

    let mut views: Vec<AccountView> = input
        .accounts
        .iter()
        .filter(|o| {
            preferences.mode != SummaryMode::Ball
                || preferences
                    .provider_layout
                    .includes(o.provider, o.account_id)
        })
        .map(|observation| match risk.get(&observation.account_id) {
            Some(override_) => evaluate_with_risk(observation, override_),
            None => evaluate(observation),
        })
        .collect();
    views.sort_by_key(AccountView::order_key);

    let mut providers: Vec<Provider> = Vec::new();
    for view in &views {
        if !providers.contains(&view.provider) {
            providers.push(view.provider);
        }
    }
    providers.sort_by_key(|provider| provider_rank(*provider));

    // 同服务去重：有告急账号时取最严重账号；否则优先用户指定的默认摘要账号。
    let services: Vec<(Provider, AccountView)> = providers
        .iter()
        .filter_map(|provider| {
            let candidates: Vec<&AccountView> = views
                .iter()
                .filter(|view| view.provider == *provider)
                .collect();
            let any_urgent = candidates.iter().any(|view| view.is_urgent());
            let chosen = if any_urgent {
                candidates.first().copied()
            } else {
                defaults
                    .get(provider)
                    .and_then(|account_id| {
                        candidates
                            .iter()
                            .find(|view| view.account_id == *account_id)
                            .copied()
                    })
                    .or_else(|| candidates.first().copied())
            };
            chosen.map(|view| (*provider, view.clone()))
        })
        .collect();

    let all_urgent: Vec<&AccountView> = views.iter().filter(|view| view.is_urgent()).collect();
    if preferences.mode == SummaryMode::Ball {
        let selected: Vec<&AccountView> = if preferences.provider_layout.mode == ProviderMode::Auto
        {
            all_urgent
                .first()
                .copied()
                .filter(|_| preferences.urgent_first)
                .or_else(|| {
                    smart_order(&services, &pins, &input.active, preferences.urgent_first)
                        .iter()
                        .find_map(|p| services.iter().find(|(k, _)| k == p).map(|(_, v)| v))
                })
                .into_iter()
                .collect()
        } else if !preferences.provider_layout.providers.is_empty() {
            // Keep the scope of saved provider-only layouts until the user edits it.
            services.iter().map(|(_, view)| view).collect()
        } else {
            // Stable positions across refreshes, even for accounts sharing a mark.
            views.sort_by_key(|v| (provider_rank(v.provider), v.account_id));
            views.iter().collect()
        };
        let (cells, ids) = selected
            .into_iter()
            .map(|v| (cell_from_view(v.provider, v), v.account_id))
            .unzip();
        return (
            Summary {
                visible: preferences.visible,
                folded: 0,
                cells,
            },
            1,
            ids,
        );
    }
    let urgent_cell = preferences
        .urgent_first
        .then(|| build_urgent_cell(&all_urgent, &views, labels, language))
        .flatten();
    let urgent_providers: Vec<Provider> = unique_providers(
        &all_urgent
            .iter()
            .map(|view| view.provider)
            .collect::<Vec<_>>(),
    );

    let mut represented: Vec<Provider> = Vec::new();
    if urgent_cell.is_some() {
        represented.extend(urgent_providers.iter().copied());
    }
    let mut cells: Vec<Cell> = urgent_cell.iter().cloned().collect();
    let mut placed: Vec<Provider> = represented.clone();
    let mut pages = 1usize;

    let folded_count = |placed: &[Provider]| {
        services
            .iter()
            .filter(|(provider, _)| !placed.contains(provider))
            .count()
    };

    match preferences.mode {
        SummaryMode::Ball => unreachable!("handled before legacy grouped modes"),
        SummaryMode::Smart => {
            let order = smart_order(&services, &pins, &input.active, preferences.urgent_first);
            place_order(&mut cells, &mut placed, order, &services, slots);
        }
        SummaryMode::Active => {
            let capacity = slots.min(MAX_ACTIVE_SERVICES);
            let has_active = input.active.iter().any(|provider| {
                services
                    .iter()
                    .any(|(candidate, view)| candidate == provider && view.state == DataState::Ok)
            });
            let active: &[Provider] = if has_active { &input.active } else { &[] };
            let order = smart_order(&services, &pins, active, preferences.urgent_first);
            place_order(&mut cells, &mut placed, order, &services, capacity);
        }
        SummaryMode::Fixed => {
            let fixed_valid = (MIN_FIXED_SERVICES..=MAX_FIXED_SERVICES)
                .contains(&preferences.fixed.len())
                && unique_providers(&preferences.fixed).len() == preferences.fixed.len();
            let selected_available = preferences
                .fixed
                .iter()
                .filter(|provider| services.iter().any(|(candidate, _)| candidate == *provider))
                .count();
            if !fixed_valid || selected_available < MIN_FIXED_SERVICES {
                let (zh, en) = if preferences.fixed.is_empty() {
                    (
                        "固定模式：请在设置中选择 2–4 家服务",
                        "Fixed: choose 2–4 services in Settings",
                    )
                } else {
                    (
                        "固定模式：可用服务不足 2 家，请调整选择",
                        "Fixed: fewer than 2 selected services are available; adjust the selection",
                    )
                };
                cells.push(guide_cell(language, zh, en));
            } else {
                let capacity = preferences.fixed.len();
                let order: Vec<Provider> = preferences
                    .fixed
                    .iter()
                    .copied()
                    .filter(|provider| services.iter().any(|(candidate, _)| candidate == provider))
                    .collect();
                place_order(&mut cells, &mut placed, order, &services, capacity);
            }
        }
        SummaryMode::Quiet => {
            cells.clear();
            placed.clear();
            if urgent_cell.is_some() {
                cells.extend(urgent_cell.clone());
                placed.extend(urgent_providers.iter().copied());
            } else if !services.is_empty() {
                cells.push(Cell {
                    mark: QUIET_DOT_MARK.to_owned(),
                    text: String::new(),
                    percent: None,
                    tone: Tone::Gray,
                });
            }
        }
        SummaryMode::DotMatrix => {
            // Multiple urgent accounts share one badge. Each remaining service gets a ring.
            for (provider, view) in &services {
                if !placed.contains(provider) {
                    placed.push(*provider);
                    cells.push(cell_from_view(*provider, view));
                }
            }
        }
        SummaryMode::Carousel => {
            let capacity = slots.min(2);
            let remaining_capacity = capacity.saturating_sub(usize::from(urgent_cell.is_some()));
            let is_eligible = |provider: Provider| {
                services.iter().any(|(candidate, view)| {
                    *candidate == provider && view.state == DataState::Ok && !view.is_urgent()
                })
            };
            let mut candidates: Vec<Provider> = Vec::new();
            for provider in &pins {
                if is_eligible(*provider) && !candidates.contains(provider) {
                    candidates.push(*provider);
                }
            }
            if preferences.carousel_all {
                let mut rest: Vec<&(Provider, AccountView)> = services
                    .iter()
                    .filter(|(provider, view)| {
                        view.state == DataState::Ok
                            && !view.is_urgent()
                            && !candidates.contains(provider)
                    })
                    .collect();
                rest.sort_by_key(|(provider, view)| {
                    (
                        view.last_success_unix.unwrap_or(-1).saturating_neg(),
                        provider_rank(*provider),
                    )
                });
                for (provider, _) in rest {
                    candidates.push(*provider);
                }
            }
            if candidates.is_empty() {
                if urgent_cell.is_some() {
                    // 告急格固定，其他候选全部告急时没有可轮换项，保持稳定。
                } else if services.is_empty() {
                    cells.clear();
                } else {
                    let (zh, en) = if !preferences.carousel_all && pins.is_empty() {
                        ("轮播：请先置顶服务", "Carousel: pin a service first")
                    } else if !preferences.carousel_all {
                        (
                            "轮播：置顶服务暂无正常状态",
                            "Carousel: pinned services have no normal reading",
                        )
                    } else {
                        (
                            "轮播：暂无状态正常的服务",
                            "Carousel: no service with a normal reading",
                        )
                    };
                    cells.clear();
                    placed.clear();
                    cells.push(guide_cell(language, zh, en));
                }
            } else {
                let total = candidates.len();
                let page_size = remaining_capacity.max(1).min(total);
                pages = total.div_ceil(page_size).max(1);
                let interval = i64::from(
                    preferences
                        .carousel_seconds
                        .clamp(MIN_CAROUSEL_SECONDS, MAX_CAROUSEL_SECONDS),
                );
                let page = carousel_page.map(|page| page % pages).unwrap_or_else(|| {
                    ((now_unix.div_euclid(interval)).rem_euclid(pages as i64)) as usize
                });
                let start = page * page_size;
                for provider in candidates.iter().skip(start).take(page_size) {
                    if cells.len() >= capacity {
                        break;
                    }
                    if placed.contains(provider) {
                        continue;
                    }
                    if let Some((_, view)) =
                        services.iter().find(|(candidate, _)| candidate == provider)
                    {
                        placed.push(*provider);
                        cells.push(cell_from_view(*provider, view));
                    }
                }
            }
        }
    }

    let folded = if matches!(preferences.mode, SummaryMode::Quiet) {
        0
    } else {
        folded_count(&placed)
    };

    (
        Summary {
            cells,
            folded,
            visible: preferences.visible,
        },
        pages,
        Vec::new(),
    )
}

/// 当前偏好下轮播的总页数；非轮播或候选不足时为 1。
pub fn carousel_page_count(
    input: &SummaryInput,
    preferences: &Preferences,
    defaults: &BTreeMap<Provider, u64>,
    labels: &BTreeMap<u64, String>,
    risk: &BTreeMap<u64, RiskCellOverride>,
) -> usize {
    summarize_with_risk_at_page_lang(
        input,
        preferences,
        defaults,
        labels,
        risk,
        0,
        Some(0),
        Language::ZhCn,
    )
    .1
}
