//! Windows 原生桌面集成。
//!
//! 提供显式托盘入口、右键菜单和可选的登录自启；未授权账号不读取凭据、不联网，
//! 已授权账号在单实例成功后按配置间隔后台采集。

#[cfg(windows)]
mod alert_position;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod character;
#[cfg(windows)]
pub use character::has_custom_sprite;
#[cfg(windows)]
mod character_window;
pub mod connections;
#[cfg(windows)]
mod dashboard;
#[cfg(windows)]
mod details;
#[cfg(windows)]
mod glass;
pub mod hd;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
pub mod installer;
#[cfg(windows)]
mod interact;
#[cfg(windows)]
mod lifecycle;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod panels;
#[cfg(windows)]
mod ring;
pub mod services;
#[cfg(windows)]
mod settings_host;
#[cfg(windows)]
mod settings_window;
#[cfg(windows)]
pub use settings_host::run as run_settings_window;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod tray;

use std::fmt;

/// 托盘启动或运行期间的可报告错误，不包含用户数据或凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayError {
    Unsupported,
    Instance(u32),
    Executable,
    Module(u32),
    Class(u32),
    Window(u32),
    Icon(u32),
    Message(u32),
    ShellNotReady,
    MessageLoop(u32),
}

impl fmt::Display for TrayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => write!(f, "当前平台不支持 Windows 托盘"),
            Self::Instance(code) => write!(f, "无法创建托盘单实例互斥量（Windows 错误 {code}）"),
            Self::Executable => write!(f, "无法确定当前程序路径，未启动托盘"),
            Self::Module(code) => write!(f, "无法获取当前程序模块（Windows 错误 {code}）"),
            Self::Class(code) => write!(f, "无法注册托盘窗口类（Windows 错误 {code}）"),
            Self::Window(code) => write!(f, "无法创建托盘隐藏窗口（Windows 错误 {code}）"),
            Self::Icon(code) => write!(f, "无法创建托盘图标（Windows 错误 {code}）"),
            Self::Message(code) => write!(f, "无法注册托盘系统消息（Windows 错误 {code}）"),
            Self::ShellNotReady => {
                write!(f, "Windows 通知区域未就绪，托盘图标未能创建，程序已退出")
            }
            Self::MessageLoop(code) => write!(f, "托盘消息循环异常退出（错误 {code}）"),
        }
    }
}

impl std::error::Error for TrayError {}

use agentmochi_core::{
    alerts::EventKind,
    model::{Account, Provider},
    risk::RiskLevel,
    settings::{Language, Settings, SettingsForm},
    summary::{Preferences, Summary},
};

/// Additional geometry for the selected account only. Upper arc is the shorter window.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum RingStyle {
    #[default]
    Standard,
    Balance,
    Split([(u8, agentmochi_core::summary::Tone); 2]),
}

/// Presentation metadata in the same order as Summary::cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Indicator {
    pub account_id: u64,
    pub ring_style: RingStyle,
    /// Trusted compact balance, omitted in privacy mode.
    pub amount: Option<String>,
}

/// An immutable local snapshot shared by hit testing, hover and details.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    /// Settings lists disabled accounts too, without adding them to the dashboard.
    pub inactive_accounts: Vec<agentmochi_core::model::Account>,
    pub sprite_links: agentmochi_core::sprites::Links,
    pub summary: Summary,
    pub indicators: Vec<Indicator>,
    pub preferences: Preferences,
    pub rows: Vec<Detail>,
    pub notice: String,
    pub language: Language,
}

impl Panel {
    pub fn account_at(&self, index: usize) -> Option<u64> {
        self.indicators.get(index).map(|i| i.account_id)
    }
}

/// Short, already localized facts for the hover card. Never slice the detail
/// text to make a preview: its first few lines are administrative metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverSummary {
    pub status: String,
    pub readings: Vec<HoverReading>,
    /// The ring's primary reading may be the longer of two displayed periods.
    pub primary: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverReading {
    pub label: String,
    pub value: String,
    pub reset: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    pub account: Account,
    /// Keep the dispatch identity intact and redact it only for presentation.
    pub private: bool,
    pub urgent: bool,
    pub hover: std::sync::Arc<HoverSummary>,
    /// Fixed labels and sanitized values only. No credentials or raw upstream text.
    pub lines: Vec<String>,
    /// None when refresh is unavailable. Otherwise a one-shot consent prompt.
    pub confirmation: Option<String>,
}

impl Detail {
    fn refresh_scope(&self) -> Option<&str> {
        self.confirmation
            .as_deref()
            .filter(|s| self.account.enabled && !self.private && !s.trim().is_empty())
    }

    pub fn public_alias(&self) -> &str {
        if self.private {
            "••••"
        } else {
            &self.account.alias
        }
    }
}

/// A refresh may invalidate an old notice without announcing a recovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlertChange {
    Show(UiEvent),
    Clear(Provider, u64),
}

