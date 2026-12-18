//! 右键菜单模型：只包含已实现的中文操作，不放置假入口。

use crate::autostart::{AutostartState, AutostartView};

pub const ABOUT_LABEL: &str = "关于 AgentMochi";
pub const AUTOSTART_LABEL: &str = "登录时自动启动";
pub const EXIT_LABEL: &str = "退出";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuModel {
    pub about: &'static str,
    pub autostart_label: String,
    pub autostart_checked: bool,
    pub exit: &'static str,
}

pub fn model(view: &AutostartView) -> MenuModel {
    let (autostart_label, autostart_checked) = match &view.command {
        Err(_) => (format!("{AUTOSTART_LABEL}（路径无效或过长）"), false),
        Ok(_) => match &view.state {
            AutostartState::Enabled => (AUTOSTART_LABEL.to_string(), true),
            AutostartState::Disabled => (AUTOSTART_LABEL.to_string(), false),
            AutostartState::Foreign => (format!("{AUTOSTART_LABEL}（同名值冲突）"), false),
            AutostartState::Unreadable(_) => (format!("{AUTOSTART_LABEL}（无法读取）"), false),
        },
    };
    MenuModel {
        about: ABOUT_LABEL,
        autostart_label,
        autostart_checked,
        exit: EXIT_LABEL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autostart::{AutostartError, autostart_command};
    use std::path::Path;

    fn view_with(command: Result<String, AutostartError>, state: AutostartState) -> AutostartView {
        AutostartView { command, state }
    }

    #[test]
    fn menu_has_only_real_actions_and_reflects_autostart_state() {
        let command = autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap();

        let disabled = model(&view_with(Ok(command.clone()), AutostartState::Disabled));
        assert_eq!(disabled.about, "关于 AgentMochi");
        assert_eq!(disabled.exit, "退出");
        assert_eq!(disabled.autostart_label, "登录时自动启动");
        assert!(!disabled.autostart_checked);

        let enabled = model(&view_with(Ok(command), AutostartState::Enabled));
        assert!(enabled.autostart_checked);
        assert_eq!(enabled.autostart_label, "登录时自动启动");

        let foreign = model(&view_with(
            Ok(autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap()),
            AutostartState::Foreign,
        ));
        assert!(!foreign.autostart_checked);
        assert!(foreign.autostart_label.contains("冲突"));

        let unreadable = model(&view_with(
            Ok(autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap()),
            AutostartState::Unreadable(AutostartError::Read(5)),
        ));
        assert!(!unreadable.autostart_checked);
        assert!(unreadable.autostart_label.contains("无法读取"));

        let too_long = model(&view_with(
            Err(AutostartError::CommandTooLong { units: 300 }),
            AutostartState::Unreadable(AutostartError::CommandTooLong { units: 300 }),
        ));
        assert!(!too_long.autostart_checked);
        assert!(too_long.autostart_label.contains("路径无效或过长"));
    }
}
