//! 任务栏摘要命令、独立原子偏好与本地摘要构建。
//!
//! 只读取本地配置、缓存快照与 Claude 本地样本，不联网、不读取凭据，
//! 也不展示别名或密钥。偏好保存在独立的 `summary.json`，缺失或损坏时
//! 回退默认值（可见、三格抢位、告急优先、无置顶）。

use agentmochi_adapters::{BalanceMetric, Decimal};
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::{Account, Provider},
    settings::{Settings, SettingsStore},
    summary::{
        AccountObservation, DataState, MAX_CAROUSEL_SECONDS, MAX_FIXED_SERVICES, MAX_PINS,
        MIN_CAROUSEL_SECONDS, MIN_FIXED_SERVICES, Preferences, Summary, SummaryInput, SummaryMode,
        Value, parse_provider_name, summarize_with_context,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::{
    cache::{self, SnapshotStatus, provider_segment},
    claude::{ClaudeSample, load_claude_sample},
    report::{CliMetric, SafeMetric},
};

const PREFERENCES_SCHEMA_VERSION: u32 = 1;
const PREFERENCES_FILE: &str = "summary.json";
const MAX_PREFERENCES_BYTES: usize = 16 * 1024;

pub const SUMMARY_USAGE: &str = "用法：agentmochi summary show | hide | slots <2|3> | pins [服务名...最多 2 个] | urgent <on|off> | mode <ball|smart|quiet|fixed|dots|carousel|active> | fixed [服务名...2–4 个] | carousel <pinned|all|interval 3–60> | active-window <秒> | activity authorize <服务名> <绝对路径> | activity revoke <服务名> | activity status [--json]";

/// 摘要命令错误，只包含固定中文提示，不回显任意输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryError {
    Usage,
    Slots,
    TooManyPins,
    DuplicatePin,
    UnknownService,
    Mode,
    FixedCount,
    DuplicateFixed,
    CarouselScope,
    CarouselInterval,
    ActiveWindow,
    Activity,
    Io,
}

impl fmt::Display for SummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => write!(f, "{SUMMARY_USAGE}"),
            Self::Slots => write!(f, "格数只能是 2 或 3"),
            Self::TooManyPins => write!(f, "最多置顶两家服务"),
            Self::DuplicatePin => write!(f, "置顶服务不能重复"),
            Self::UnknownService => {
                write!(f, "未知服务名；运行 agentmochi providers 查看可用名称")
            }
            Self::Mode => write!(
                f,
                "显示模式只能是 smart、quiet、fixed、dots（dot_matrix）、carousel 或 active"
            ),
            Self::FixedCount => write!(f, "固定模式需要选择 2–4 家服务，留空可清空选择"),
            Self::DuplicateFixed => write!(f, "固定模式服务不能重复"),
            Self::CarouselScope => write!(f, "轮播范围只能是 pinned 或 all"),
            Self::CarouselInterval => write!(f, "轮播间隔只能是 3–60 秒"),
            Self::ActiveWindow => write!(f, "活跃过期窗口只能是 1–86400 秒"),
            Self::Activity => write!(f, "活跃检测命令无效；请查看 agentmochi summary 帮助"),
            Self::Io => write!(f, "无法写入本地偏好"),
        }
    }
}

impl Error for SummaryError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreferencesFile {
    schema_version: u32,
    visible: bool,
    slots: u8,
    pins: Vec<Provider>,
    urgent_first: bool,
    #[serde(default)]
    mode: SummaryMode,
    #[serde(default, alias = "fixed_services")]
    fixed: Vec<Provider>,
    #[serde(default, alias = "carousel_include_all")]
    carousel_all: bool,
    #[serde(
        default = "default_carousel_seconds",
        alias = "carousel_interval",
        alias = "carousel_interval_seconds"
    )]
    carousel_seconds: u32,
    #[serde(
        default = "default_active_window_seconds",
        alias = "activity_window_seconds",
        alias = "active_window"
    )]
    active_window_seconds: u32,
}

fn default_carousel_seconds() -> u32 {
    agentmochi_core::summary::DEFAULT_CAROUSEL_SECONDS
}

fn default_active_window_seconds() -> u32 {
    agentmochi_core::summary::DEFAULT_ACTIVE_WINDOW_SECONDS
}

impl PreferencesFile {
    fn valid(&self) -> bool {
        self.schema_version == PREFERENCES_SCHEMA_VERSION && self.to_preferences().validate()
    }