impl AlertChange {
    pub fn account(&self) -> (Provider, u64) {
        match self {
            Self::Show(event) => (event.provider, event.account_id),
            Self::Clear(provider, id) => (*provider, *id),
        }
    }
}

/// 提醒事件到托盘 UI 的安全载荷：角色由 provider 决定，账号标签在标题/正文中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiEvent {
    pub account_id: u64,
    pub provider: Provider,
    pub kind: EventKind,
    pub level: RiskLevel,
    pub metric_key: String,
    pub period_key: String,
    /// A quota warning must not outlive the window it describes.
    pub reset_at_unix: Option<i64>,
    pub title: String,
    pub body: String,
    pub language: Language,
}

impl UiEvent {
    #[cfg(windows)]
    fn quota_expired_at(&self, now_unix: i64) -> bool {
        self.reset_at_unix.is_some_and(|reset| reset <= now_unix)
    }

    #[cfg(windows)]
    fn same_trigger(&self, next: &Self) -> bool {
        self.kind == next.kind
            && self.level == next.level
            && self.metric_key == next.metric_key
            && self.period_key == next.period_key
            && self.reset_at_unix == next.reset_at_unix
    }

    /// Authentication failures and transient errors share a visual, not a severity.
    #[cfg(windows)]
    fn priority(&self) -> (RiskLevel, u8) {
        let order = match self.kind {
            EventKind::Wilted => 3,
            EventKind::Panic => 2,
            EventKind::Sleepy => 1,
            EventKind::Error | EventKind::Recovered => 0,
        };
        (self.level, order)
    }

    #[cfg(all(test, windows))]
    fn sample(account_id: u64, kind: EventKind) -> Self {
        Self {
            provider: Provider::Deepseek,
            account_id,
            kind,
            metric_key: "quota".into(),
            period_key: "today".into(),
            reset_at_unix: None,
            level: match kind {
                EventKind::Wilted | EventKind::Panic => RiskLevel::Emergency,
                EventKind::Sleepy | EventKind::Error => RiskLevel::Warning,
                EventKind::Recovered => RiskLevel::Normal,
            },
            title: "AgentMochi · DeepSeek · Demo".into(),
            body: String::new(),
            language: Language::ZhCn,
        }
    }

    pub fn redact(&mut self, service: &str, language: Language) {
        self.title = service.into();
        self.language = language;
        self.body = agentmochi_core::settings::localized(
            language,
            "用量状态有变化，请查看 AgentMochi。",
            "Usage changed. Check AgentMochi.",
        );
    }
}

/// 只有额度首次进入预警或风险升级（含预测慌张）才弹 精灵；
/// 恢复与查询异常只更新摘要/明细（并可走应用内文字渠道），不弹角色。
pub fn event_shows_character(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Sleepy | EventKind::Wilted | EventKind::Panic
    )
}

/// A single user confirmation. Carry the scope up to the final enqueue check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshConsent {
    account: Account,
    text: String,
    language: Language,
}

/// Created only after comparing the confirmation with the latest publication.
#[derive(Debug)]
#[non_exhaustive]
pub struct VerifiedRefresh {
    pub account: Account,
    pub language: Language,
}

impl RefreshConsent {
    pub fn for_row(row: &Detail, language: Language) -> Option<Self> {
        let text = row.refresh_scope()?;
        Some(Self {
            account: row.account.clone(),
            text: text.to_owned(),
            language,
        })
    }

    fn matches(&self, row: &Detail, language: Language) -> bool {
        self.account == row.account
            && self.language == language
            && row.refresh_scope() == Some(self.text.as_str())
    }

