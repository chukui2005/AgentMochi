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
        AccountObservation, DataState, MAX_PINS, MAX_SLOTS, MIN_SLOTS, Preferences, Summary,
        SummaryInput, Value, summarize_with_context,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fmt, fs,
    io::{self, Read, Write},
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

pub const SUMMARY_USAGE: &str = "用法：agentmochi summary show | hide | slots <2|3> | pins [服务名...最多 2 个] | urgent <on|off>";

/// 摘要命令错误，只包含固定中文提示，不回显任意输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryError {
    Usage,
    Slots,
    TooManyPins,
    DuplicatePin,
    UnknownService,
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
}

impl PreferencesFile {
    fn valid(&self) -> bool {
        self.schema_version == PREFERENCES_SCHEMA_VERSION
            && (MIN_SLOTS..=MAX_SLOTS).contains(&self.slots)
            && self.pins.len() <= MAX_PINS
            && self
                .pins
                .iter()
                .enumerate()
                .all(|(index, provider)| !self.pins[..index].contains(provider))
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Preferences::default(),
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
    Preferences {
        visible: stored.visible,
        slots: stored.slots,
        pins: stored.pins,
        urgent_first: stored.urgent_first,
    }
}

fn hidden_default() -> Preferences {
    Preferences {
        visible: false,
        ..Preferences::default()
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// 原子写入独立偏好文件，与 `config.json` 互不影响。
pub fn save_preferences(root: &Path, preferences: &Preferences) -> io::Result<()> {
    let stored = PreferencesFile {
        schema_version: PREFERENCES_SCHEMA_VERSION,
        visible: preferences.visible,
        slots: preferences.slots,
        pins: preferences.pins.clone(),
        urgent_first: preferences.urgent_first,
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
    [
        Provider::ClaudeCode,
        Provider::Codex,
        Provider::Cursor,
        Provider::GithubCopilot,
        Provider::Deepseek,
        Provider::Kimi,
        Provider::Glm,
        Provider::Siliconflow,
        Provider::Openrouter,
    ]
    .into_iter()
    .find(|provider| provider_segment(*provider) == name)
}

/// 执行 `summary` 子命令并返回提示文本。
pub fn run_command(root: &Path, args: &[&str]) -> Result<String, SummaryError> {
    let mut preferences = load_preferences(root);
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
        _ => return Err(SummaryError::Usage),
    };
    save_preferences(root, &preferences).map_err(|_| SummaryError::Io)?;
    Ok(message)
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

pub(crate) fn summary_input_from_locals(locals: &[LocalAccount]) -> SummaryInput {
    SummaryInput {
        accounts: locals
            .iter()
            .map(|local| local.observation.clone())
            .collect(),
        // 活跃检测属于 4.5，此处预留空列表。
        active: Vec::new(),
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
fn metric_value(metric: &SafeMetric, now_unix: i64) -> Option<Value> {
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