    fn to_preferences(&self) -> Preferences {
        Preferences {
            visible: self.visible,
            slots: self.slots,
            pins: self.pins.clone(),
            urgent_first: self.urgent_first,
            mode: self.mode,
            fixed: self.fixed.clone(),
            carousel_all: self.carousel_all,
            carousel_seconds: self.carousel_seconds,
            active_window_seconds: self.active_window_seconds,
        }
    }
}

fn preferences_path(root: &Path) -> PathBuf {
    root.join(PREFERENCES_FILE)
}

/// 读取本地偏好。只有文件缺失才使用默认可见；已存在但读失败、损坏或
/// 字段越界时回退为安全隐藏，避免用户隐藏后意外曝光。
pub fn load_preferences(root: &Path) -> Preferences {
    let file = match fs::File::open(preferences_path(root)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Preferences {
                mode: SummaryMode::Ball,
                ..Preferences::default()
            };
        }
        Err(_) => return hidden_default(),
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_PREFERENCES_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_PREFERENCES_BYTES
    {
        return hidden_default();
    }
    let Ok(stored) = serde_json::from_slice::<PreferencesFile>(&bytes) else {
        return hidden_default();
    };
    if !stored.valid() {
        return hidden_default();
    }
    stored.to_preferences()
}

fn hidden_default() -> Preferences {
    Preferences {
        visible: false,
        ..Preferences::default()
    }
}

use agentmochi_core::config::atomic_write;

/// 原子写入独立偏好文件，与 `config.json` 互不影响。
pub fn save_preferences(root: &Path, preferences: &Preferences) -> io::Result<()> {
    let stored = PreferencesFile {
        schema_version: PREFERENCES_SCHEMA_VERSION,
        visible: preferences.visible,
        slots: preferences.slots,
        pins: preferences.pins.clone(),
        urgent_first: preferences.urgent_first,
        mode: preferences.mode,
        fixed: preferences.fixed.clone(),
        carousel_all: preferences.carousel_all,
        carousel_seconds: preferences.carousel_seconds,
        active_window_seconds: preferences.active_window_seconds,
    };
    if !stored.valid() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "preferences"));
    }
    let bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "preferences"))?;
    atomic_write(&preferences_path(root), &bytes)
}

/// 解析 `providers` 列出的服务名。
pub fn parse_service(name: &str) -> Option<Provider> {
    parse_provider_name(name)
}

