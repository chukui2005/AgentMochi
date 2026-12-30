//! 任务栏摘要命令、独立原子偏好与本地摘要构建。
//!
//! 只读取本地配置、缓存快照与 Claude 本地样本，不联网、不读取凭据，
//! 也不展示别名或密钥。偏好保存在独立的 `summary.json`，缺失时默认显示单球。
//! 发现已存在但无效的偏好文件时安全隐藏。

use agentmochi_adapters::{BalanceMetric, Decimal};
use agentmochi_core::{
    config::{Config, ConfigStore},
    model::{Account, Provider},
    settings::{Settings, SettingsStore},
    summary::{
        AccountObservation, DataState, IndicatorStyle, MAX_PINS, Preferences, Summary,
        SummaryInput, SummaryMode, Value, parse_provider_name, summarize_with_context,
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
// v0.1.0 rejects extra fields in summary.json and hides the entire entry.
// Keep the appearance separate so either executable can still start at login.
pub(crate) const INDICATOR_FILE: &str = "indicator-style.json";
const MAX_PREFERENCES_BYTES: usize = 16 * 1024;

use agentmochi_core::summary::ProviderLayout;

// Keep the original string for default layouts. The expanded form shares
// the existing settings transaction and its rollback with the visual style.
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum IndicatorFile {
    Style(IndicatorStyle),
    Custom {
        style: IndicatorStyle,
        layout: ProviderLayout,
    },
}

pub const SUMMARY_USAGE: &str = "用法：agentmochi summary show | hide | pins [服务名...最多 2 个] | urgent <on|off> | active-window <秒> | activity authorize <服务名> <绝对路径> | activity revoke <服务名> | activity status [--json]";

/// 摘要命令错误，只包含固定中文提示，不回显任意输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryError {
    Usage,
    TooManyPins,
    DuplicatePin,
    UnknownService,
    ActiveWindow,
    Activity,
    Io,
}

impl fmt::Display for SummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => write!(f, "{SUMMARY_USAGE}"),
            Self::TooManyPins => write!(f, "最多置顶两家服务"),
            Self::DuplicatePin => write!(f, "置顶服务不能重复"),
            Self::UnknownService => {
                write!(f, "未知服务名；运行 agentmochi providers 查看可用名称")
            }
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
            indicator_style: IndicatorStyle::Ring,
            provider_layout: ProviderLayout::default(),
            // Decode old names strictly but never reinstate a retired layout.
            mode: SummaryMode::Ball,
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
    let mut prefs = stored.to_preferences();
    if let Ok(Some(bytes)) = read_indicator(root) {
        match serde_json::from_slice::<IndicatorFile>(&bytes) {
            Ok(IndicatorFile::Style(style)) => prefs.indicator_style = style,
            Ok(IndicatorFile::Custom { style, layout }) if layout.validate() => {
                prefs.indicator_style = style;
                prefs.provider_layout = layout;
            }
            _ => {}
        }
    }
    prefs
}

pub(crate) fn read_indicator(root: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(root.join(INDICATOR_FILE)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_PREFERENCES_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PREFERENCES_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "indicator style",
        ));
    }
    Ok(Some(bytes))
}

fn hidden_default() -> Preferences {
    Preferences {
        visible: false,
        mode: SummaryMode::Ball,
        ..Preferences::default()
    }
}

use agentmochi_core::config::atomic_write;

fn encode_selection(preferences: &Preferences) -> io::Result<Vec<u8>> {
    let stored = PreferencesFile {
        schema_version: PREFERENCES_SCHEMA_VERSION,
        visible: preferences.visible,
        slots: preferences.slots,
        pins: preferences.pins.clone(),
        urgent_first: preferences.urgent_first,
        mode: SummaryMode::Ball,
        fixed: preferences.fixed.clone(),
        carousel_all: preferences.carousel_all,
        carousel_seconds: preferences.carousel_seconds,
        active_window_seconds: preferences.active_window_seconds,
    };
    if !stored.valid() || !preferences.provider_layout.validate() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "preferences"));
    }
    serde_json::to_vec_pretty(&stored)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "preferences"))
}

