//! The settings IPC channel only returns a bounded Codex reading or a wake-up.
//! A runtime binding is saved locally by the connector after explicit approval.
use agentmochi_core::model::{Account, Provider};
use std::sync::Arc;

pub type Connector = Arc<dyn Fn(Job) -> Result<Report, State> + Send + Sync>;
pub enum Job {
    Inspect,
    Test(Account, String),
    TestCodexOAuth(Account),
    SaveKey(Account, zeroize::Zeroizing<String>),
    Enable(Account, u32),
    EnableRuntime(Account, u32, RuntimeSource),
    /// Refresh the existing grant, never launch a path supplied by the UI.
    RefreshRuntime(Account, u64),
    Disable(Account),
}
#[derive(Clone, PartialEq, Eq)]
pub enum RuntimeSource {
    Program(String),
    CodexOAuth,
}

#[derive(Clone)]
pub struct ApprovedRuntime {
    pub source: RuntimeSource,
    pub generation: u64,
    /// A previous attempt produced no usable reading. Keep showing recovery
    /// guidance when the connection page is reopened without running a query.
    pub retrying: bool,
}

#[derive(Clone)]
pub struct Entry {
    pub account: Account,
    pub monitoring: bool,
    /// A matching authorization still exists but authentication failed.
    pub paused: bool,
    /// The approved source for this account, never a discovery suggestion.
    pub runtime: Option<ApprovedRuntime>,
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
    RuntimeConflict,
    RuntimeChanged,
    Unsupported,
    Auth,
    Forbidden,
    Rejected,
    KeySaved,
    Waiting,
    Expired,
    Limited,
    Timeout,
    Network,
    NoReading,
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
            Self::RuntimeConflict => (
                "请先关闭此服务其他账号的监控。",
                "Stop monitoring the other account for this service first.",
            ),
            Self::RuntimeChanged => (
                "程序或登录已变更，请关闭监控后重新授权。",
                "Program or sign-in changed. Stop monitoring and authorize again.",
            ),
            Self::Unsupported => ("当前服务仅支持本地记录。", "Local entry only."),
            Self::Auth => (
                "请检查密钥或在原应用中登录后重试。",
                "Check your key or sign in to the original app.",
            ),
            Self::Forbidden => (
                "权限不足，请检查密钥的查询权限。",
                "Access denied. Check the key’s permissions.",
            ),
            Self::Rejected => (
                "服务拒绝了查询，请检查账号和套餐状态。",
                "Request rejected. Check the account and plan.",
            ),
            Self::KeySaved => (
                "已在本机加密保存，尚未查询。",
                "Key saved locally. No query sent.",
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
            Self::Timeout => (
                "查询超时，请稍后重试。",
                "Request timed out. Try again later.",
            ),
            Self::Network => (
                "无法连接服务，请检查网络后重试。",
                "Check your connection and retry.",
            ),
            Self::NoReading => (
                "未收到有效用量，请稍后重试。",
                "No usage data returned. Try again later.",
            ),
            Self::Failed => (
                "操作未完成，请检查连接或本机配置。",
                "Check the connection and local settings.",
            ),
        };
        if en { eng } else { zh }
    }
}