/// 执行 `summary` 子命令并返回提示文本。
pub fn run_command(root: &Path, args: &[&str]) -> Result<String, SummaryError> {
    let mut preferences = load_preferences(root);
    let mut save = true;
    let message = match args {
        ["show"] => {
            preferences.visible = true;
            "任务栏摘要已显示".to_owned()
        }
        ["hide"] => {
            preferences.visible = false;
            "任务栏摘要已隐藏".to_owned()
        }
        ["slots", value] => {
            let slots = match *value {
                "2" => 2u8,
                "3" => 3u8,
                _ => return Err(SummaryError::Slots),
            };
            preferences.slots = slots;
            format!("任务栏摘要格数已设为 {slots}")
        }
        ["pins", names @ ..] => {
            if names.len() > MAX_PINS {
                return Err(SummaryError::TooManyPins);
            }
            let mut pins: Vec<Provider> = Vec::new();
            for name in names {
                let provider = parse_service(name).ok_or(SummaryError::UnknownService)?;
                if pins.contains(&provider) {
                    return Err(SummaryError::DuplicatePin);
                }
                pins.push(provider);
            }
            let message = if pins.is_empty() {
                "已清空置顶".to_owned()
            } else {
                let order: Vec<&str> = pins
                    .iter()
                    .map(|provider| provider_segment(*provider))
                    .collect();
                format!("置顶顺序：{}", order.join("、"))
            };
            preferences.pins = pins;
            message
        }
        ["urgent", "on"] => {
            preferences.urgent_first = true;
            "告急优先已开启".to_owned()
        }
        ["urgent", "off"] => {
            preferences.urgent_first = false;
            "告急优先已关闭".to_owned()
        }
        ["mode", value] => {
            let mode = SummaryMode::parse(value).ok_or(SummaryError::Mode)?;
            preferences.mode = mode;
            format!("任务栏显示模式已设为 {}", mode.code())
        }
        ["fixed", names @ ..] => {
            if names.is_empty() {
                preferences.fixed.clear();
                "已清空固定模式选择".to_owned()
            } else {
                if !(MIN_FIXED_SERVICES..=MAX_FIXED_SERVICES).contains(&names.len()) {
                    return Err(SummaryError::FixedCount);
                }
                let mut fixed: Vec<Provider> = Vec::new();
                for name in names {
                    let provider = parse_service(name).ok_or(SummaryError::UnknownService)?;
                    if fixed.contains(&provider) {
                        return Err(SummaryError::DuplicateFixed);
                    }
                    fixed.push(provider);
                }
                let order: Vec<&str> = fixed
                    .iter()
                    .map(|provider| provider_segment(*provider))
                    .collect();
                preferences.fixed = fixed;
                format!("固定模式顺序：{}", order.join("、"))
            }
        }
        ["carousel", "pinned"] | ["carousel-scope", "pinned"] => {
            preferences.carousel_all = false;
            "轮播范围已设为仅置顶".to_owned()
        }
        ["carousel", "all"] | ["carousel-scope", "all"] => {
            preferences.carousel_all = true;
            "轮播范围已设为全部正常服务".to_owned()
        }
        ["carousel", "interval", value] | ["carousel-interval", value] => {
            let seconds = value
                .parse::<u32>()
                .map_err(|_| SummaryError::CarouselInterval)?;
            if !(MIN_CAROUSEL_SECONDS..=MAX_CAROUSEL_SECONDS).contains(&seconds) {
                return Err(SummaryError::CarouselInterval);
            }
            preferences.carousel_seconds = seconds;
            format!("轮播间隔已设为 {seconds} 秒")
        }
        ["active-window", value] => {
            let seconds = value
                .parse::<u32>()
                .map_err(|_| SummaryError::ActiveWindow)?;
            if !(agentmochi_core::summary::MIN_ACTIVE_WINDOW_SECONDS
                ..=agentmochi_core::summary::MAX_ACTIVE_WINDOW_SECONDS)
                .contains(&seconds)
            {
                return Err(SummaryError::ActiveWindow);
            }
            preferences.active_window_seconds = seconds;
            format!("活跃过期窗口已设为 {seconds} 秒")
        }
        ["activity", "authorize" | "enable" | "add", service, path] => {
            save = false;
            let provider = parse_service(service).ok_or(SummaryError::UnknownService)?;
            crate::activity::authorize(root, provider, path).map_err(|_| SummaryError::Activity)?
        }
        ["activity", "revoke" | "disable" | "off", service] => {
            save = false;
            let provider = parse_service(service).ok_or(SummaryError::UnknownService)?;
            crate::activity::revoke(root, provider).map_err(|_| SummaryError::Activity)?
        }
        ["activity", "status"] => {
            save = false;
            format_activity_status(&crate::activity::status(
                root,
                &preferences,
                crate::quota::now_unix(),
            ))
        }
        ["activity", "status", "--json"] => {
            save = false;
            serde_json::to_string_pretty(&crate::activity::status(
                root,
                &preferences,
                crate::quota::now_unix(),
            ))
            .map_err(|_| SummaryError::Io)?
        }
        _ => return Err(SummaryError::Usage),
    };
    if save {
        save_preferences(root, &preferences).map_err(|_| SummaryError::Io)?;
    }
    Ok(message)
}

fn format_activity_status(status: &crate::activity::ActivityStatus) -> String {
    let authorized = if status.authorized.is_empty() {
        "无".to_owned()
    } else {
        status
            .authorized
            .iter()
            .map(|provider| provider_segment(*provider))
            .collect::<Vec<_>>()
            .join("、")
    };
    let active = if status.active.is_empty() {
        "无".to_owned()
    } else {
        status
            .active
            .iter()
            .map(|provider| provider_segment(*provider))
            .collect::<Vec<_>>()
            .join("、")
    };
    format!(
        "活跃检测：过期窗口 {} 秒；已授权日志服务：{}；当前活跃服务：{}",
        status.window_seconds, authorized, active
    )
}

/// 读取本地配置、缓存快照与偏好生成摘要；不联网、不读取凭据、不写文件。
pub fn build_summary(root: &Path, now_unix: i64) -> Summary {
    let preferences = load_preferences(root);
    let settings = SettingsStore::new(root).load_or_default();
    build_summary_with_settings(root, now_unix, &preferences, &settings)
}

