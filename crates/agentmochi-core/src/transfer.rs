//! 无凭据配置导入导出：版本化、字段白名单、先校验后写入。
//!
//! 导出只包含设置、摘要显示偏好和账号的服务与别名；排除密钥、密文、本地路径、
//! 请求头、监控授权、账号 ID 与默认账号绑定。导入只创建新的禁用账号，不复制
//! 凭据、授权或旧账号绑定，也不修改系统登录自启。

use crate::accounts::{MAX_ACCOUNTS, parse_provider, provider_key, validate_alias};
use crate::config::Config;
use crate::model::Provider;
use crate::settings::{
    AlertSettings, Language, MAX_REFRESH_SECONDS, MIN_REFRESH_SECONDS, SETTINGS_SCHEMA_VERSION,
    Settings, SkinChoice,
};
use crate::summary::{
    DEFAULT_ACTIVE_WINDOW_SECONDS, DEFAULT_CAROUSEL_SECONDS, Preferences, SummaryMode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const EXPORT_SCHEMA_VERSION: u32 = 1;
pub const EXPORT_FORMAT: &str = "agentmochi-export";
pub const MAX_EXPORT_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSettings {
    pub language: Language,
    pub autostart: bool,
    pub alerts: AlertSettings,
    pub skin: SkinChoice,
    pub history_retention_days: u32,
    pub diagnostic_retention_days: u32,
    pub refresh_seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSummary {
    pub visible: bool,
    pub slots: u8,
    pub pins: Vec<Provider>,
    pub urgent_first: bool,
    #[serde(default)]
    pub mode: SummaryMode,
    #[serde(
        default,
        skip_serializing_if = "crate::summary::IndicatorStyle::is_ring"
    )]
    pub indicator_style: crate::summary::IndicatorStyle,
    #[serde(
        default,
        skip_serializing_if = "crate::summary::ProviderLayout::is_default"
    )]
    pub provider_layout: crate::summary::ProviderLayout,
    /// Portable references to entries in this bundle. Never trust a local ID from a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_accounts: Option<Vec<ExportAccount>>,
    #[serde(default, alias = "fixed_services")]
    pub fixed: Vec<Provider>,
    #[serde(default, alias = "carousel_include_all")]
    pub carousel_all: bool,
    #[serde(
        default = "default_carousel_seconds",
        alias = "carousel_interval",
        alias = "carousel_interval_seconds"
    )]
    pub carousel_seconds: u32,
    #[serde(
        default = "default_active_window_seconds",
        alias = "activity_window_seconds",
        alias = "active_window"
    )]
    pub active_window_seconds: u32,
}

fn default_carousel_seconds() -> u32 {
    DEFAULT_CAROUSEL_SECONDS
}

fn default_active_window_seconds() -> u32 {
    DEFAULT_ACTIVE_WINDOW_SECONDS
}

/// 账号只导出服务与别名，不导出 ID、启用状态、凭据或授权。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportAccount {
    pub provider: Provider,
    pub alias: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportBundle {
    pub schema_version: u32,
    pub format: String,
    pub settings: ExportSettings,
    pub summary: ExportSummary,
    pub accounts: Vec<ExportAccount>,
}

impl ExportBundle {
    pub fn from_parts(settings: &Settings, preferences: &Preferences, config: &Config) -> Self {
        let mut provider_layout = preferences.provider_layout.clone();
        let display_accounts = provider_layout.account_ids.take().map(|ids| {
            config
                .accounts
                .iter()
                .filter(|a| ids.contains(&a.id))
                .map(|a| ExportAccount {
                    provider: a.provider,
                    alias: a.alias.clone(),
                })
                .collect()
        });
        Self {
            schema_version: EXPORT_SCHEMA_VERSION,
            format: EXPORT_FORMAT.to_owned(),
            settings: ExportSettings {
                language: settings.language,
                autostart: settings.autostart,
                alerts: {
                    let mut alerts = settings.alerts.clone();
                    alerts.character_resident = false;
                    alerts
                },
                skin: settings.skin,
                history_retention_days: settings.history_retention_days,
                diagnostic_retention_days: settings.diagnostic_retention_days,
                refresh_seconds: config.refresh_seconds,
            },
            summary: ExportSummary {
                visible: preferences.visible,
                slots: preferences.slots,
                pins: preferences.pins.clone(),
                urgent_first: preferences.urgent_first,
                indicator_style: preferences.indicator_style,
                provider_layout,
                display_accounts,
                mode: SummaryMode::Ball,
                fixed: preferences.fixed.clone(),
                carousel_all: preferences.carousel_all,
                carousel_seconds: preferences.carousel_seconds,
                active_window_seconds: preferences.active_window_seconds,
            },
            accounts: config
                .accounts
                .iter()
                .map(|account| ExportAccount {
                    provider: account.provider,
                    alias: account.alias.clone(),
                })
                .collect(),
        }
    }