// Visibility and pin commands must still work when the style file is locked.
pub(crate) fn save_selection(root: &Path, preferences: &Preferences) -> io::Result<()> {
    atomic_write(&preferences_path(root), &encode_selection(preferences)?)
}

pub fn save_preferences(root: &Path, preferences: &Preferences) -> io::Result<()> {
    let bytes = encode_selection(preferences)?;
    let previous = read_indicator(root)?;
    let layout = &preferences.provider_layout;
    let style = serde_json::to_vec(&if layout.is_default() {
        IndicatorFile::Style(preferences.indicator_style)
    } else {
        IndicatorFile::Custom {
            style: preferences.indicator_style,
            layout: layout.clone(),
        }
    })?;
    let changed = match &previous {
        None => !layout.is_default() || preferences.indicator_style != IndicatorStyle::Ring,
        Some(b) => *b != style,
    };
    let path = root.join(INDICATOR_FILE);
    if changed {
        atomic_write(&path, &style)?;
    }
    // Commit visibility and ordering last. Undo the style if this write fails.
    let result = atomic_write(&preferences_path(root), &bytes);
    if changed && result.is_err() {
        match previous {
            Some(data) => atomic_write(&path, &data)?,
            None => fs::remove_file(path)?,
        }
    }
    result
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
            "任务栏用量已显示".to_owned()
        }
        ["hide"] => {
            preferences.visible = false;
            "任务栏用量已隐藏".to_owned()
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
        save_selection(root, &preferences).map_err(|_| SummaryError::Io)?;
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
    /// Only an explicit, temporary reading has a session deadline.
    pub(crate) session_expires: Option<i64>,
}