/// 使用已读取的偏好与设置生成摘要，供托盘摘要线程复用同一份本地读取。
pub fn build_summary_with_settings(
    root: &Path,
    now_unix: i64,
    preferences: &Preferences,
    settings: &Settings,
) -> Summary {
    if !preferences.visible {
        // 隐藏时不读取配置与快照，直接返回空视图。
        return Summary {
            visible: false,
            ..Summary::default()
        };
    }
    let store = ConfigStore::new(root);
    let Ok(config) = store.load() else {
        return summarize_with_context(
            &SummaryInput::default(),
            preferences,
            &settings.default_map(),
            &std::collections::BTreeMap::new(),
        );
    };
    let locals = local_accounts(root, &config, now_unix);
    crate::risk::summary_with_risk(root, &config, &locals, preferences, settings, now_unix).0
}

/// 以当前时间生成摘要。
pub fn current_summary(root: &Path) -> Summary {
    build_summary(root, crate::quota::now_unix())
}

pub(crate) fn summary_input_from_locals_with_active(
    locals: &[LocalAccount],
    active: Vec<Provider>,
) -> SummaryInput {
    SummaryInput {
        accounts: locals
            .iter()
            .map(|local| local.observation.clone())
            .collect(),
        active,
    }
}

/// 单账号本地读取结果：摘要与面板明细共用同一批读取，避免两次读数不一致。
pub(crate) enum LocalData {
    Snapshot(cache::Snapshot),
    Claude(ClaudeSample),
    None,
}

pub(crate) struct LocalAccount {
    pub(crate) account: Account,
    pub(crate) data: LocalData,
    pub(crate) observation: AccountObservation,
}

fn read_local(root: &Path, account: &Account) -> LocalData {
    match account.provider {
        Provider::ClaudeCode => match load_claude_sample(root, account.id) {
            Some(sample) => LocalData::Claude(sample),
            None => LocalData::None,
        },
        Provider::Deepseek
        | Provider::Kimi
        | Provider::Openrouter
        | Provider::Glm
        | Provider::GithubCopilot => {
            match cache::read_snapshot(root, account.provider, account.id) {
                Some(snapshot) => LocalData::Snapshot(snapshot),
                None => LocalData::None,
            }
        }
        Provider::Codex | Provider::Cursor | Provider::Siliconflow => LocalData::None,
    }
}

/// 一次读取全部已启用账号的本地配置与快照/样本；不联网、不读取凭据、不写文件。
pub(crate) fn local_accounts(root: &Path, config: &Config, now_unix: i64) -> Vec<LocalAccount> {
    let mut accounts: Vec<&Account> = config
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .collect();
    accounts.sort_by_key(|account| account.id);
    accounts
        .into_iter()
        .map(|account| {
            let data = read_local(root, account);
            let observation = observe_local(account, config.refresh_seconds, now_unix, &data);
            LocalAccount {
                account: account.clone(),
                data,
                observation,
            }
        })
        .collect()
}

// This single explicit query belongs only to the interactive tray process.
// Never feed it to status, history, activity tracking or scheduled refresh.
struct SessionQuota {
    root: PathBuf,
    account: Account,
    expires: i64,
    snapshot: cache::Snapshot,
}
static SESSION: std::sync::Mutex<Option<SessionQuota>> = std::sync::Mutex::new(None);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionReading {
    account: Account,
    observed: i64,
    expires: i64,
    metrics: Vec<SafeMetric>,
}

pub(crate) fn encode_session(
    account: &Account,
    result: &crate::quota::QuotaOutput,
) -> Option<String> {
    if account.provider != Provider::Codex
        || result.provider != account.provider
        || account.id != result.account_id
        || account.alias != result.alias
        || !account.enabled
        || result.status != "ok"
        || result.stale
    {
        return None;
    }
    let mut metrics = crate::report::quota_metrics(&result.details);
    metrics.extend(crate::report::codex_credits_metrics(&result.credits));
    let reading = SessionReading {
        account: account.clone(),
        observed: result.observed_at_unix?,
        expires: result.expires_at_unix?,
        metrics,
    };
    serde_json::to_string(&reading)
        .ok()
        .filter(|s| s.len() <= 14 * 1024)
}

