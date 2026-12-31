//! 本地设置：语言、提醒阈值、皮肤选择与历史保留期。
//!
//! 设置只保存用户偏好，不包含密钥、密文、本地路径、请求头或授权信息。
//! 写入使用独立文件锁与同目录原子替换，校验失败时保留原文件。

use crate::config::atomic_write;
use crate::history::{MAX_RETENTION_DAYS, MIN_RETENTION_DAYS};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::PathBuf,
};

pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const SETTINGS_FILE_NAME: &str = "settings.json";
pub const MAX_SETTINGS_BYTES: usize = 64 * 1024;
pub const DEFAULT_WARNING_PERCENT: u32 = 20;
pub const DEFAULT_EMERGENCY_PERCENT: u32 = 5;
pub const DEFAULT_COOLDOWN_MINUTES: u32 = 30;
pub const MAX_COOLDOWN_MINUTES: u32 = 24 * 60;
pub const DEFAULT_HISTORY_RETENTION_DAYS: u32 = 30;
pub const DEFAULT_DIAGNOSTIC_RETENTION_DAYS: u32 = 7;
pub const MIN_REFRESH_SECONDS: u32 = 1;
pub const MAX_REFRESH_SECONDS: u32 = 86_400;
pub const MAX_ACCOUNTS_IN_IMPORT: usize = 128;
pub const MAX_ALIAS_CHARS: usize = 64;
pub const MINUTES_PER_DAY: u16 = 24 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl Language {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "zh-CN" | "zh" | "zh_CN" => Some(Self::ZhCn),
            "en-US" | "en" | "en_US" => Some(Self::EnUs),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub fn is_en(self) -> bool {
        self == Self::EnUs
    }
}

/// 内置各服务独立的 精灵（当前为临时占位素材，美术待定稿）；外部皮肤包
/// 留待 5.6，不伪造不可用选项。配置值保留 `builtin_mochi` 以兼容既有设置文件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkinChoice {
    #[default]
    #[serde(rename = "builtin_mochi", alias = "builtin_ai_characters")]
    BuiltinAiCharacters,
}

impl SkinChoice {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "builtin_mochi"
            | "builtin_ai_characters"
            | "ai_characters"
            | "mochi"
            | "内置"
            | "default" => Some(Self::BuiltinAiCharacters),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        "builtin_mochi"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuietHours {
    pub enabled: bool,
    /// 本地时间，自午夜起的分钟数，0..=1439。
    pub start_minute: u16,
    pub end_minute: u16,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        }
    }
}

impl QuietHours {
    pub fn validate(&self) -> bool {
        self.start_minute < MINUTES_PER_DAY
            && self.end_minute < MINUTES_PER_DAY
            && self.start_minute != self.end_minute
    }

    /// 支持跨午夜时段，例如 22:00–07:00。起止相同表示空时段。
    pub fn contains(&self, minute_of_day: u16) -> bool {
        if !self.enabled || !self.validate() || minute_of_day >= MINUTES_PER_DAY {
            return false;
        }
        if self.start_minute < self.end_minute {
            minute_of_day >= self.start_minute && minute_of_day < self.end_minute
        } else {
            minute_of_day >= self.start_minute || minute_of_day < self.end_minute
        }
    }
}

/// 金额阈值：按币种配置，数值越小越严重；`emergency <= warning`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrencyThreshold {
    pub warning: Decimal,
    pub emergency: Decimal,
}

impl CurrencyThreshold {
    pub fn validate(&self) -> bool {
        self.warning >= Decimal::ZERO
            && self.emergency >= Decimal::ZERO
            && self.emergency <= self.warning
    }
}

/// Position within the space in which the whole alert fits. Zero follows the
/// primary screen. Other display numbers are resolved only by the presenter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertPosition {
    pub display: u32,
    pub x: u16,
    pub y: u16,
}

impl AlertPosition {
    pub const END: u16 = 1000;

