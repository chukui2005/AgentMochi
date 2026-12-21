//! 任务栏摘要：纯排序、格式化、告急阈值与折叠计数。
//!
//! 只依赖领域模型与十进制值，不读文件、不联网、不启动线程；CLI、托盘与
//! 离线测试共用同一份计算。排序先比较原值再格式化，金额按两位有效数字显示，
//! 未知、过期与首次缺凭据一律灰色且不抢位；可用服务占位后仍有空位时才补未知。

use crate::model::Provider;
use rust_decimal::{Decimal, RoundingStrategy};
use std::collections::BTreeMap;

/// 默认可见格数，也是最大格数。
pub const DEFAULT_SLOTS: u8 = 3;
pub const MIN_SLOTS: u8 = 2;
pub const MAX_SLOTS: u8 = 3;
/// 最多置顶两家服务。
pub const MAX_PINS: usize = 2;
/// 剩余比例默认阈值：≤20% 警告、≤5% 紧急、≤0 耗尽。
pub const URGENT_BELOW_OR_EQUAL_PERCENT: u32 = 20;
pub const EMERGENCY_BELOW_OR_EQUAL_PERCENT: u32 = 5;
/// 高于此值为绿，20 至 50 为黄，低于 20 为红；20% 仍为黄色但带告急符号。
pub const GREEN_ABOVE_PERCENT: u32 = 50;
/// 多项告急合并格的标记。
pub const URGENT_MARK: &str = "!";
/// 曾成功后授权失效的固定文案；不把旧读数当作当前值。
pub const AUTH_REQUIRED_TEXT: &str = "!授权失效";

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

/// 任务栏偏好；默认可见、三格抢位、告急优先、无置顶。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub visible: bool,
    pub slots: u8,
    pub pins: Vec<Provider>,
    pub urgent_first: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            visible: true,
            slots: DEFAULT_SLOTS,
            pins: Vec::new(),
            urgent_first: true,
        }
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

/// 原创短服务标记，不使用厂商全名或 logo。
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

fn provider_rank(provider: Provider) -> u8 {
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
    let slots = preferences.slots.clamp(MIN_SLOTS, MAX_SLOTS) as usize;
    let pins = unique_pins(&preferences.pins);

    let mut views: Vec<AccountView> = input
        .accounts
        .iter()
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

    let mut represented: Vec<Provider> = Vec::new();
    let mut cells: Vec<Cell> = Vec::new();

    // 告急优先：先占告急格，并移除已代表的服务。
    if preferences.urgent_first {
        let urgent: Vec<&AccountView> = views.iter().filter(|view| view.is_urgent()).collect();
        if !urgent.is_empty() {
            for view in &urgent {
                if !represented.contains(&view.provider) {
                    represented.push(view.provider);
                }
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
                    text: format!("{} 个告急", urgent.len()),
                    percent: None,
                    tone: Tone::Red,
                }
            };
            cells.push(cell);
        }
    }

    // 活跃（4.5 预留）> 置顶 > 可用服务 > 未知/过期/失败补位。
    let mut order: Vec<Provider> = Vec::new();
    for provider in &input.active {
        if services
            .iter()
            .any(|(candidate, view)| candidate == provider && view.state == DataState::Ok)
            && !order.contains(provider)
        {
            order.push(*provider);
        }
    }
    for provider in &pins {
        if !order.contains(provider) {
            order.push(*provider);
        }
    }
    let mut available: Vec<&(Provider, AccountView)> = services
        .iter()
        .filter(|(_, view)| view.state == DataState::Ok)
        .collect();
    if preferences.urgent_first {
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
    for (provider, _) in &available {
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

    let mut placed: Vec<Provider> = represented.clone();
    for provider in order {
        if cells.len() >= slots {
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
        cells.push(Cell {
            mark: provider_mark(provider).to_owned(),
            text: view.text.clone(),
            percent: view.percent,
            tone: view.tone,
        });
    }

    let folded = services
        .iter()
        .filter(|(provider, _)| !placed.contains(provider))
        .count();

    Summary {
        cells,
        folded,
        visible: preferences.visible,
    }
}
