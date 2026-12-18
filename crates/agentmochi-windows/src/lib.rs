//! Windows 原生桌面集成。
//!
//! 提供显式托盘入口、右键菜单和可选的登录自启；未授权账号不读取凭据、不联网，
//! 已授权账号在单实例成功后按配置间隔后台采集。

#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod lifecycle;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod overlay;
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

/// 托盘单实例成功后可启动的后台任务；由 CLI 注入，退出清理时调用 stop。
pub trait TrayBackground {
    fn start(&mut self);
    fn stop(&mut self);
    /// 当前任务栏摘要；默认空摘要（不显示摘要窗）。
    fn summary(&self) -> agentmochi_core::summary::Summary {
        Default::default()
    }
}

/// 启动托盘入口。仅在显式 `agentmochi tray` 时调用。
pub fn run_tray() -> Result<(), TrayError> {
    run_tray_with(None)
}

/// 与 [`run_tray`] 相同，但在单实例成功后启动注入的后台任务。
pub fn run_tray_with(background: Option<Box<dyn TrayBackground>>) -> Result<(), TrayError> {
    #[cfg(windows)]
    {
        tray::run(background)
    }
    #[cfg(not(windows))]
    {
        let _ = background;
        Err(TrayError::Unsupported)
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