    pub fn valid(self) -> bool {
        self.x <= Self::END && self.y <= Self::END
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for AlertPosition {
    fn default() -> Self {
        Self {
            display: 0,
            x: Self::END,
            y: Self::END,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertSettings {
    pub warning_percent: u32,
    pub emergency_percent: u32,
    pub toast_enabled: bool,
    pub character_enabled: bool,
    #[serde(default, skip_serializing_if = "AlertPosition::is_default")]
    pub position: AlertPosition,
    /// None limits each quota tier to one alert per metric and period.
    pub cooldown_minutes: Option<u32>,
    pub quiet_hours: QuietHours,
    pub currency_thresholds: BTreeMap<String, CurrencyThreshold>,
    /// 旧版常驻静帧字段：仅保留 JSON 兼容；新版 5.5 已取消静帧/待机循环，
    /// 加载与保存时均规范为 false，窗口播放结束完全隐藏。
    #[serde(default)]
    pub character_resident: bool,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            warning_percent: DEFAULT_WARNING_PERCENT,
            emergency_percent: DEFAULT_EMERGENCY_PERCENT,
            toast_enabled: true,
            character_enabled: true,
            position: AlertPosition::default(),
            cooldown_minutes: Some(DEFAULT_COOLDOWN_MINUTES),
            quiet_hours: QuietHours::default(),
            currency_thresholds: BTreeMap::new(),
            character_resident: false,
        }
    }
}

impl AlertSettings {
    pub fn validate(&self) -> bool {
        self.warning_percent <= 100
            && self.emergency_percent <= self.warning_percent
            && self
                .cooldown_minutes
                .is_none_or(|n| n <= MAX_COOLDOWN_MINUTES)
            && self.position.valid()
            && self.quiet_hours.validate()
            && self
                .currency_thresholds
                .iter()
                .all(|(currency, threshold)| valid_currency_code(currency) && threshold.validate())
    }
}

pub fn valid_currency_code(currency: &str) -> bool {
    currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultAccount {
    pub provider: crate::model::Provider,
    pub account_id: u64,
}

/// 持久化设置。字段为白名单，禁止密钥、路径、授权或请求头。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub schema_version: u32,
    pub language: Language,
    /// 登录自启的最近已知期望状态；实际系统项由托盘以 HKCU Run 为准。
    pub autostart: bool,
    /// Runtime copy of the local-only flag. Keep settings.json readable by older builds.
    #[serde(skip)]
    pub privacy: bool,
    pub alerts: AlertSettings,
    pub skin: SkinChoice,
    pub history_retention_days: u32,
    pub diagnostic_retention_days: u32,
    /// 每家默认摘要账号；只影响麻薯的查看与摘要，不修改第三方登录或计费。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_accounts: Vec<DefaultAccount>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            language: Language::ZhCn,
            autostart: false,
            privacy: false,
            alerts: AlertSettings::default(),
            skin: SkinChoice::BuiltinAiCharacters,
            history_retention_days: DEFAULT_HISTORY_RETENTION_DAYS,
            diagnostic_retention_days: DEFAULT_DIAGNOSTIC_RETENTION_DAYS,
            default_accounts: Vec::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> bool {
        self.schema_version == SETTINGS_SCHEMA_VERSION
            && self.alerts.validate()
            && (MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.history_retention_days)
            && (MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.diagnostic_retention_days)
            && self.default_accounts.len() <= MAX_ACCOUNTS_IN_IMPORT
            && self
                .default_accounts
                .iter()
                .all(|entry| entry.account_id > 0)
            && self
                .default_accounts
                .iter()
                .enumerate()
                .all(|(index, entry)| {
                    self.default_accounts[..index]
                        .iter()
                        .all(|other| other.provider != entry.provider)
                })
    }

    pub fn default_account(&self, provider: crate::model::Provider) -> Option<u64> {
        self.default_accounts
            .iter()
            .find(|entry| entry.provider == provider)
            .map(|entry| entry.account_id)
    }

    pub fn set_default_account(
        &mut self,
        provider: crate::model::Provider,
        account_id: u64,
    ) -> bool {
        if let Some(entry) = self
            .default_accounts
            .iter_mut()
            .find(|entry| entry.provider == provider)
        {
            if entry.account_id == account_id {
                return false;
            }
            entry.account_id = account_id;
            return true;
        }
        self.default_accounts.push(DefaultAccount {
            provider,
            account_id,
        });
        true
    }

    pub fn remove_default_account(&mut self, provider: crate::model::Provider, account_id: u64) {
        self.default_accounts
            .retain(|entry| !(entry.provider == provider && entry.account_id == account_id));
    }

    pub fn default_map(&self) -> BTreeMap<crate::model::Provider, u64> {
        self.default_accounts
            .iter()
            .map(|entry| (entry.provider, entry.account_id))
            .collect()
    }
}

/// Settings IPC carries the user's intent separately from the value shown in the editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivacyWrite {
    Keep,
    #[default]
    FromForm,
}

/// 设置窗口一次提交的完整可编辑表单。只包含本地偏好，不含凭据或授权。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsForm {
    pub language: Language,
    pub autostart: bool,
    #[serde(default)]
    pub privacy: bool,
    #[serde(default)]
    pub privacy_write: PrivacyWrite,
    pub summary_visible: bool,
    pub summary_slots: u8,
    pub urgent_first: bool,
    pub summary_mode: crate::summary::SummaryMode,
    #[serde(default)]
    pub indicator_style: crate::summary::IndicatorStyle,
    #[serde(default)]
    pub provider_layout: crate::summary::ProviderLayout,
    pub fixed_services: Vec<crate::model::Provider>,
    pub carousel_all: bool,
    pub carousel_seconds: u32,
    pub active_window_seconds: u32,
    pub refresh_seconds: u32,
    pub warning_percent: u32,
    pub emergency_percent: u32,
    pub toast_enabled: bool,
    pub character_enabled: bool,
    #[serde(default)]
    pub alert_position: AlertPosition,
    /// None limits each quota tier to one alert per metric and period.
    pub cooldown_minutes: Option<u32>,
    pub quiet_hours_enabled: bool,
    pub quiet_start_minute: u16,
    pub quiet_end_minute: u16,
    pub skin: SkinChoice,
    pub history_retention_days: u32,
}

impl SettingsForm {
    pub fn requested_privacy(&self) -> Option<bool> {
        (self.privacy_write == PrivacyWrite::FromForm).then_some(self.privacy)
    }