/// Validate before accepting the ephemeral reply. apply_session checks the exact
/// enabled account against the live configuration on the summary worker.
pub(crate) fn accept_session(root: &Path, body: &str, now: i64) -> bool {
    let Ok(r) = serde_json::from_str::<SessionReading>(body) else {
        return false;
    };
    if r.account.provider != Provider::Codex
        || !r.account.enabled
        || r.account.id == 0
        || !agentmochi_core::accounts::validate_alias(&r.account.alias)
        || r.observed > now
        || r.expires <= now
        || r.expires.saturating_sub(r.observed) > 172_800
        || r.metrics.is_empty()
        || r.metrics.len() > crate::report::MAX_METRICS
        || r.metrics
            .iter()
            .any(|m| !matches!(m, SafeMetric::Cli(_)) || !cache::valid_metric(m))
    {
        return false;
    }
    let Ok(mut slot) = SESSION.lock() else {
        return false;
    };
    *slot = Some(SessionQuota {
        root: root.into(),
        account: r.account,
        expires: r.expires,
        snapshot: cache::Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(r.observed),
            last_attempt_unix: r.observed,
            metrics: r.metrics,
        },
    });
    true
}

pub fn set_session_quota(
    root: &Path,
    result: crate::quota::QuotaOutput,
) -> Result<(), &'static str> {
    if result.provider != Provider::Codex || result.status != "ok" {
        return Err("未取得 Codex 额度，请检查登录状态");
    }
    let observed = result.observed_at_unix.ok_or("缺少采样时间")?;
    let expires = result.expires_at_unix.ok_or("缺少过期时间")?;
    let mut metrics = crate::report::quota_metrics(&result.details);
    metrics.extend(crate::report::codex_credits_metrics(&result.credits));
    let snapshot = cache::Snapshot {
        status: SnapshotStatus::Ok,
        last_success_unix: Some(observed),
        last_attempt_unix: observed,
        metrics,
    };
    let account = Account {
        id: result.account_id,
        alias: result.alias,
        provider: Provider::Codex,
        enabled: true,
    };
    *SESSION.lock().map_err(|_| "无法设置临时额度")? = Some(SessionQuota {
        root: root.into(),
        account,
        expires,
        snapshot,
    });
    Ok(())
}
pub(crate) fn apply_session(
    root: &Path,
    locals: &mut [LocalAccount],
    now: i64,
    refresh: u32,
) -> i64 {
    let Ok(mut slot) = SESSION.lock() else {
        return 0;
    };
    let Some(session) = slot.as_ref() else {
        return 0;
    };
    if root != session.root {
        return 0;
    }
    let target = locals.iter_mut().find(|l| l.account == session.account);
    let Some(local) =
        target.filter(|_| now < session.expires && now >= session.snapshot.last_attempt_unix)
    else {
        *slot = None;
        return 0;
    };
    local.data = LocalData::Snapshot(session.snapshot.clone());
    local.observation = observe_local(&local.account, refresh, now, &local.data);
    session.expires
}

fn observe_local(
    account: &Account,
    refresh_seconds: u32,
    now_unix: i64,
    data: &LocalData,
) -> AccountObservation {
    match data {
        LocalData::Claude(sample) => observe_claude(account, refresh_seconds, now_unix, sample),
        LocalData::Snapshot(snapshot) => {
            observe_snapshot(account, refresh_seconds, now_unix, snapshot)
        }
        LocalData::None => unknown(account),
    }
}

fn unknown(account: &Account) -> AccountObservation {
    AccountObservation {
        provider: account.provider,
        account_id: account.id,
        state: DataState::Unknown,
        values: Vec::new(),
        last_success_unix: None,
    }
}

/// Claude 只读本地样本；过期窗口不参与，样本超过两个周期未更新视为过期。
fn observe_claude(
    account: &Account,
    refresh_seconds: u32,
    now_unix: i64,
    sample: &ClaudeSample,
) -> AccountObservation {
    let stale = now_unix
        > sample
            .observed_at_unix
            .saturating_add(i64::from(refresh_seconds).saturating_mul(2));
    let values: Vec<Value> = sample
        .windows
        .iter()
        .filter(|window| !window.reset_at_unix.is_some_and(|reset| reset <= now_unix))
        .filter_map(|window| window.remaining_percent().map(Value::Percent))
        .collect();
    let state = if values.is_empty() {
        DataState::Unknown
    } else if stale {
        DataState::Stale
    } else {
        DataState::Ok
    };
    AccountObservation {
        provider: account.provider,
        account_id: account.id,
        state,
        values,
        last_success_unix: Some(sample.observed_at_unix),
    }
}