fn read_local(root: &Path, account: &Account) -> LocalData {
    match account.provider {
        Provider::ClaudeCode => match load_claude_sample(root, account.id) {
            Some(sample) => LocalData::Claude(sample),
            None => LocalData::None,
        },
        Provider::Codex
        | Provider::Deepseek
        | Provider::Kimi
        | Provider::Openrouter
        | Provider::Glm
        | Provider::GithubCopilot => {
            match cache::read_snapshot(root, account.provider, account.id) {
                Some(snapshot) => LocalData::Snapshot(snapshot),
                None => LocalData::None,
            }
        }
        Provider::Cursor | Provider::Siliconflow => LocalData::None,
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
                session_expires: None,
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
    encode_session_metrics(
        account,
        result.observed_at_unix?,
        result.expires_at_unix?,
        metrics,
    )
}

pub(crate) fn encode_session_metrics(
    account: &Account,
    observed: i64,
    expires: i64,
    metrics: Vec<SafeMetric>,
) -> Option<String> {
    let reading = SessionReading {
        account: account.clone(),
        observed,
        expires,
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
        || !cache::metrics_valid(Provider::Codex, &r.metrics)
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
pub(crate) fn apply_session(root: &Path, locals: &mut [LocalAccount], now: i64, refresh: u32) {
    if let Ok(mut slot) = SESSION.lock() {
        apply_session_slot(&mut slot, root, locals, now, refresh);
    }
}

fn apply_session_slot(
    slot: &mut Option<SessionQuota>,
    root: &Path,
    locals: &mut [LocalAccount],
    now: i64,
    refresh: u32,
) {
    let Some(session) = slot.as_ref() else {
        return;
    };
    if root != session.root {
        return;
    }
    let target = locals.iter_mut().find(|l| l.account == session.account);
    let Some(local) =
        target.filter(|_| now < session.expires && now >= session.snapshot.last_attempt_unix)
    else {
        *slot = None;
        return;
    };
    // A bound monitor owns this account, even before its first reading or
    // after a failed attempt. A manual query could be from another sign-in.
    if matches!(local.data, LocalData::Snapshot(_))
        || crate::coordination::generation_for(root, Provider::Codex, local.account.id).is_some()
    {
        *slot = None;
        return;
    }
    local.data = LocalData::Snapshot(session.snapshot.clone());
    local.observation = observe_local(&local.account, refresh, now, &local.data);
    local.session_expires = Some(session.expires);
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
    let stale = cache::is_stale(sample.observed_at_unix, refresh_seconds, now_unix);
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeepseekBalance {
    Funded,
    Depleted,
    Unavailable,
    Pending,
}

/// is_available 描述整个账号，金额只在各自的币种内有意义。
/// 只有所有已列币种的总额都确定非正，且服务未明确标为可用，才能判为耗尽。
fn deepseek_balance(snapshot: &cache::Snapshot) -> DeepseekBalance {
    let mut usable = None;
    let mut funded = false;
    let mut complete = !snapshot.metrics.is_empty();
    for metric in &snapshot.metrics {
        let SafeMetric::Balance(BalanceMetric::Balance(balance)) = metric else {
            continue;
        };
        usable = usable.or(balance.usable);
        complete &= balance.available.is_some();
        funded |= balance.available.is_some_and(|v| v > Decimal::ZERO);
    }
    match (usable, funded, complete) {
        (Some(false), true, _) | (Some(false), _, false) => DeepseekBalance::Unavailable,
        (_, true, _) => DeepseekBalance::Funded,
        (Some(true), _, _) | (_, _, false) => DeepseekBalance::Pending,
        _ => DeepseekBalance::Depleted,
    }
}

/// 授权失败、网络错误和过期旧读数应优先显示原有状态。
pub(crate) fn deepseek_issue(local: &LocalAccount) -> Option<DeepseekBalance> {
    match &local.data {
        LocalData::Snapshot(s)
            if local.account.provider == Provider::Deepseek
                && local.observation.state == DataState::Unknown
                && s.status == SnapshotStatus::Ok =>
        {
            Some(deepseek_balance(s))
        }
        _ => None,
    }
}

/// Codex 订阅窗口和额外积分互相独立。有窗口时，积分为零不代表订阅耗尽。
/// 保留原始快照供详情与历史显示，摘要、风险和推荐只判断主额度。
pub(crate) fn monitor_metrics(
    provider: Provider,
    snapshot: &cache::Snapshot,
) -> impl Iterator<Item = &SafeMetric> {
    let balance = (provider == Provider::Deepseek).then(|| deepseek_balance(snapshot));
    let has_windows = snapshot
        .metrics
        .iter()
        .any(|m| matches!(m, SafeMetric::Cli(CliMetric::Quota { .. })));
    snapshot.metrics.iter().filter(move |m| match balance {
        Some(DeepseekBalance::Funded) => matches!(m, SafeMetric::Balance(BalanceMetric::Balance(b))
            if b.available.is_some_and(|v| v > Decimal::ZERO)),
        Some(DeepseekBalance::Depleted) => true,
        Some(DeepseekBalance::Unavailable | DeepseekBalance::Pending) => false,
        None => !has_windows || !matches!(m, SafeMetric::Cli(CliMetric::CodexCredits { .. })),
    })
}

/// 将本地快照转换成摘要状态，区分首次缺凭据与已成功后的授权失效。
fn observe_snapshot(
    account: &Account,
    refresh_seconds: u32,
    now_unix: i64,
    snapshot: &cache::Snapshot,
) -> AccountObservation {
    let values: Vec<Value> = monitor_metrics(account.provider, snapshot)
        .filter_map(|metric| metric_value(metric, now_unix))
        .collect();
    let state = match snapshot.status {
        SnapshotStatus::Ok if account.provider == Provider::Codex && values.is_empty() => {
            DataState::Unknown
        }
        SnapshotStatus::Ok => {
            if cache::is_stale(
                snapshot.last_success_unix.unwrap_or(0),
                refresh_seconds,
                now_unix,
            ) {
                DataState::Stale
            } else if account.provider == Provider::Deepseek && values.is_empty() {
                DataState::Unknown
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
        SafeMetric::Cli(CliMetric::CodexCredits {
            state,
            unlimited,
            balance,
            ..
        }) => {
            if *state == agentmochi_adapters::CreditsState::Unlimited || *unlimited == Some(true) {
                return Some(Value::Unlimited);
            }
            balance.map(|amount| Value::Amount {
                currency: String::new(),
                amount,
            })
        }
    }
}

#[cfg(test)]
mod deepseek_monitor_tests {
    use super::*;
    use crate::{accounts, dashboard, panel, report, risk};
    use agentmochi_adapters::{endpoint::Scope, parse::parse};
    use agentmochi_core::alerts::EventKind;

    fn sample(body: &str, at: i64) -> cache::Snapshot {
        let balance = parse(Provider::Deepseek, Scope::Account, body).unwrap();
        cache::Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(at),
            last_attempt_unix: at,
            metrics: report::balance_metrics(balance.metrics),
        }
    }

    #[test]
    fn deepseek_uses_independent_totals_and_preserves_displayed_balances() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = ConfigStore::new(root);
        let a = accounts::add(root, &store, Provider::Deepseek, "Demo", true).unwrap();
        let cfg = store.load().unwrap();
        let now = agentmochi_ui::now();
        let write = |at: i64, body: &str| {
            let _lock = cache::lock_account(root, a.provider, a.id).unwrap();
            assert_eq!(
                cache::write_snapshot_locked(
                    &store,
                    root,
                    &cfg,
                    a.provider,
                    a.id,
                    sample(body, at)
                )
                .unwrap(),
                cache::WriteOutcome::Written
            );
        };
        let alerts = |at| risk::process_account_alert_at(root, &a, at, true, false, false);
        write(
            now - 5,
            r#"{"is_available":true,"balance_infos":[
            {"currency":"CNY","total_balance":"110"},{"currency":"USD","total_balance":"32"}]}"#,
        );
        assert!(alerts(now - 5).is_empty());
        let panel = panel::build_panel(root, now, "");
        let readings = &panel.rows[0].hover.readings;
        assert_eq!(readings.len(), 2);
        assert!(readings.iter().any(|r| r.value == "¥110"));
        assert!(readings.iter().any(|r| r.value == "$32"));

        let mixed = r#"{"is_available":true,"balance_infos":[
            {"currency":"USD","total_balance":"0"},
            {"currency":"CNY","total_balance":"110","granted_balance":"10","topped_up_balance":"100"}]}"#;
        write(now - 4, mixed);
        assert!(alerts(now - 4).is_empty());
        assert_eq!(build_summary(root, now).cells[0].text, "¥110");
        let row = &panel::build_panel(root, now, "").rows[0];
        assert!(!row.urgent);
        assert_eq!(row.hover.readings.len(), 1);
        assert_eq!(row.hover.readings[0].value, "¥110");
        assert!(row.lines.join("\n").contains("可用余额：$0"));
        let series = &dashboard::load(root, &[]).entries[0].series;
        assert_eq!(series[0].unit, "CNY");
        assert_eq!(series[0].value.as_deref(), Some("110"));
        assert_eq!(series[1].unit, "USD");
        assert_eq!(series[1].value.as_deref(), Some("0"));

        write(now - 3, &mixed.replace("true", "false"));
        assert!(alerts(now - 3).is_empty());
        let row = &panel::build_panel(root, now, "").rows[0];
        assert!(!row.urgent && row.hover.readings.is_empty());
        assert_eq!(row.hover.status, "API 不可用");
        assert!(row.lines.join("\n").contains("账面余额：¥110"));
        assert_eq!(row.lines.join("\n").matches("API 可用：否").count(), 1);
        let first = &dashboard::load(root, &[]).entries[0].series[0];
        assert!(first.title(false).contains("API 不可用"));
        assert!(first.title(true).contains("API unavailable"));
        assert_eq!(first.value.as_deref(), Some("110"));
        let later = now + 2 * i64::from(cfg.refresh_seconds) + 1;
        assert_eq!(
            panel::build_panel(root, later, "").rows[0].hover.status,
            "数据已过期"
        );

        let empty = r#"{"is_available":true,"balance_infos":[
            {"currency":"CNY","total_balance":"0"},{"currency":"USD","total_balance":"0"}]}"#;
        write(now - 2, empty);
        assert!(alerts(now - 2).is_empty());
        let row = &panel::build_panel(root, now, "").rows[0];
        assert!(!row.urgent);
        assert_eq!(row.hover.status, "余额待确认");
        write(
            now - 1,
            r#"{"balance_infos":[
            {"currency":"CNY","total_balance":"0"},{"currency":"USD","granted_balance":"4"}]}"#,
        );
        assert!(alerts(now - 1).is_empty());
        let row = &panel::build_panel(root, now, "").rows[0];
        assert!(!row.urgent);
        assert!(row.lines.join("\n").contains("USD 未知"));

        write(now, &empty.replace("true", "false"));
        let row = &panel::build_panel(root, now, "").rows[0];
        assert!(row.urgent);
        assert_eq!(row.hover.status, "耗尽");
        let events = alerts(now);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, EventKind::Wilted);
        write(
            now + 1,
            r#"{"is_available":false,"balance_infos":[
            {"currency":"USD","total_balance":"0"},{"currency":"CNY","total_balance":"0"}]}"#,
        );
        assert!(alerts(now + 1).is_empty());
        write(
            now + 2,
            r#"{"is_available":false,"balance_infos":[{"currency":"USD","total_balance":"0"}]}"#,
        );
        assert!(alerts(now + 2).is_empty());
        write(now + 3, mixed);
        let events = alerts(now + 3);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, EventKind::Recovered);
    }

    #[test]
    fn legacy_deepseek_and_other_providers_keep_distinct_rules() {
        let data = sample(
            r#"{"balance_infos":[{"currency":"CNY","total_balance":"10"},
            {"currency":"USD","total_balance":"0"}]}"#,
            500,
        );
        assert_eq!(monitor_metrics(Provider::Deepseek, &data).count(), 1);
        assert_eq!(monitor_metrics(Provider::Kimi, &data).count(), 2);
    }
}