    pub fn from_parts(
        settings: &Settings,
        preferences: &crate::summary::Preferences,
        refresh_seconds: u32,
    ) -> Self {
        Self {
            language: settings.language,
            autostart: settings.autostart,
            privacy: settings.privacy,
            privacy_write: PrivacyWrite::FromForm,
            summary_visible: preferences.visible,
            summary_slots: preferences.slots,
            urgent_first: preferences.urgent_first,
            summary_mode: preferences.mode,
            indicator_style: preferences.indicator_style,
            provider_layout: preferences.provider_layout.clone(),
            fixed_services: preferences.fixed.clone(),
            carousel_all: preferences.carousel_all,
            carousel_seconds: preferences.carousel_seconds,
            active_window_seconds: preferences.active_window_seconds,
            refresh_seconds,
            warning_percent: settings.alerts.warning_percent,
            emergency_percent: settings.alerts.emergency_percent,
            toast_enabled: settings.alerts.toast_enabled,
            character_enabled: settings.alerts.character_enabled,
            alert_position: settings.alerts.position,
            cooldown_minutes: settings.alerts.cooldown_minutes,
            quiet_hours_enabled: settings.alerts.quiet_hours.enabled,
            quiet_start_minute: settings.alerts.quiet_hours.start_minute,
            quiet_end_minute: settings.alerts.quiet_hours.end_minute,
            skin: settings.skin,
            history_retention_days: settings.history_retention_days,
        }
    }