    /// Use the latest published panel and privacy policy, not the last painted frame.
    pub fn verify(self, current: &TraySnapshot, privacy: Option<bool>) -> Option<VerifiedRefresh> {
        if privacy != Some(false)
            || current.settings.privacy
            || current.settings.language != self.language
        {
            return None;
        }
        current
            .panel
            .rows
            .iter()
            .any(|row| self.matches(row, current.panel.language))
            .then_some(VerifiedRefresh {
                account: self.account,
                language: self.language,
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Refresh(RefreshConsent),
    Pin(Provider, bool),
    Urgent(bool),
    Visible(bool),
    SetPrivacy {
        enabled: bool,
        language: Language,
    },
    SelectViewAccount(Account),
    ApplySettings(Box<SettingsForm>),
    /// 静音指定账号的提醒（默认一小时）。
    MuteAlerts {
        provider: Provider,
        account_id: u64,
        seconds: i64,
    },
}

impl Action {
    pub fn edits_privacy(&self) -> bool {
        matches!(self, Self::SetPrivacy { .. })
            || matches!(self, Self::ApplySettings(form) if form.requested_privacy().is_some())
    }
}

// Credentials travel directly to the account worker, never through debug-printable actions.
pub type AccountCreator = std::sync::Arc<
    dyn Fn(Provider, String, zeroize::Zeroizing<String>) -> Option<u64> + Send + Sync,
>;

/// Panel data, privacy policy and settings interval from the same refresh.
#[derive(Clone)]
pub struct TraySnapshot {
    pub panel: Panel,
    pub settings: Settings,
    pub refresh_seconds: u32,
}

/// 托盘单实例成功后可启动的后台任务；由 CLI 注入，退出清理时调用 stop。
pub trait TrayBackground {
    fn accounts_changed(&self) {}
    fn session_reading(&self, _reading: &str) {}
    fn account_creator(&self) -> Option<AccountCreator> {
        None
    }
    fn dashboard_loader(&self) -> Option<agentmochi_ui::Loader> {
        None
    }
    fn start(&mut self);
    /// The optional wake-up runs once, after publishing the first local snapshot.
    /// It must not wait for the window thread. Polling remains the fallback.
    fn start_with_first_panel(&mut self, _ready: Box<dyn FnOnce() + Send>) {
        self.start();
    }
    /// Notify the tray only after a new privacy policy and its matching panel are published.
    fn start_with_panel_events(
        &mut self,
        first: Box<dyn FnOnce() + Send>,
        _privacy_changed: Box<dyn Fn() + Send>,
    ) {
        self.start_with_first_panel(first);
    }
    /// None while the initial privacy setting or a pending write is unconfirmed.
    fn menu_privacy(&self) -> Option<bool> {
        Some(self.settings().privacy)
    }
    fn stop(&mut self);
    fn snapshot(&self) -> TraySnapshot {
        TraySnapshot {
            panel: self.panel(),
            settings: self.settings(),
            refresh_seconds: self.refresh_seconds(),
        }
    }
    fn panel(&self) -> Panel {
        Panel {
            summary: self.summary(),
            ..Panel::default()
        }
    }
    /// Nonblocking. False if the worker cannot accept this action.
    fn dispatch(&self, _action: Action) -> bool {
        false
    }
    /// 当前任务栏摘要；默认空摘要（不显示摘要窗）。
    fn summary(&self) -> agentmochi_core::summary::Summary {
        Default::default()
    }
    /// 当前本地设置的内存快照；默认返回安全默认值。
    fn settings(&self) -> Settings {
        Settings::default()
    }
    /// 当前配置的刷新间隔（秒），供设置窗口展示。
    fn refresh_seconds(&self) -> u32 {
        180
    }
    /// Preserve enqueue times so the UI can apply any suppression since the last poll.
    fn take_events(&self) -> Vec<(std::time::Instant, AlertChange)> {
        Vec::new()
    }
}

/// 前台是否全屏（由覆盖窗的同一判定逻辑提供）。
pub fn desktop_fullscreen() -> bool {
    #[cfg(windows)]
    {
        overlay::desktop_fullscreen()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 系统勿扰/专注/演示/锁屏等禁止通知状态。
pub fn desktop_dnd() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{
            QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, SHQueryUserNotificationState,
        };
        let mut state: i32 = 0;
        // SAFETY: SHQueryUserNotificationState writes the enum value to the valid pointer.
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        if hr < 0 {
            return false;
        }
        !matches!(state, QUNS_ACCEPTS_NOTIFICATIONS | QUNS_APP)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 启动托盘入口。在 `agentmochi tray` 时调用。
pub fn run_tray() -> Result<(), TrayError> {
    run_tray_with(None)
}

/// 与 [`run_tray`] 相同，但在单实例成功后启动注入的后台任务。
pub fn run_tray_with(background: Option<Box<dyn TrayBackground>>) -> Result<(), TrayError> {
    launch(background, false)
}
#[cfg(windows)]
fn app_data_root() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("AgentMochi"))
}

/// Interactive launch also activates an existing instance.
pub fn launch_dashboard(background: Option<Box<dyn TrayBackground>>) -> Result<(), TrayError> {
    let result = launch(background, true);
    #[cfg(windows)]
    if let Err(error) = &result {
        // A failed launch may precede the first published settings snapshot.
        let language = app_data_root()
            .map(|root| {
                agentmochi_core::settings::SettingsStore::new(root)
                    .load_or_default()
                    .language
            })
            .unwrap_or_default();
        tray::launch_error(error, language).standalone();
    }
    result
}
fn launch(background: Option<Box<dyn TrayBackground>>, interactive: bool) -> Result<(), TrayError> {
    #[cfg(windows)]
    {
        tray::run(background, interactive)
    }
    #[cfg(not(windows))]
    {
        let _ = (background, interactive);
        Err(TrayError::Unsupported)
    }
}

#[cfg(all(test, windows))]
fn save_frame(
    name: &str,
    width: u32,
    height: u32,
    color: png::ColorType,
    bytes: impl FnOnce() -> Vec<u8>,
) {
    let Some(dir) = std::env::var_os("MOCHI_SETTINGS_FRAMES") else {
        return;
    };
    let file = std::path::PathBuf::from(dir).join(format!("{name}.png"));
    let mut encoder = png::Encoder::new(std::fs::File::create(file).unwrap(), width, height);
    encoder.set_color(color);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&bytes())
        .unwrap();
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