#[cfg(test)]
mod codex_monitor_tests {
    use super::*;
    use crate::{
        accounts,
        coordination::{Authorization, save_authorizations},
        dashboard, panel, risk, status,
    };
    use agentmochi_core::{alerts::EventKind, sprites::Pack};

    fn reading(at: i64, remaining: i32) -> cache::Snapshot {
        cache::Snapshot {
            status: SnapshotStatus::Ok,
            last_success_unix: Some(at),
            last_attempt_unix: at,
            metrics: vec![
                SafeMetric::Cli(CliMetric::Quota {
                    limit_id: "codex".into(),
                    duration_minutes: Some(300),
                    reset_at_unix: Some(at + 3600),
                    used_percent: Some(Decimal::from(100 - remaining)),
                    remaining_percent: Some(Decimal::from(remaining)),
                    expired: None,
                }),
                SafeMetric::Cli(CliMetric::CodexCredits {
                    limit_id: "codex".into(),
                    state: agentmochi_adapters::CreditsState::Zero,
                    has_credits: Some(false),
                    unlimited: Some(false),
                    balance: Some(Decimal::ZERO),
                }),
            ],
        }
    }

    #[test]
    fn authorized_codex_snapshot_drives_status_ball_dashboard_sprite_and_alerts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = ConfigStore::new(root);
        let a = accounts::add(root, &store, Provider::Codex, "Demo", true).unwrap();
        let cfg = store.load().unwrap();
        let now = agentmochi_ui::now();
        let write = |snapshot| {
            let _lock = cache::lock_account(root, a.provider, a.id).unwrap();
            assert_eq!(
                cache::write_snapshot_locked(&store, root, &cfg, a.provider, a.id, snapshot)
                    .unwrap(),
                cache::WriteOutcome::Written
            );
        };
        let report = || {
            status::run_status(root, &store, &|| now)
                .unwrap()
                .accounts
                .remove(0)
        };
        let alerts = |when| risk::process_account_alert_at(root, &a, when, true, false, false);
        save_authorizations(
            root,
            &[Authorization {
                provider: a.provider,
                account_id: a.id,
                generation: 1,
            }],
        )
        .unwrap();
        write(reading(now - 10, 70));
        assert!(alerts(now - 10).is_empty());
        write(reading(now, 10));
        let events = alerts(now);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, EventKind::Sleepy);
        assert_eq!(events[0].provider, a.provider);
        assert!(alerts(now).is_empty());
        assert_eq!(report().status, "ok");
        let board = dashboard::load(root, &[]);
        assert_eq!(board.entries[0].series[0].value.as_deref(), Some("10"));
        assert_eq!(board.entries[0].series[1].value.as_deref(), Some("0"));
        let current = panel::build_panel(root, now, "");
        assert_eq!(current.summary.cells[0].percent, Some(10));
        assert!(current.sprite_links.0[Pack::ChatGpt as usize].monitored_until > now);
        let later = now + i64::from(cfg.refresh_seconds) * 2 + 1;
        let stale = status::run_status(root, &store, &|| later).unwrap();
        assert!(stale.accounts[0].stale);
        assert!(
            !panel::build_panel(root, later, "")
                .sprite_links
                .active(Pack::ChatGpt, later)
        );
        let reset = now + 3600;
        let expired = status::run_status(root, &store, &|| reset).unwrap();
        assert_eq!(expired.accounts[0].status, "expired");
        assert_eq!(
            local_accounts(root, &cfg, reset)[0].observation.state,
            DataState::Unknown
        );
        assert!(alerts(reset).is_empty());

        // Simulate revocation even when the old snapshot could not be deleted.
        save_authorizations(root, &[]).unwrap();
        assert_eq!(report().status, "waiting");
        assert!(dashboard::load(root, &[]).entries[0].series.is_empty());
        let revoked = panel::build_panel(root, now, "");
        assert_eq!(revoked.summary.cells[0].percent, None);
        assert!(!revoked.sprite_links.active(Pack::ChatGpt, now));
        assert!(alerts(now).is_empty());
        let _lock = cache::lock_account(root, a.provider, a.id).unwrap();
        cache::clear_codex_snapshot(root, a.id).unwrap();
        cache::clear_codex_snapshot(root, a.id).unwrap();
        let dir = root.join("snapshots").join("codex");
        assert!(!dir.join(format!("{}.json", a.id)).exists());
        assert!(dir.join(format!("{}.lock", a.id)).exists());
    }

    #[test]
    fn unlimited_codex_credits_ignore_placeholder_zero() {
        let mut sample = reading(500, 42);
        sample.metrics.remove(0);
        if let SafeMetric::Cli(CliMetric::CodexCredits {
            state, unlimited, ..
        }) = &mut sample.metrics[0]
        {
            *state = agentmochi_adapters::CreditsState::Unlimited;
            *unlimited = Some(true);
        }
        assert_eq!(
            metric_value(&sample.metrics[0], 510),
            Some(Value::Unlimited)
        );
    }

    #[test]
    fn binding_wins_even_before_first_refresh_and_old_session_never_resurfaces() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let store = ConfigStore::new(root);
        let a = accounts::add(root, &store, Provider::Codex, "Demo", true).unwrap();
        let cfg = store.load().unwrap();
        let session = || {
            Some(SessionQuota {
                root: root.into(),
                account: a.clone(),
                expires: 600,
                snapshot: reading(500, 40),
            })
        };
        let mut slot = session();
        let mut locals = local_accounts(root, &cfg, 510);
        apply_session_slot(&mut slot, root, &mut locals, 510, 180);
        assert_eq!(locals[0].session_expires, Some(600));
        assert_eq!(locals[0].observation.last_success_unix, Some(500));

        save_authorizations(
            root,
            &[Authorization {
                provider: a.provider,
                account_id: a.id,
                generation: 1,
            }],
        )
        .unwrap();
        let mut locals = local_accounts(root, &cfg, 510);
        apply_session_slot(&mut slot, root, &mut locals, 510, 180);
        assert!(slot.is_none());
        assert!(matches!(locals[0].data, LocalData::None));
        let mut late = session();
        locals[0].data = LocalData::Snapshot(reading(490, 15));
        apply_session_slot(&mut late, root, &mut locals, 510, 180);
        assert!(late.is_none());
        assert!(matches!(&locals[0].data, LocalData::Snapshot(s) if s.last_attempt_unix == 490));

        save_authorizations(root, &[]).unwrap();
        let mut locals = local_accounts(root, &cfg, 520);
        apply_session_slot(&mut slot, root, &mut locals, 520, 180);
        assert!(matches!(locals[0].data, LocalData::None));
        let mut slot = session();
        apply_session_slot(&mut slot, root, &mut locals, 600, 180);
        assert!(slot.is_none());
        assert!(matches!(locals[0].data, LocalData::None));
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