    pub fn validate(&self) -> bool {
        self.warning_percent <= 100
            && self.emergency_percent <= self.warning_percent
            && self
                .cooldown_minutes
                .is_none_or(|n| n <= MAX_COOLDOWN_MINUTES)
            && self.alert_position.valid()
            && self.quiet_hours_start_end_valid()
            && (MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&self.history_retention_days)
            && (MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(&self.refresh_seconds)
            && (crate::summary::MIN_SLOTS..=crate::summary::MAX_SLOTS).contains(&self.summary_slots)
            && (crate::summary::Preferences {
                visible: true,
                slots: self.summary_slots,
                pins: Vec::new(),
                urgent_first: true,
                mode: self.summary_mode,
                indicator_style: self.indicator_style,
                provider_layout: self.provider_layout.clone(),
                fixed: self.fixed_services.clone(),
                carousel_all: self.carousel_all,
                carousel_seconds: self.carousel_seconds,
                active_window_seconds: self.active_window_seconds,
            }
            .validate())
    }

    fn quiet_hours_start_end_valid(&self) -> bool {
        self.quiet_start_minute < MINUTES_PER_DAY
            && self.quiet_end_minute < MINUTES_PER_DAY
            && self.quiet_start_minute != self.quiet_end_minute
    }

    /// 将表单合入当前设置与摘要偏好；保留表单之外的本地绑定。
    pub fn apply_to(
        &self,
        settings: &Settings,
        preferences: &crate::summary::Preferences,
    ) -> (Settings, crate::summary::Preferences) {
        let mut next = settings.clone();
        next.language = self.language;
        next.autostart = self.autostart;
        if let Some(privacy) = self.requested_privacy() {
            next.privacy = privacy;
        }
        next.alerts.warning_percent = self.warning_percent;
        next.alerts.emergency_percent = self.emergency_percent;
        next.alerts.toast_enabled = self.toast_enabled;
        next.alerts.character_enabled = self.character_enabled;
        next.alerts.position = self.alert_position;
        // 新版 5.5 已取消常驻静帧；旧字段保留兼容但始终规范为 false。
        next.alerts.character_resident = false;
        next.alerts.cooldown_minutes = self.cooldown_minutes;
        next.alerts.quiet_hours = QuietHours {
            enabled: self.quiet_hours_enabled,
            start_minute: self.quiet_start_minute,
            end_minute: self.quiet_end_minute,
        };
        next.skin = self.skin;
        next.history_retention_days = self.history_retention_days;
        let mut prefs = preferences.clone();
        prefs.visible = self.summary_visible;
        prefs.slots = self.summary_slots;
        prefs.urgent_first = self.urgent_first;
        prefs.mode = self.summary_mode;
        prefs.indicator_style = self.indicator_style;
        prefs.provider_layout = self.provider_layout.clone();
        prefs.fixed = self.fixed_services.clone();
        prefs.carousel_all = self.carousel_all;
        prefs.carousel_seconds = self.carousel_seconds;
        prefs.active_window_seconds = self.active_window_seconds;
        (next, prefs)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("无法访问本地设置文件")]
    Io(#[from] io::Error),
    #[error("设置格式无效，保留上次设置")]
    Invalid,
    #[error("不支持此设置版本，保留上次设置")]
    Version,
}

pub struct SettingsStore {
    root: PathBuf,
}

/// Keeps local settings writers out until a compound edit is committed or rolled back.
pub struct SettingsWriter<'a> {
    store: &'a SettingsStore,
    _lock: fs::File,
}

impl SettingsWriter<'_> {
    pub fn save(&self, settings: &Settings) -> Result<(), SettingsError> {
        if !settings.validate() {
            return Err(SettingsError::Invalid);
        }
        self.store.replace(settings)
    }
}

impl SettingsStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(SETTINGS_FILE_NAME)
    }

    fn backup(&self) -> PathBuf {
        self.root.join("settings.json.bak")
    }

    fn lock(&self) -> io::Result<fs::File> {
        fs::create_dir_all(&self.root)?;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("settings.lock"))?;
        file.lock()?;
        Ok(file)
    }

    /// 读取设置；缺失返回默认值。损坏或版本不兼容时返回错误，不覆盖原文件。
    pub fn load(&self) -> Result<Settings, SettingsError> {
        let mut loaded = self.load_main()?;
        loaded.privacy = self.privacy();
        Ok(loaded)
    }
    /// A damaged or inaccessible flag is treated as private.
    pub fn privacy(&self) -> bool {
        match fs::File::open(self.root.join("privacy.json")) {
            Ok(f) => {
                let mut value = String::new();
                f.take(8).read_to_string(&mut value).is_err() || value != "false"
            }
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        }
    }
    pub fn set_privacy(&self, enabled: bool) -> Result<(), SettingsError> {
        let _lock = self.lock()?;
        crate::config::atomic_write(
            &self.root.join("privacy.json"),
            if enabled { b"true" } else { b"false" },
        )?;
        Ok(())
    }
    fn load_main(&self) -> Result<Settings, SettingsError> {
        let file = match fs::File::open(self.path()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Settings::default());
            }
            Err(error) => return Err(SettingsError::Io(error)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_SETTINGS_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(SettingsError::Invalid);
        }
        let settings: Settings =
            serde_json::from_slice(&bytes).map_err(|_| SettingsError::Invalid)?;
        if settings.schema_version != SETTINGS_SCHEMA_VERSION {
            return Err(SettingsError::Version);
        }
        if !settings.validate() {
            return Err(SettingsError::Invalid);
        }
        Ok(normalize_settings(settings))
    }

    /// 读取设置；文件损坏时回退默认值，不改写原文件。
    pub fn load_or_default(&self) -> Settings {
        self.load().unwrap_or_else(|_| Settings {
            privacy: self.privacy(),
            ..Default::default()
        })
    }

    /// 在多文件提交完成前禁止其他设置写入；持有期间应通过返回的 guard 保存。
    pub fn writer(&self) -> Result<SettingsWriter<'_>, SettingsError> {
        Ok(SettingsWriter {
            store: self,
            _lock: self.lock()?,
        })
    }

    pub fn save(&self, settings: &Settings) -> Result<(), SettingsError> {
        if !settings.validate() {
            return Err(SettingsError::Invalid);
        }
        let _lock = self.lock()?;
        self.replace(settings)
    }

    pub fn update(&self, edit: impl FnOnce(&mut Settings)) -> Result<Settings, SettingsError> {
        let _lock = self.lock()?;
        let previous = match fs::read(self.path()) {
            Ok(bytes) => {
                let parsed: Settings =
                    serde_json::from_slice(&bytes).map_err(|_| SettingsError::Invalid)?;
                if parsed.schema_version != SETTINGS_SCHEMA_VERSION {
                    return Err(SettingsError::Version);
                }
                if !parsed.validate() {
                    return Err(SettingsError::Invalid);
                }
                Some((bytes, normalize_settings(parsed)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(SettingsError::Io(error)),
        };
        let mut settings = previous
            .as_ref()
            .map(|(_, parsed)| parsed.clone())
            .unwrap_or_default();
        settings.privacy = self.privacy();
        edit(&mut settings);
        if !settings.validate() {
            return Err(SettingsError::Invalid);
        }
        settings.alerts.character_resident = false;
        if let Some((bytes, _)) = &previous {
            atomic_write(&self.backup(), bytes)?;
        }
        self.replace(&settings)?;
        Ok(settings)
    }

    fn replace(&self, settings: &Settings) -> Result<(), SettingsError> {
        let settings = normalize_settings(settings.clone());
        let bytes = serde_json::to_vec_pretty(&settings).map_err(|_| SettingsError::Invalid)?;
        if bytes.len() > MAX_SETTINGS_BYTES {
            return Err(SettingsError::Invalid);
        }
        atomic_write(&self.path(), &bytes)?;
        Ok(())
    }
}

fn normalize_settings(mut settings: Settings) -> Settings {
    // 新版 5.5 取消常驻静帧；旧配置字段继续接受但忽略。
    settings.alerts.character_resident = false;
    settings
}

/// 本地时间自午夜起的分钟数；用于自定义免打扰时段。
#[cfg(windows)]
pub fn local_minute_of_day() -> u16 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut time = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: GetLocalTime writes to the provided valid SYSTEMTIME.
    unsafe { GetLocalTime(&mut time) };
    time.wHour
        .saturating_mul(60)
        .saturating_add(time.wMinute)
        .min(MINUTES_PER_DAY - 1)
}

#[cfg(not(windows))]
pub fn local_minute_of_day() -> u16 {
    0
}

/// 由当前设置推导摘要告警阈值，供摘要、明细、Toast 与角色共用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskThresholds {
    pub warning_percent: Decimal,
    pub emergency_percent: Decimal,
    pub currency_thresholds: BTreeMap<String, CurrencyThreshold>,
}