/// 余额与 GLM 读取本地缓存快照；错误与首次缺凭据属未知，曾成功后授权失效属紧急。
fn observe_snapshot(
    account: &Account,
    refresh_seconds: u32,
    now_unix: i64,
    snapshot: &cache::Snapshot,
) -> AccountObservation {
    let values: Vec<Value> = snapshot
        .metrics
        .iter()
        .filter_map(|metric| metric_value(metric, now_unix))
        .collect();
    let state = match snapshot.status {
        SnapshotStatus::Ok => {
            if cache::is_stale(
                snapshot.last_success_unix.unwrap_or(0),
                refresh_seconds,
                now_unix,
            ) {
                DataState::Stale
            } else {
                DataState::Ok
            }
        }
        SnapshotStatus::NeedsAuth => {
            if snapshot.last_success_unix.is_some() {
                DataState::AuthFailed
            } else {
                DataState::Unknown
            }
        }
        SnapshotStatus::Error => DataState::Unknown,
    };
    AccountObservation {
        provider: account.provider,
        account_id: account.id,
        state,
        values,
        last_success_unix: snapshot.last_success_unix,
    }
}

/// 把单个安全指标转为摘要值。GLM 原始 percentage 方向未实测，不推算剩余。
pub(crate) fn metric_value(metric: &SafeMetric, now_unix: i64) -> Option<Value> {
    match metric {
        SafeMetric::Balance(BalanceMetric::Balance(amount)) => {
            amount.available.map(|value| Value::Amount {
                currency: amount.currency.code().to_owned(),
                amount: value,
            })
        }
        SafeMetric::Balance(BalanceMetric::KeyLimit(info)) => {
            let currency = info.currency.code().to_owned();
            let remaining = info.remaining?;
            if let Some(limit) = info.limit.filter(|limit| *limit > Decimal::ZERO) {
                // 明确正分母才计算百分比：先饱和边界，再计算中间范围，checked 失败不崩溃。
                let percent = if remaining >= limit {
                    Decimal::ONE_HUNDRED
                } else if remaining <= Decimal::ZERO {
                    Decimal::ZERO
                } else {
                    let ratio = remaining
                        .checked_div(limit)
                        .and_then(|ratio| ratio.checked_mul(Decimal::ONE_HUNDRED));
                    match ratio {
                        Some(value) if value > Decimal::ZERO => {
                            value.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED)
                        }
                        // 正数中间值舍入为 0 时保持极小正值，不等同耗尽。
                        _ => Decimal::new(1, 28),
                    }
                };
                return Some(Value::Percent(percent));
            }
            Some(Value::Amount {
                currency,
                amount: remaining,
            })
        }
        SafeMetric::Balance(BalanceMetric::Credits(info)) => {
            info.remaining.map(|value| Value::Amount {
                currency: info.currency.code().to_owned(),
                amount: value,
            })
        }
        SafeMetric::Glm(_) => None,
        SafeMetric::Copilot(limit) => {
            if limit.unlimited {
                Some(Value::Unlimited)
            } else {
                limit
                    .remaining_percentage
                    .map(|value| Value::Percent(value.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED)))
            }
        }
        SafeMetric::Cli(CliMetric::Quota {
            remaining_percent,
            used_percent,
            expired,
            reset_at_unix,
            ..
        }) => {
            if *expired == Some(true) || reset_at_unix.is_some_and(|reset| reset <= now_unix) {
                return None;
            }
            let remaining = remaining_percent
                .or_else(|| used_percent.and_then(|used| Decimal::ONE_HUNDRED.checked_sub(used)))?;
            Some(Value::Percent(
                remaining.clamp(Decimal::ZERO, Decimal::ONE_HUNDRED),
            ))
        }
        SafeMetric::Cli(CliMetric::CodexCredits { balance, .. }) => {
            balance.map(|amount| Value::Amount {
                currency: String::new(),
                amount,
            })
        }
    }
}

#[cfg(all(test, windows))]
mod sharing_tests {
    use super::*;
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};
    #[test]
    fn a_short_windows_read_lock_does_not_drop_a_pin_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut prefs = Preferences {
            pins: vec![Provider::Kimi, Provider::Deepseek],
            ..Default::default()
        };
        save_preferences(root, &prefs).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, intentionally no FILE_SHARE_DELETE.
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(preferences_path(root))
            .unwrap();
        let reader = thread::spawn(move || {
            thread::sleep(Duration::from_millis(45));
            drop(file)
        });
        prefs.pins.remove(0);
        let written = save_preferences(root, &prefs);
        reader.join().unwrap();
        written.unwrap();
        assert_eq!(load_preferences(root).pins, prefs.pins);
    }
}