    pub fn to_json(&self) -> Result<String, ImportError> {
        serde_json::to_string_pretty(self).map_err(|_| ImportError::Invalid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedAccount {
    pub provider: Provider,
    pub alias: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    pub refresh_seconds: u32,
    pub settings: Settings,
    pub preferences: Preferences,
    pub accounts: Vec<ImportedAccount>,
    pub display_accounts: Option<Vec<ExportAccount>>,
}

impl ImportPlan {
    /// 导入不改变本机登录自启；保留当前值，避免导入文件修改系统启动项。
    pub fn with_local_autostart(mut self, autostart: bool) -> Self {
        self.settings.autostart = autostart;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("导入文件过大，未修改任何本地数据")]
    TooLarge,
    #[error("导入文件格式无效，未修改任何本地数据")]
    Invalid,
    #[error("导入文件版本不受支持，未修改任何本地数据")]
    Version,
    #[error("导入文件不是 AgentMochi 配置导出，未修改任何本地数据")]
    UnsupportedFormat,
    #[error("导入设置校验失败，未修改任何本地数据")]
    InvalidSettings,
}

pub fn parse_import(bytes: &[u8]) -> Result<ImportPlan, ImportError> {
    if bytes.is_empty() || bytes.len() > MAX_EXPORT_BYTES {
        return Err(if bytes.len() > MAX_EXPORT_BYTES {
            ImportError::TooLarge
        } else {
            ImportError::Invalid
        });
    }
    let raw: Value = serde_json::from_slice(bytes).map_err(|_| ImportError::Invalid)?;
    let object = raw.as_object().ok_or(ImportError::Invalid)?;
    let version = object
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or(ImportError::Invalid)?;
    if version != u64::from(EXPORT_SCHEMA_VERSION) {
        return Err(ImportError::Version);
    }
    let format = object
        .get("format")
        .and_then(Value::as_str)
        .ok_or(ImportError::Invalid)?;
    if format != EXPORT_FORMAT {
        return Err(ImportError::UnsupportedFormat);
    }
    let bundle: ExportBundle = serde_json::from_value(raw).map_err(|_| ImportError::Invalid)?;
    validate_bundle(bundle)
}

fn validate_bundle(bundle: ExportBundle) -> Result<ImportPlan, ImportError> {
    if !(MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(&bundle.settings.refresh_seconds) {
        return Err(ImportError::InvalidSettings);
    }
    let mut settings = Settings {
        schema_version: SETTINGS_SCHEMA_VERSION,
        language: bundle.settings.language,
        autostart: bundle.settings.autostart,
        privacy: false,
        alerts: bundle.settings.alerts,
        skin: bundle.settings.skin,
        history_retention_days: bundle.settings.history_retention_days,
        diagnostic_retention_days: bundle.settings.diagnostic_retention_days,
        default_accounts: Vec::new(),
    };
    if !settings.validate() {
        return Err(ImportError::InvalidSettings);
    }
    // 旧版 resident 字段兼容读取，但导入后不得使角色常驻。
    settings.alerts.character_resident = false;
    let preferences = Preferences {
        visible: bundle.summary.visible,
        slots: bundle.summary.slots,
        pins: bundle.summary.pins.clone(),
        urgent_first: bundle.summary.urgent_first,
        indicator_style: bundle.summary.indicator_style,
        provider_layout: bundle.summary.provider_layout.clone(),
        mode: SummaryMode::Ball,
        fixed: bundle.summary.fixed.clone(),
        carousel_all: bundle.summary.carousel_all,
        carousel_seconds: bundle.summary.carousel_seconds,
        active_window_seconds: bundle.summary.active_window_seconds,
    };
    if !preferences.validate() || preferences.provider_layout.account_ids.is_some() {
        return Err(ImportError::InvalidSettings);
    }
    if let Some(selected) = &bundle.summary.display_accounts
        && (!preferences.provider_layout.providers.is_empty()
            || selected.len() > bundle.accounts.len()
            || selected.iter().enumerate().any(|(i, account)| {
                selected[..i].contains(account)
                    || bundle.accounts.iter().filter(|a| *a == account).count() != 1
            }))
    {
        return Err(ImportError::InvalidSettings);
    }
    if bundle.accounts.len() > MAX_ACCOUNTS {
        return Err(ImportError::InvalidSettings);
    }
    let mut accounts: Vec<ImportedAccount> = Vec::new();
    for account in bundle.accounts {
        if !validate_alias(&account.alias) {
            return Err(ImportError::InvalidSettings);
        }
        // 去重按服务与别名，不依赖本地 ID。
        if accounts.iter().any(|existing| {
            existing.provider == account.provider && existing.alias == account.alias
        }) {
            continue;
        }
        if parse_provider(provider_key(account.provider)) != Some(account.provider) {
            return Err(ImportError::InvalidSettings);
        }
        accounts.push(ImportedAccount {
            provider: account.provider,
            alias: account.alias,
        });
    }
    Ok(ImportPlan {
        refresh_seconds: bundle.settings.refresh_seconds,
        display_accounts: bundle.summary.display_accounts,
        settings,
        preferences,
        accounts,
    })
}

/// 导入后的账号启用状态固定为 false，不授予查询或后台授权。
pub fn imported_account_disabled() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Account;

    fn config() -> Config {
        Config {
            schema_version: 1,
            refresh_seconds: 180,
            accounts: vec![Account {
                id: 7,
                provider: Provider::Kimi,
                alias: "工作".into(),
                enabled: true,
            }],
        }
    }

    #[test]
    fn indicator_round_trips_but_legacy_bundles_use_ring() {
        use crate::summary::IndicatorStyle;
        let preferences = Preferences {
            visible: false,
            pins: vec![Provider::Kimi],
            mode: SummaryMode::Fixed,
            indicator_style: IndicatorStyle::Progress,
            provider_layout: crate::summary::ProviderLayout {
                mode: crate::summary::ProviderMode::Parallel,
                providers: vec![Provider::Deepseek, Provider::Codex],
                account_ids: None,
            },
            ..Default::default()
        };
        let bundle = ExportBundle::from_parts(&Settings::default(), &preferences, &config());
        let imported = parse_import(bundle.to_json().unwrap().as_bytes())
            .unwrap()
            .preferences;
        assert_eq!(imported.indicator_style, IndicatorStyle::Progress);
        assert_eq!(imported.provider_layout, preferences.provider_layout);
        assert_eq!(imported.mode, SummaryMode::Ball);
        assert_eq!(imported.pins, preferences.pins);
        assert!(!imported.visible);
        let mut legacy = serde_json::to_value(bundle).unwrap();
        legacy["summary"]
            .as_object_mut()
            .unwrap()
            .remove("provider_layout");
        assert!(
            parse_import(&serde_json::to_vec(&legacy).unwrap())
                .unwrap()
                .preferences
                .provider_layout
                .is_default()
        );
        legacy["summary"]
            .as_object_mut()
            .unwrap()
            .remove("indicator_style");
        assert_eq!(
            parse_import(&serde_json::to_vec(&legacy).unwrap())
                .unwrap()
                .preferences
                .indicator_style,
            IndicatorStyle::Ring
        );
    }

    #[test]
    fn export_whitelists_safe_fields_and_excludes_credentials_and_ids() {
        let mut settings = Settings::default();
        settings.set_default_account(Provider::Kimi, 7);
        let bundle = ExportBundle::from_parts(&settings, &Preferences::default(), &config());
        let json = bundle.to_json().unwrap();
        for forbidden in [
            "dpapi",
            "secret",
            "token",
            "authorization",
            "header",
            "path",
            "account_id",
            "default_account",
        ] {
            assert!(
                !json.contains(forbidden),
                "unexpected {forbidden} in {json}"
            );
        }
        let value: Value = serde_json::from_str(&json).unwrap();
        assert!(value["accounts"][0].get("enabled").is_none());
        assert!(value["accounts"][0].get("id").is_none());
        let parsed = parse_import(json.as_bytes()).unwrap();
        assert_eq!(parsed.accounts.len(), 1);
        assert_eq!(parsed.accounts[0].provider, Provider::Kimi);
        assert!(parsed.settings.default_accounts.is_empty());
        assert_eq!(parsed.settings.language, Language::ZhCn);
    }

    #[test]
    fn invalid_version_format_and_fields_are_rejected() {
        let bundle =
            ExportBundle::from_parts(&Settings::default(), &Preferences::default(), &config());
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["schema_version"] = serde_json::json!(2);
        assert_eq!(
            parse_import(serde_json::to_vec(&value).unwrap().as_slice()),
            Err(ImportError::Version)
        );
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["format"] = serde_json::json!("other");
        assert_eq!(
            parse_import(serde_json::to_vec(&value).unwrap().as_slice()),
            Err(ImportError::UnsupportedFormat)
        );
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["secret"] = serde_json::json!("fictional-key");
        assert_eq!(
            parse_import(serde_json::to_vec(&value).unwrap().as_slice()),
            Err(ImportError::Invalid)
        );
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["settings"]["alerts"]["emergency_percent"] = serde_json::json!(50);
        value["settings"]["alerts"]["warning_percent"] = serde_json::json!(20);
        assert_eq!(
            parse_import(serde_json::to_vec(&value).unwrap().as_slice()),
            Err(ImportError::InvalidSettings)
        );
        assert_eq!(parse_import(b"{}"), Err(ImportError::Invalid));
        assert_eq!(
            parse_import(&vec![b' '; MAX_EXPORT_BYTES + 1]),
            Err(ImportError::TooLarge)
        );
    }

    #[test]
    fn import_dedupes_accounts_and_clears_local_bindings() {
        let mut settings = Settings::default();
        settings.set_default_account(Provider::Kimi, 7);
        let bundle = ExportBundle::from_parts(&settings, &Preferences::default(), &config());
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["accounts"] = serde_json::json!([
            {"provider":"deepseek","alias":"个人"},
            {"provider":"deepseek","alias":"个人"}
        ]);
        let plan = parse_import(serde_json::to_vec(&value).unwrap().as_slice()).unwrap();
        assert_eq!(plan.accounts.len(), 1);
        assert_eq!(plan.accounts[0].alias, "个人");
        assert!(plan.settings.default_accounts.is_empty());
        assert!(!imported_account_disabled());
        let plan = plan.with_local_autostart(true);
        assert!(plan.settings.autostart);
    }

    #[test]
    fn legacy_resident_in_import_or_export_is_normalized_to_false() {
        let bundle =
            ExportBundle::from_parts(&Settings::default(), &Preferences::default(), &config());
        let mut value = serde_json::to_value(&bundle).unwrap();
        value["settings"]["alerts"]["character_resident"] = serde_json::json!(true);
        let plan = parse_import(serde_json::to_vec(&value).unwrap().as_slice()).unwrap();
        assert!(!plan.settings.alerts.character_resident);
        let mut settings = Settings::default();
        settings.alerts.character_resident = true;
        let exported = ExportBundle::from_parts(&settings, &Preferences::default(), &config())
            .to_json()
            .unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(value["settings"]["alerts"]["character_resident"], false);
    }
}