impl RiskThresholds {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            warning_percent: Decimal::from(settings.alerts.warning_percent),
            emergency_percent: Decimal::from(settings.alerts.emergency_percent),
            currency_thresholds: settings.alerts.currency_thresholds.clone(),
        }
    }
}

/// 简单的中英文文案选择，供界面与 CLI 共用。
pub fn localized(language: Language, zh: &str, en: &str) -> String {
    if language.is_en() {
        en.to_owned()
    } else {
        zh.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;

    #[test]
    fn defaults_are_valid_and_reject_inverted_thresholds() {
        let mut settings = Settings::default();
        assert!(settings.validate());
        assert_eq!(settings.alerts.warning_percent, 20);
        assert_eq!(settings.alerts.emergency_percent, 5);
        assert_eq!(settings.skin, SkinChoice::BuiltinAiCharacters);
        settings.alerts.emergency_percent = 25;
        assert!(!settings.validate());
        let form = SettingsForm::from_parts(
            &Settings::default(),
            &crate::summary::Preferences::default(),
            180,
        );
        assert!(form.validate());
        let mut bad = form.clone();
        bad.emergency_percent = 21;
        assert!(!bad.validate());
        bad.emergency_percent = 20;
        bad.warning_percent = 20;
        assert!(bad.validate());
        bad.quiet_start_minute = 60;
        bad.quiet_end_minute = 60;
        assert!(!bad.validate());
    }

    #[test]
    fn alert_position_is_draft_only_until_save_and_defaults_to_the_primary_corner() {
        let temp = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(temp.path());
        let original = Settings::default();
        let prefs = crate::summary::Preferences::default();
        let mut draft = SettingsForm::from_parts(&original, &prefs, 180);
        assert_eq!(
            draft.alert_position,
            AlertPosition {
                display: 0,
                x: 1000,
                y: 1000
            }
        );
        assert!(
            serde_json::to_value(&original).unwrap()["alerts"]
                .get("position")
                .is_none()
        );
        draft.alert_position = AlertPosition {
            display: 2,
            x: 0,
            y: 437,
        };
        assert!(draft.validate());
        assert_eq!(store.load().unwrap(), original);
        store.save(&draft.apply_to(&original, &prefs).0).unwrap();
        let saved = SettingsStore::new(temp.path()).load().unwrap();
        assert_eq!(saved.alerts.position, draft.alert_position);
        for (x, y) in [(1001, 1), (1, u16::MAX)] {
            draft.alert_position = AlertPosition { display: 0, x, y };
            assert!(!draft.validate());
            assert!(store.save(&draft.apply_to(&original, &prefs).0).is_err());
        }
        assert_eq!(store.load().unwrap(), saved);
        draft.alert_position = AlertPosition::default();
        store.save(&draft.apply_to(&saved, &prefs).0).unwrap();
        assert_eq!(store.load().unwrap(), original);
    }

    #[test]
    fn quiet_hours_support_overnight_and_empty_when_disabled() {
        let mut quiet = QuietHours {
            enabled: true,
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        };
        assert!(quiet.contains(23 * 60));
        assert!(quiet.contains(6 * 60 + 59));
        assert!(!quiet.contains(7 * 60));
        assert!(!quiet.contains(21 * 60 + 59));
        quiet.enabled = false;
        assert!(!quiet.contains(23 * 60));
        let day = QuietHours {
            enabled: true,
            start_minute: 9 * 60,
            end_minute: 17 * 60,
        };
        assert!(day.contains(9 * 60));
        assert!(!day.contains(17 * 60));
    }

    #[test]
    fn settings_store_round_trips_and_invalid_update_preserves_file() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(tmp.path());
        assert_eq!(store.load().unwrap(), Settings::default());
        let saved = store
            .update(|s| {
                s.language = Language::EnUs;
                s.history_retention_days = 7;
                s.set_default_account(Provider::Kimi, 3);
            })
            .unwrap();
        assert_eq!(saved.language, Language::EnUs);
        assert_eq!(saved.default_account(Provider::Kimi), Some(3));
        let bytes = fs::read(store.path()).unwrap();
        assert!(
            store
                .update(|s| {
                    s.alerts.emergency_percent = 80;
                })
                .is_err()
        );
        assert_eq!(fs::read(store.path()).unwrap(), bytes);
        let reloaded = SettingsStore::new(tmp.path()).load().unwrap();
        assert_eq!(reloaded.history_retention_days, 7);
        assert_eq!(reloaded.language, Language::EnUs);
    }

    #[test]
    fn settings_store_rejects_unknown_fields_and_versions_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(tmp.path());
        let bad = r#"{"schema_version":1,"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":false},"skin":"builtin_mochi","history_retention_days":30,"diagnostic_retention_days":7,"secret":"x"}"#;
        fs::write(store.path(), bad).unwrap();
        assert!(store.load().is_err());
        assert_eq!(fs::read_to_string(store.path()).unwrap(), bad);
        let future = r#"{"schema_version":2,"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":false},"skin":"builtin_mochi","history_retention_days":30,"diagnostic_retention_days":7}"#;
        fs::write(store.path(), future).unwrap();
        assert!(matches!(store.load(), Err(SettingsError::Version)));
    }

    #[test]
    fn form_applies_without_losing_default_accounts_and_currency_thresholds() {
        let mut settings = Settings::default();
        settings.set_default_account(Provider::Deepseek, 9);
        settings.alerts.currency_thresholds.insert(
            "CNY".into(),
            CurrencyThreshold {
                warning: Decimal::from(5),
                emergency: Decimal::from(1),
            },
        );
        let prefs = crate::summary::Preferences::default();
        let mut form = SettingsForm::from_parts(&settings, &prefs, 180);
        form.language = Language::EnUs;
        form.warning_percent = 30;
        form.emergency_percent = 10;
        let (next, next_prefs) = form.apply_to(&settings, &prefs);
        assert!(next.validate());
        assert_eq!(next.language, Language::EnUs);
        assert_eq!(next.default_account(Provider::Deepseek), Some(9));
        assert!(next.alerts.currency_thresholds.contains_key("CNY"));
        assert_eq!(next_prefs, prefs);
    }

    #[test]
    fn form_applies_six_mode_preferences_and_preserves_pins() {
        let settings = Settings::default();
        let prefs = crate::summary::Preferences {
            pins: vec![Provider::Deepseek, Provider::Kimi],
            ..crate::summary::Preferences::default()
        };
        let mut form = SettingsForm::from_parts(&settings, &prefs, 180);
        form.summary_mode = crate::summary::SummaryMode::Fixed;
        form.fixed_services = vec![
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Glm,
            Provider::Openrouter,
        ];
        form.carousel_all = true;
        form.carousel_seconds = 60;
        form.active_window_seconds = 90;
        assert!(form.validate());
        let (_, next_prefs) = form.apply_to(&settings, &prefs);
        assert_eq!(next_prefs.mode, crate::summary::SummaryMode::Fixed);
        assert_eq!(next_prefs.fixed, form.fixed_services);
        assert!(next_prefs.carousel_all);
        assert_eq!(next_prefs.carousel_seconds, 60);
        assert_eq!(next_prefs.active_window_seconds, 90);
        assert_eq!(next_prefs.pins, prefs.pins);
        assert!(next_prefs.validate());

        form.carousel_seconds = 2;
        assert!(!form.validate());
        form.carousel_seconds = 10;
        form.fixed_services = vec![Provider::Deepseek];
        assert!(!form.validate());
    }

    #[test]
    fn legacy_resident_true_is_read_for_compat_but_never_kept_resident() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(tmp.path());
        let legacy = r#"{"schema_version":1,"language":"zh-CN","autostart":false,"alerts":{"warning_percent":20,"emergency_percent":5,"toast_enabled":true,"character_enabled":true,"cooldown_minutes":30,"quiet_hours":{"enabled":false,"start_minute":1320,"end_minute":420},"currency_thresholds":{},"character_resident":true},"skin":"builtin_mochi","history_retention_days":30,"diagnostic_retention_days":7}"#;
        fs::write(store.path(), legacy).unwrap();
        let loaded = store.load().unwrap();
        assert!(!loaded.alerts.character_resident);
        // 旧字段仍能被读取，不因旧配置而阻止设置加载；再次保存规范为 false。
        assert!(store.update(|s| s.alerts.character_resident = true).is_ok());
        let reloaded = store.load().unwrap();
        assert!(!reloaded.alerts.character_resident);
        let saved = fs::read_to_string(store.path()).unwrap();
        assert!(saved.contains("\"character_resident\": false"));
    }
}
