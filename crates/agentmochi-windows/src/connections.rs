//! Only the settings process sees paths. The tray gets a bounded Codex reading
//! or a wake-up, never an executable, command, API key or raw server response.
use agentmochi_core::model::{Account, Provider};
use std::sync::Arc;

pub type Connector = Arc<dyn Fn(Job) -> Result<Report, State> + Send + Sync>;
pub enum Job {
    Inspect,
    Test(Account, String),
    Enable(Account, u32),
    Disable(Account),
}
#[derive(Clone)]
pub struct Entry {
    pub account: Account,
    pub monitoring: bool,
    pub target: Option<String>,
    pub bridge: Option<String>,
}

#[derive(Default)]
pub struct Report {
    pub entries: Vec<Entry>,
    pub detected: Vec<(Provider, String)>,
    pub interval: u32,
    pub session: Option<String>,
    pub state: State,
}

#[derive(Debug, Default, PartialEq, Eq, Copy, Clone)]
pub enum State {
    #[default]
    Ready,
    Success,
    Enabled,
    Disabled,
    Changed,
    InvalidPath,
    Unsupported,
    Auth,
    Waiting,
    Expired,
    Limited,
    Failed,
}

impl State {
    pub fn label(self, en: bool) -> &'static str {
        let (zh, eng) = match self {
            Self::Ready => ("", ""),
            Self::Success => ("连接成功，已刷新用量。", "Connected. Usage refreshed."),
            Self::Enabled => ("已授权后台监控。", "Monitoring enabled."),
            Self::Disabled => ("已撤销后台监控。", "Monitoring stopped."),
            Self::Changed => (
                "账号或设置已变更，请重新检测。",
                "Settings changed. Detect again.",
            ),
            Self::InvalidPath => (
                "请选择正确的本机可执行文件。",
                "Check the local executable path.",
            ),
            Self::Unsupported => ("当前服务仅支持本地记录。", "Local entry only."),
            Self::Auth => (
                "请检查密钥或在原应用中登录后重试。",
                "Check your key or sign in to the original app.",
            ),
            Self::Waiting => (
                "尚未收到额度，请检查状态栏桥接。",
                "Waiting for a status line sample.",
            ),
            Self::Expired => (
                "上次样本已过期，等待新的用量数据。",
                "The sample expired. Waiting for new data.",
            ),
            Self::Limited => (
                "服务暂时限流，请稍后再试。",
                "Rate limited. Try again later.",
            ),
            Self::Failed => (
                "操作未完成，请检查连接或本机配置。",
                "Check the connection and local settings.",
            ),
        };
        if en { eng } else { zh }
    }
}
