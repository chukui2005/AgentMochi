//! 任务栏与通知区域共享同一份右键菜单。

use crate::{
    Panel,
    autostart::{AutostartState, AutostartView},
};
use agentmochi_core::settings::Language;

pub const ABOUT_LABEL: &str = "关于 AgentMochi";
pub const AUTOSTART_LABEL: &str = "登录时自动启动";
pub const EXIT_LABEL: &str = "退出";
pub const SHOW_LABEL: &str = "显示任务栏用量";
pub const HIDE_LABEL: &str = "隐藏任务栏用量";
pub const OVERVIEW_LABEL: &str = "总览";
pub const REFRESH_PICK_LABEL: &str = "刷新账号…";
pub const SETTINGS_LABEL: &str = "设置…";
/// 栏内和通知区共用菜单。勾选隐私时以最近一次保存的偏好为准。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuModel {
    pub visible_label: &'static str,
    pub overview: &'static str,
    pub refresh: &'static str,
    pub about: &'static str,
    pub autostart_label: String,
    pub autostart_checked: bool,
    pub settings: &'static str,
    pub privacy: &'static str,
    pub exit: &'static str,
}

#[cfg(test)]
pub fn model(view: &AutostartView, panel: &Panel) -> TrayMenuModel {
    model_for(view, panel, panel.language)
}

pub fn model_for(view: &AutostartView, panel: &Panel, language: Language) -> TrayMenuModel {
    let english = language.is_en();
    let (autostart_label, autostart_checked) = match &view.command {
        Err(_) => (
            if english {
                "Start on sign-in (invalid or too long path)".to_owned()
            } else {
                format!("{AUTOSTART_LABEL}（路径无效或过长）")
            },
            false,
        ),
        Ok(_) => match &view.state {
            AutostartState::Enabled => (
                if english {
                    "Start on sign-in".to_owned()
                } else {
                    AUTOSTART_LABEL.to_string()
                },
                true,
            ),
            AutostartState::Disabled => (
                if english {
                    "Start on sign-in".to_owned()
                } else {
                    AUTOSTART_LABEL.to_string()
                },
                false,
            ),
            AutostartState::Foreign => (
                if english {
                    "Start on sign-in (value conflict)".to_owned()
                } else {
                    format!("{AUTOSTART_LABEL}（同名值冲突）")
                },
                false,
            ),
            AutostartState::Unreadable(_) => (
                if english {
                    "Start on sign-in (unreadable)".to_owned()
                } else {
                    format!("{AUTOSTART_LABEL}（无法读取）")
                },
                false,
            ),
        },
    };
    TrayMenuModel {
        visible_label: if english {
            if panel.preferences.visible {
                "Hide taskbar usage"
            } else {
                "Show taskbar usage"
            }
        } else if panel.preferences.visible {
            HIDE_LABEL
        } else {
            SHOW_LABEL
        },
        overview: if english { "Overview" } else { OVERVIEW_LABEL },
        refresh: if english {
            "Refresh account…"
        } else {
            REFRESH_PICK_LABEL
        },
        about: if english {
            "About AgentMochi"
        } else {
            ABOUT_LABEL
        },
        autostart_label,
        autostart_checked,
        privacy: if english {
            "Privacy mode"
        } else {
            "隐私模式"
        },
        settings: if english {
            "Settings…"
        } else {
            SETTINGS_LABEL
        },
        exit: if english { "Exit" } else { EXIT_LABEL },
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

    fn panel(visible: bool) -> Panel {
        let mut p = Panel::default();
        p.preferences.visible = visible;
        p
    }
    #[test]
    fn menu_has_only_real_actions_and_reflects_autostart_state() {
        let command = autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap();
        let shown = panel(true);

        let disabled = model(
            &view_with(Ok(command.clone()), AutostartState::Disabled),
            &shown,
        );
        assert_eq!(disabled.about, "关于 AgentMochi");
        assert_eq!(disabled.exit, "退出");
        assert_eq!(disabled.autostart_label, "登录时自动启动");
        assert!(!disabled.autostart_checked);
        // 托盘新增的显示/隐藏、总览与刷新入口都指向已实现的操作。
        assert_eq!(disabled.visible_label, "隐藏任务栏用量");
        assert_eq!(disabled.overview, "总览");
        assert_eq!(disabled.refresh, "刷新账号…");
        assert_eq!(disabled.settings, "设置…");
        assert_eq!(disabled.privacy, "隐私模式");
        assert_eq!(
            model(
                &view_with(Ok(command.clone()), AutostartState::Disabled),
                &panel(false)
            )
            .visible_label,
            "显示任务栏用量"
        );

        let enabled = model(&view_with(Ok(command), AutostartState::Enabled), &shown);
        assert!(enabled.autostart_checked);
        assert_eq!(enabled.autostart_label, "登录时自动启动");

        let foreign = model(
            &view_with(
                Ok(autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap()),
                AutostartState::Foreign,
            ),
            &shown,
        );
        assert!(!foreign.autostart_checked);
        assert!(foreign.autostart_label.contains("冲突"));

        let unreadable = model(
            &view_with(
                Ok(autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap()),
                AutostartState::Unreadable(AutostartError::Read(5)),
            ),
            &shown,
        );
        assert!(!unreadable.autostart_checked);
        assert!(unreadable.autostart_label.contains("无法读取"));

        let too_long = model(
            &view_with(
                Err(AutostartError::CommandTooLong { units: 300 }),
                AutostartState::Unreadable(AutostartError::CommandTooLong { units: 300 }),
            ),
            &shown,
        );
        assert!(!too_long.autostart_checked);
        assert!(too_long.autostart_label.contains("路径无效或过长"));
    }

    #[test]
    fn english_menu_is_localized_without_hiding_real_entries() {
        let panel = panel(true);
        let command = autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap();
        let menu = model_for(
            &view_with(Ok(command), AutostartState::Disabled),
            &panel,
            agentmochi_core::settings::Language::EnUs,
        );
        assert_eq!(menu.settings, "Settings…");
        assert_eq!(menu.privacy, "Privacy mode");
        assert_eq!(menu.exit, "Exit");
        assert_eq!(menu.autostart_label, "Start on sign-in");
        assert_eq!(menu.visible_label, "Hide taskbar usage");
    }
}
