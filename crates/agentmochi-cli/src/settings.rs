//! 设置、导入导出与保留期清理的本地实现。
//!
//! 设置读写只涉及本地文件，不联网、不读取凭据。导入先完整校验再写入；任一写入
//! 失败会恢复原有配置、设置与摘要偏好，避免留下半套数据。

use agentmochi_adapters::Decimal;
use agentmochi_core::{
    accounts::{AccountIdStore, validate_alias},
    config::{Config, ConfigError, ConfigStore},
    history::{HistoryOptions, HistoryStore},
    model::Account,
    settings::{
        AlertSettings, CurrencyThreshold, Language, QuietHours, Settings, SettingsForm,
        SettingsStore, SkinChoice, localized, valid_currency_code,
    },
    summary::Preferences,
    transfer::{ExportBundle, ImportError, ImportPlan, MAX_EXPORT_BYTES, parse_import},
};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
};

use crate::{
    cache::provider_segment,
    summary::{load_preferences, save_preferences},
};

pub const SETTINGS_VIEW_SCHEMA_VERSION: u32 = 1;
pub const IMPORT_REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug)]
pub enum SettingsCommandError {
    Usage(&'static str),
    Io,
    Invalid(&'static str),
    Version,
    Config(ConfigError),
    Import(ImportError),
}

impl std::fmt::Display for SettingsCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message) => write!(f, "{message}"),
            Self::Io => write!(f, "无法读写本地设置或导入导出文件"),
            Self::Invalid(message) => write!(f, "{message}"),
            Self::Version => write!(f, "导入文件版本不受支持，保留原数据"),
            Self::Config(error) => write!(f, "{error}"),
            Self::Import(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SettingsCommandError {}

impl From<ImportError> for SettingsCommandError {
    fn from(error: ImportError) -> Self {
        Self::Import(error)
    }
}

impl From<ConfigError> for SettingsCommandError {
    fn from(error: ConfigError) -> Self {
        Self::Config(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SettingsView {
    pub schema_version: u32,
    pub language: Language,
    pub autostart: bool,
    pub alerts: AlertSettings,
    pub skin: SkinChoice,
    pub history_retention_days: u32,
    pub diagnostic_retention_days: u32,
    pub refresh_seconds: u32,
    pub summary: SummaryView,
    pub default_accounts: Vec<DefaultAccountView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SummaryView {
    pub visible: bool,
    pub slots: u8,
    pub pins: Vec<agentmochi_core::model::Provider>,
    pub urgent_first: bool,
    pub mode: agentmochi_core::summary::SummaryMode,
    pub fixed: Vec<agentmochi_core::model::Provider>,
    pub carousel_all: bool,
    pub carousel_seconds: u32,
    pub active_window_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DefaultAccountView {
    pub provider: agentmochi_core::model::Provider,
    pub account_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    pub schema_version: u32,
    pub accounts_added: usize,
    pub language: Language,
    pub history_retention_days: u32,
}

pub fn load_settings(root: &Path) -> Settings {
    SettingsStore::new(root).load_or_default()
}

fn load_config_or_none(store: &ConfigStore) -> Result<Option<Config>, ConfigError> {
    match store.load() {
        Ok(config) => Ok(Some(config)),
        Err(ConfigError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn load_settings_strict(root: &Path) -> Result<Settings, SettingsCommandError> {
    SettingsStore::new(root)
        .load()
        .map_err(|error| match error {
            agentmochi_core::settings::SettingsError::Version => SettingsCommandError::Version,
            agentmochi_core::settings::SettingsError::Invalid => {
                SettingsCommandError::Invalid("设置文件无效，保留原文件")
            }
            agentmochi_core::settings::SettingsError::Io(_) => SettingsCommandError::Io,
        })
}

pub fn history_options(root: &Path) -> HistoryOptions {
    let settings = load_settings(root);
    HistoryOptions::new(
        settings.history_retention_days,
        settings.diagnostic_retention_days,
    )
}

pub fn history_store(root: &Path) -> HistoryStore {
    HistoryStore::with_options(root, history_options(root))
}

pub fn cleanup_history(root: &Path, now_unix: i64) -> Result<usize, SettingsCommandError> {
    history_store(root)
        .cleanup(now_unix)
        .map_err(|_| SettingsCommandError::Io)
}

pub fn settings_view(root: &Path) -> Result<SettingsView, SettingsCommandError> {
    let settings = load_settings_strict(root)?;
    let preferences = load_preferences(root);
    let config = load_config_or_none(&ConfigStore::new(root))?;
    let refresh_seconds = config
        .as_ref()
        .map(|config| config.refresh_seconds)
        .unwrap_or_else(|| Config::default().refresh_seconds);
    Ok(SettingsView {
        schema_version: SETTINGS_VIEW_SCHEMA_VERSION,
        language: settings.language,
        autostart: settings.autostart,
        alerts: settings.alerts.clone(),
        skin: settings.skin,
        history_retention_days: settings.history_retention_days,
        diagnostic_retention_days: settings.diagnostic_retention_days,
        refresh_seconds,
        summary: SummaryView {
            visible: preferences.visible,
            slots: preferences.slots,
            pins: preferences.pins,
            urgent_first: preferences.urgent_first,
            mode: preferences.mode,
            fixed: preferences.fixed,
            carousel_all: preferences.carousel_all,
            carousel_seconds: preferences.carousel_seconds,
            active_window_seconds: preferences.active_window_seconds,
        },
        default_accounts: settings
            .default_accounts
            .iter()
            .map(|entry| DefaultAccountView {
                provider: entry.provider,
                account_id: entry.account_id,
            })
            .collect(),
    })
}

pub fn settings_view_json(root: &Path) -> Result<String, SettingsCommandError> {
    serde_json::to_string_pretty(&settings_view(root)?).map_err(|_| SettingsCommandError::Io)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn parse_percent(value: &str) -> Option<u32> {
    let value = value.trim().parse::<u32>().ok()?;
    (value <= 100).then_some(value)
}

fn parse_minutes(value: &str) -> Option<u16> {
    let (hour, minute) = value.trim().split_once(':')?;
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn parse_quiet_hours(value: &str) -> Option<QuietHours> {
    if value == "off" {
        return Some(QuietHours {
            enabled: false,
            ..QuietHours::default()
        });
    }
    let (start, end) = value.split_once('-')?;
    let start_minute = parse_minutes(start)?;
    let end_minute = parse_minutes(end)?;
    (start_minute != end_minute).then_some(QuietHours {
        enabled: true,
        start_minute,
        end_minute,
    })
}

/// 执行 `settings` 子命令。
pub fn run_command(
    root: &Path,
    args: &[&str],
    now_unix: i64,
) -> Result<String, SettingsCommandError> {
    const USAGE: &str = "用法：agentmochi settings show [--json] | set <键> <值> | export <文件> | import <文件> | cleanup";
    match args {
        ["show"] => Ok(format_settings_text(&settings_view(root)?)),
        ["show", "--json"] => settings_view_json(root),
        ["set", key, values @ ..] => set_value(root, key, values, now_unix),
        ["export", path] => {
            let path = Path::new(path);
            export_to_file(root, path)?;
            Ok(format!("已导出无凭据配置到 {}", path.display()))
        }
        ["import", path] => {
            let path = Path::new(path);
            let bytes = read_bounded(path)?;
            let plan = parse_import(&bytes)?;
            let report = apply_import(root, plan, now_unix)?;
            Ok(format!(
                "已导入设置与摘要偏好，新增 {} 个禁用账号（不复制凭据、授权或登录自启）",
                report.accounts_added
            ))
        }
        ["cleanup"] => {
            let deleted = cleanup_history(root, now_unix)?;
            Ok(format!("已按当前保留期清理 {deleted} 条过期历史与诊断"))
        }
        _ => Err(SettingsCommandError::Usage(USAGE)),
    }
}

fn format_settings_text(view: &SettingsView) -> String {
    let lang = view.language;
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        localized(lang, "AgentMochi 设置", "AgentMochi settings"),
        localized(
            lang,
            &format!("语言：{}", view.language.code()),
            &format!("Language: {}", view.language.code())
        ),
        localized(
            lang,
            &format!(
                "登录自启（记录值）：{}",
                if view.autostart { "开" } else { "关" }
            ),
            &format!(
                "Sign-in startup (recorded): {}",
                if view.autostart { "on" } else { "off" }
            )
        ),
        localized(
            lang,
            &format!("刷新间隔：{} 秒", view.refresh_seconds),
            &format!("Refresh interval: {} s", view.refresh_seconds)
        ),
        localized(
            lang,
            &format!(
                "提醒阈值：警告 ≤{}%，紧急 ≤{}%，同级冷却 {} 分钟",
                view.alerts.warning_percent,
                view.alerts.emergency_percent,
                view.alerts.cooldown_minutes
            ),
            &format!(
                "Alert thresholds: warning ≤{}%, emergency ≤{}%, cooldown {} min",
                view.alerts.warning_percent,
                view.alerts.emergency_percent,
                view.alerts.cooldown_minutes
            )
        ),
        localized(
            lang,
            &format!(
                "通知渠道：Toast {}，精灵 {}",
                if view.alerts.toast_enabled {
                    "开"
                } else {
                    "关"
                },
                if view.alerts.character_enabled {
                    "开"
                } else {
                    "关"
                }
            ),
            &format!(
                "Channels: Toast {}, Sprite {}",
                if view.alerts.toast_enabled {
                    "on"
                } else {
                    "off"
                },
                if view.alerts.character_enabled {
                    "on"
                } else {
                    "off"
                }
            )
        ),
        localized(
            lang,
            &format!("精灵皮肤：{}（默认值，可按服务单独换肤）", view.skin.code()),
            &format!(
                "Sprite skin: {} (default, can be overridden per service)",
                view.skin.code()
            )
        ),
        localized(
            lang,
            &format!(
                "历史保留：{} 天（诊断 {} 天）",
                view.history_retention_days, view.diagnostic_retention_days
            ),
            &format!(
                "History retention: {} days (diagnostics {} days)",
                view.history_retention_days, view.diagnostic_retention_days
            )
        ),
        localized(
            lang,
            &format!(
                "任务栏摘要：{}，模式 {}，{} 格，告急优先 {}，固定 {}，轮播 {}（{} 秒），活跃窗口 {} 秒",
                if view.summary.visible {
                    "显示"
                } else {
                    "隐藏"
                },
                view.summary.mode.code(),
                view.summary.slots,
                if view.summary.urgent_first {
                    "开"
                } else {
                    "关"
                },
                if view.summary.fixed.is_empty() {
                    "未选择".to_owned()
                } else {
                    view.summary
                        .fixed
                        .iter()
                        .map(|provider| provider_segment(*provider))
                        .collect::<Vec<_>>()
                        .join("、")
                },
                if view.summary.carousel_all {
                    "全部正常服务"
                } else {
                    "仅置顶"
                },
                view.summary.carousel_seconds,
                view.summary.active_window_seconds
            ),
            &format!(
                "Taskbar summary: {}, mode {}, {} slots, urgent first {}, fixed {}, carousel {} ({} s), active window {} s",
                if view.summary.visible {
                    "shown"
                } else {
                    "hidden"
                },
                view.summary.mode.code(),
                view.summary.slots,
                if view.summary.urgent_first {
                    "on"
                } else {
                    "off"
                },
                if view.summary.fixed.is_empty() {
                    "none".to_owned()
                } else {
                    view.summary
                        .fixed
                        .iter()
                        .map(|provider| provider_segment(*provider))
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                if view.summary.carousel_all {
                    "all normal"
                } else {
                    "pinned only"
                },
                view.summary.carousel_seconds,
                view.summary.active_window_seconds
            )
        ),
        localized(
            lang,
            &format!("默认摘要账号：{} 个服务已指定", view.default_accounts.len()),
            &format!(
                "Default summary accounts: {} service(s) set",
                view.default_accounts.len()
            )
        ),
        localized(
            lang,
            "用 agentmochi skin apply <服务> <skin.json> 换肤；活跃检测日志授权请使用 agentmochi summary activity。",
            "Use agentmochi skin apply <service> <skin.json> for skins; authorize activity logs with agentmochi summary activity."
        )
    )
}

fn set_value(
    root: &Path,
    key: &str,
    values: &[&str],
    now_unix: i64,
) -> Result<String, SettingsCommandError> {
    let settings_store = SettingsStore::new(root);
    let config_store = ConfigStore::new(root);
    let joined = values.join(" ");
    let value = joined.as_str();
    if values.is_empty() && key != "fixed" {
        return Err(SettingsCommandError::Usage(
            "用法：agentmochi settings show [--json] | set <键> <值> | export <文件> | import <文件> | cleanup",
        ));
    }
    match key {
        "language" => {
            let language = Language::parse(value)
                .ok_or(SettingsCommandError::Invalid("语言只能是 zh-CN 或 en-US"))?;
            settings_store
                .update(|s| s.language = language)
                .map_err(|_| SettingsCommandError::Io)?;
            Ok(format!("语言已设为 {}", language.code()))
        }
        "refresh" => {
            let seconds = value
                .parse::<u32>()
                .map_err(|_| SettingsCommandError::Invalid("请输入正整数秒数"))?;
            if !(agentmochi_core::settings::MIN_REFRESH_SECONDS
                ..=agentmochi_core::settings::MAX_REFRESH_SECONDS)
                .contains(&seconds)
            {
                return Err(SettingsCommandError::Invalid("刷新间隔超出允许范围"));
            }
            config_store.update(|c| c.refresh_seconds = seconds)?;
            Ok(format!("刷新间隔已设为 {seconds} 秒"))
        }
        "warning" => {
            let percent = parse_percent(value)
                .ok_or(SettingsCommandError::Invalid("警告阈值应为 0–100 的整数"))?;
            settings_store
                .update(|s| s.alerts.warning_percent = percent)
                .map_err(|_| SettingsCommandError::Invalid("阈值无效或倒置，保留上次设置"))?;
            Ok(format!("警告阈值已设为 {percent}%"))
        }
        "emergency" => {
            let percent = parse_percent(value)
                .ok_or(SettingsCommandError::Invalid("紧急阈值应为 0–100 的整数"))?;
            settings_store
                .update(|s| s.alerts.emergency_percent = percent)
                .map_err(|_| SettingsCommandError::Invalid("阈值无效或倒置，保留上次设置"))?;
            Ok(format!("紧急阈值已设为 {percent}%"))
        }
        "toast" => {
            let on = parse_bool(value)
                .ok_or(SettingsCommandError::Invalid("Toast 开关应为 on 或 off"))?;
            settings_store
                .update(|s| s.alerts.toast_enabled = on)
                .map_err(|_| SettingsCommandError::Io)?;
            Ok(format!("Toast 已{}", if on { "开启" } else { "关闭" }))
        }
        "character" => {
            let on =
                parse_bool(value).ok_or(SettingsCommandError::Invalid("精灵开关应为 on 或 off"))?;
            settings_store
                .update(|s| s.alerts.character_enabled = on)
                .map_err(|_| SettingsCommandError::Io)?;
            Ok(format!("精灵已{}", if on { "开启" } else { "关闭" }))
        }
        "resident" => Err(SettingsCommandError::Invalid(
            "新版 5.5 已取消精灵常驻静帧；旧配置字段保留兼容但始终忽略",
        )),
        "cooldown" => {
            let minutes = value
                .parse::<u32>()
                .map_err(|_| SettingsCommandError::Invalid("冷却时间应为分钟数"))?;
            settings_store
                .update(|s| s.alerts.cooldown_minutes = minutes)
                .map_err(|_| SettingsCommandError::Invalid("冷却时间超出范围"))?;
            Ok(format!("同级提醒冷却已设为 {minutes} 分钟"))
        }
        "skin" => {
            let skin = SkinChoice::parse(value).ok_or(SettingsCommandError::Invalid(
                "默认映射使用 builtin_mochi。按服务换肤请用 skin apply",
            ))?;
            settings_store
                .update(|s| s.skin = skin)
                .map_err(|_| SettingsCommandError::Io)?;
            Ok("已选择默认精灵映射。单独安装的皮肤请用 skin reset <服务> 恢复".to_owned())
        }
        "history-retention" => {
            let days = value
                .parse::<u32>()
                .map_err(|_| SettingsCommandError::Invalid("历史保留期应为天数"))?;
            settings_store
                .update(|s| s.history_retention_days = days)
                .map_err(|_| SettingsCommandError::Invalid("历史保留期超出允许范围"))?;
            let _ = cleanup_history(root, now_unix);
            Ok(format!("历史保留期已设为 {days} 天，并已清理过期记录"))
        }
        "quiet-hours" => {
            let quiet = parse_quiet_hours(value).ok_or(SettingsCommandError::Invalid(
                "勿扰时段格式：off 或 HH:MM-HH:MM",
            ))?;
            settings_store
                .update(|s| s.alerts.quiet_hours = quiet)
                .map_err(|_| SettingsCommandError::Invalid("勿扰时段无效"))?;
            Ok("勿扰时段已更新".to_owned())
        }
        "currency-threshold" => {
            let mut parts = value.split_whitespace();
            let currency = parts.next().unwrap_or("");
            let warning = parts
                .next()
                .and_then(|raw| Decimal::from_str(raw).ok())
                .ok_or(SettingsCommandError::Invalid(
                    "格式：currency-threshold <币种> <警告金额> <紧急金额>",
                ))?;
            let emergency = parts
                .next()
                .and_then(|raw| Decimal::from_str(raw).ok())
                .ok_or(SettingsCommandError::Invalid(
                    "格式：currency-threshold <币种> <警告金额> <紧急金额>",
                ))?;
            if parts.next().is_some() || !valid_currency_code(currency) {
                return Err(SettingsCommandError::Invalid(
                    "币种需为 3 位大写字母，且不能有多余参数",
                ));
            }
            let threshold = CurrencyThreshold { warning, emergency };
            settings_store
                .update(|s| {
                    s.alerts
                        .currency_thresholds
                        .insert(currency.to_owned(), threshold.clone());
                })
                .map_err(|_| SettingsCommandError::Invalid("金额阈值无效或倒置，保留上次设置"))?;
            Ok(format!("{currency} 金额阈值已更新"))
        }
        "summary-mode" | "mode" => {
            let mode = agentmochi_core::summary::SummaryMode::parse(value).ok_or(
                SettingsCommandError::Invalid(
                    "显示模式只能是 smart、quiet、fixed、dots、carousel 或 active",
                ),
            )?;
            update_preferences(root, |preferences| preferences.mode = mode)?;
            Ok(format!("任务栏显示模式已设为 {}", mode.code()))
        }
        "fixed" => {
            let mut fixed: Vec<agentmochi_core::model::Provider> = Vec::new();
            for token in values
                .iter()
                .flat_map(|value| value.split(|c: char| c.is_whitespace() || c == ',' || c == '，'))
                .filter(|token| !token.is_empty())
            {
                let provider = agentmochi_core::summary::parse_provider_name(token)
                    .ok_or(SettingsCommandError::Invalid("未知服务名"))?;
                if fixed.contains(&provider) {
                    return Err(SettingsCommandError::Invalid("固定模式服务不能重复"));
                }
                fixed.push(provider);
            }
            if !fixed.is_empty()
                && !(agentmochi_core::summary::MIN_FIXED_SERVICES
                    ..=agentmochi_core::summary::MAX_FIXED_SERVICES)
                    .contains(&fixed.len())
            {
                return Err(SettingsCommandError::Invalid(
                    "固定模式需要选择 2–4 家服务，留空可清空",
                ));
            }
            let order = fixed
                .iter()
                .map(|provider| provider_segment(*provider))
                .collect::<Vec<_>>()
                .join("、");
            update_preferences(root, |preferences| preferences.fixed = fixed)?;
            Ok(if order.is_empty() {
                "已清空固定模式选择".to_owned()
            } else {
                format!("固定模式顺序：{order}")
            })
        }
        "carousel" | "carousel-scope" => {
            let all = match value {
                "pinned" | "only" => false,
                "all" => true,
                _ => {
                    return Err(SettingsCommandError::Invalid(
                        "轮播范围只能是 pinned 或 all",
                    ));
                }
            };
            update_preferences(root, |preferences| preferences.carousel_all = all)?;
            Ok(if all {
                "轮播范围已设为全部正常服务".to_owned()
            } else {
                "轮播范围已设为仅置顶".to_owned()
            })
        }
        "carousel-interval" | "carousel-seconds" => {
            let seconds = value
                .parse::<u32>()
                .map_err(|_| SettingsCommandError::Invalid("轮播间隔只能是 3–60 秒"))?;
            if !(agentmochi_core::summary::MIN_CAROUSEL_SECONDS
                ..=agentmochi_core::summary::MAX_CAROUSEL_SECONDS)
                .contains(&seconds)
            {
                return Err(SettingsCommandError::Invalid("轮播间隔只能是 3–60 秒"));
            }
            update_preferences(root, |preferences| preferences.carousel_seconds = seconds)?;
            Ok(format!("轮播间隔已设为 {seconds} 秒"))
        }
        "active-window" | "activity-window" => {
            let seconds = value
                .parse::<u32>()
                .map_err(|_| SettingsCommandError::Invalid("活跃过期窗口只能是 1–86400 秒"))?;
            if !(agentmochi_core::summary::MIN_ACTIVE_WINDOW_SECONDS
                ..=agentmochi_core::summary::MAX_ACTIVE_WINDOW_SECONDS)
                .contains(&seconds)
            {
                return Err(SettingsCommandError::Invalid(
                    "活跃过期窗口只能是 1–86400 秒",
                ));
            }
            update_preferences(root, |preferences| {
                preferences.active_window_seconds = seconds
            })?;
            Ok(format!("活跃过期窗口已设为 {seconds} 秒"))
        }
        _ => Err(SettingsCommandError::Usage(
            "可用键：language、refresh、warning、emergency、toast、character、cooldown、skin、history-retention、quiet-hours、currency-threshold、summary-mode、fixed、carousel、carousel-interval、active-window",
        )),
    }
}

fn update_preferences(
    root: &Path,
    edit: impl FnOnce(&mut Preferences),
) -> Result<(), SettingsCommandError> {
    let mut preferences = load_preferences(root);
    edit(&mut preferences);
    if !preferences.validate() {
        return Err(SettingsCommandError::Invalid("摘要偏好无效，保留上次设置"));
    }
    save_preferences(root, &preferences).map_err(|_| SettingsCommandError::Io)
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, SettingsCommandError> {
    let metadata = fs::metadata(path).map_err(|_| SettingsCommandError::Io)?;
    if !metadata.is_file() || metadata.len() > MAX_EXPORT_BYTES as u64 {
        return Err(SettingsCommandError::Import(ImportError::TooLarge));
    }
    fs::read(path).map_err(|_| SettingsCommandError::Io)
}

pub fn export_to_file(root: &Path, path: &Path) -> Result<(), SettingsCommandError> {
    let settings = load_settings_strict(root)?;
    let preferences = load_preferences(root);
    let config = load_config_or_none(&ConfigStore::new(root))?.unwrap_or_default();
    let bundle = ExportBundle::from_parts(&settings, &preferences, &config);
    let json = bundle.to_json()?;
    atomic_write(path, json.as_bytes()).map_err(|_| SettingsCommandError::Io)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, SettingsCommandError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(SettingsCommandError::Io),
    }
}

fn restore_optional(path: &Path, original: Option<&Vec<u8>>) -> bool {
    match original {
        Some(bytes) => atomic_write(path, bytes).is_ok(),
        None => match fs::remove_file(path) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        },
    }
}

/// 导入按 config → settings 的固定顺序持有写锁，摘要偏好作为最后一次原子替换。
pub fn apply_import(
    root: &Path,
    plan: ImportPlan,
    now_unix: i64,
) -> Result<ImportReport, SettingsCommandError> {
    let config_store = ConfigStore::new(root);
    let settings_store = SettingsStore::new(root);
    let config_writer = config_store.writer()?;
    let settings_writer = settings_store
        .writer()
        .map_err(|_| SettingsCommandError::Io)?;
    let current_settings = load_settings_strict(root)?;
    let current_config = load_config_or_none(&config_store)?;
    let config_path = config_store.path();
    let config_backup_path = root.join("config.json.bak");
    let settings_path = settings_store.path();
    let config_before = read_optional(&config_path)?;
    let backup_before = read_optional(&config_backup_path)?;
    let settings_before = read_optional(&settings_path)?;
    let mut config_started = false;
    let mut settings_written = false;

    let result = (|| -> Result<ImportReport, SettingsCommandError> {
        let id_store = AccountIdStore::new(root);
        let mut config = current_config.clone().unwrap_or_default();
        config.refresh_seconds = plan.refresh_seconds;
        let mut added = 0usize;
        for imported in &plan.accounts {
            if config
                .accounts
                .iter()
                .any(|a| a.provider == imported.provider && a.alias == imported.alias)
            {
                continue;
            }
            if config.accounts.len() >= agentmochi_core::accounts::MAX_ACCOUNTS {
                return Err(SettingsCommandError::Invalid("账号数量超过上限，未导入"));
            }
            if !validate_alias(&imported.alias) {
                return Err(SettingsCommandError::Invalid("账号别名无效，未导入"));
            }
            let id = id_store
                .allocate(config.accounts.iter().map(|a| a.id))
                .map_err(|_| SettingsCommandError::Io)?;
            config.accounts.push(Account {
                id,
                provider: imported.provider,
                alias: imported.alias.clone(),
                enabled: false,
            });
            added += 1;
        }
        config.validate()?;

        let plan = plan.with_local_autostart(current_settings.autostart);
        let mut next_settings = plan.settings;
        next_settings.default_accounts = current_settings.default_accounts;
        // 保留当前仍存在的默认摘要账号绑定；导入账号均为禁用，不自动绑定。
        let existing_ids: std::collections::HashSet<u64> =
            config.accounts.iter().map(|a| a.id).collect();
        next_settings
            .default_accounts
            .retain(|entry| existing_ids.contains(&entry.account_id));
        if !next_settings.validate() {
            return Err(SettingsCommandError::Invalid("导入设置无效，保留原数据"));
        }
        let next_prefs: Preferences = plan.preferences;
        if !next_prefs.validate() {
            return Err(SettingsCommandError::Invalid(
                "导入摘要设置无效，保留原数据",
            ));
        }

        // 先写配置，再写设置与摘要偏好；写入过程均在临时文件上完成。
        config_started = true; // update can write the backup before the main file.
        if current_config.is_none() {
            config_writer.init()?;
        }
        config_writer.update(|c| *c = config)?;
        settings_writer
            .save(&next_settings)
            .map_err(|_| SettingsCommandError::Io)?;
        settings_written = true;
        save_preferences(root, &next_prefs).map_err(|_| SettingsCommandError::Io)?;
        Ok(ImportReport {
            schema_version: IMPORT_REPORT_SCHEMA_VERSION,
            accounts_added: added,
            language: next_settings.language,
            history_retention_days: next_settings.history_retention_days,
        })
    })();

    if result.is_err() {
        let mut rollback_failed = false;
        // save() and save_preferences() each replace a single file atomically.
        // Neither settings.json.bak nor summary.json needs recovery on failure.
        for (attempted, path, original) in [
            (settings_written, &settings_path, &settings_before),
            (config_started, &config_path, &config_before),
            (config_started, &config_backup_path, &backup_before),
        ] {
            if attempted
                && !matches!(read_optional(path), Ok(current) if current == *original)
                && !restore_optional(path, original.as_ref())
            {
                rollback_failed = true;
            }
        }
        if rollback_failed {
            return Err(SettingsCommandError::Invalid(
                "写入失败且回滚不完整，请检查本地配置与备份",
            ));
        }
    }
    drop(settings_writer);
    drop(config_writer);
    if result.is_ok() {
        let _ = cleanup_history(root, now_unix);
    }
    result
}

/// 应用设置窗口提交的完整表单；任一写入失败都回滚原文件。
pub fn apply_settings_form(
    root: &Path,
    form: &SettingsForm,
    now_unix: i64,
) -> Result<Settings, SettingsCommandError> {
    if !form.validate() {
        return Err(SettingsCommandError::Invalid(
            "设置无效（阈值倒置或数值越界），保留上次设置",
        ));
    }
    let settings_store = SettingsStore::new(root);
    let config_store = ConfigStore::new(root);
    let current_settings = load_settings_strict(root)?;
    let current_prefs = load_preferences(root);
    let current_config = load_config_or_none(&config_store)?;
    let (next_settings, next_prefs) = form.apply_to(&current_settings, &current_prefs);
    if !next_settings.validate() {
        return Err(SettingsCommandError::Invalid("设置无效，保留上次设置"));
    }
    let config_path = config_store.path();
    let config_backup_path = root.join("config.json.bak");
    let settings_path = settings_store.path();
    let settings_backup_path = root.join("settings.json.bak");
    let prefs_path = root.join("summary.json");
    let originals = [
        read_optional(&config_path)?,
        read_optional(&config_backup_path)?,
        read_optional(&settings_path)?,
        read_optional(&settings_backup_path)?,
        read_optional(&prefs_path)?,
    ];
    let result = (|| -> Result<Settings, SettingsCommandError> {
        let mut config = current_config.unwrap_or_default();
        config.refresh_seconds = form.refresh_seconds;
        config.validate()?;
        if config_path.exists() {
            config_store.update(|c| c.refresh_seconds = form.refresh_seconds)?;
        } else {
            config_store.init()?;
            config_store.update(|c| c.refresh_seconds = form.refresh_seconds)?;
        }
        settings_store
            .save(&next_settings)
            .map_err(|_| SettingsCommandError::Io)?;
        save_preferences(root, &next_prefs).map_err(|_| SettingsCommandError::Io)?;
        if form.privacy != current_settings.privacy {
            settings_store
                .set_privacy(form.privacy)
                .map_err(|_| SettingsCommandError::Io)?;
        }
        let _ = cleanup_history(root, now_unix);
        Ok(next_settings.clone())
    })();
    if result.is_err() {
        let mut rollback_failed = false;
        let paths = [
            &config_path,
            &config_backup_path,
            &settings_path,
            &settings_backup_path,
            &prefs_path,
        ];
        for (path, original) in paths.into_iter().zip(originals.iter()) {
            if !restore_optional(path, original.as_ref()) {
                rollback_failed = true;
            }
        }
        if rollback_failed {
            return Err(SettingsCommandError::Invalid(
                "写入失败且回滚不完整，请检查本地配置与备份",
            ));
        }
    }
    result
}

pub fn provider_segment_for_path(provider: agentmochi_core::model::Provider) -> &'static str {
    provider_segment(provider)
}

pub fn default_export_path(root: &Path) -> PathBuf {
    root.join("agentmochi-export.json")
}
