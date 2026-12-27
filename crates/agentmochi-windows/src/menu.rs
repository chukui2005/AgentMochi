//! 右键菜单模型：托盘菜单与摘要窗右键菜单都只包含已实现的中文操作，不放置假入口。

use crate::{
    Panel,
    autostart::{AutostartState, AutostartView},
    interact::{self, RefreshPlan, Target, View},
};
use agentmochi_core::{
    model::Provider,
    settings::Language,
    summary::{MAX_PINS, Summary, SummaryMode, URGENT_MARK, provider_mark},
};

pub const ABOUT_LABEL: &str = "关于 AgentMochi";
pub const AUTOSTART_LABEL: &str = "登录时自动启动";
pub const EXIT_LABEL: &str = "退出";
pub const SHOW_LABEL: &str = "显示任务栏摘要";
pub const HIDE_LABEL: &str = "隐藏任务栏摘要";
pub const OVERVIEW_LABEL: &str = "总览";
pub const REFRESH_PICK_LABEL: &str = "刷新账号…";
pub const SLOTS_TWO_LABEL: &str = "智能模式：2 格";
pub const SLOTS_THREE_LABEL: &str = "智能模式：3 格";
pub const URGENT_FIRST_LABEL: &str = "告急优先";
pub const SETTINGS_LABEL: &str = "设置…";
pub const MODE_TITLE_ZH: &str = "显示模式";
pub const MODE_TITLE_EN: &str = "Display mode";

pub fn mode_title(language: Language) -> &'static str {
    if language.is_en() {
        MODE_TITLE_EN
    } else {
        MODE_TITLE_ZH
    }
}

pub fn mode_label(language: Language, mode: SummaryMode) -> &'static str {
    match (language.is_en(), mode) {
        (false, SummaryMode::Ball) => "用量环",
        (true, SummaryMode::Ball) => "Quota ring",
        (false, SummaryMode::Smart) => "智能",
        (false, SummaryMode::Quiet) => "安静",
        (false, SummaryMode::Fixed) => "固定",
        (false, SummaryMode::DotMatrix) => "点阵",
        (false, SummaryMode::Carousel) => "轮播",
        (false, SummaryMode::Active) => "活跃",
        (true, SummaryMode::Smart) => "Smart",
        (true, SummaryMode::Quiet) => "Quiet",
        (true, SummaryMode::Fixed) => "Fixed",
        (true, SummaryMode::DotMatrix) => "Dot matrix",
        (true, SummaryMode::Carousel) => "Carousel",
        (true, SummaryMode::Active) => "Active",
    }
}

/// 菜单文本把 `&` 转义为 `&&`，避免账号别名被 Win32 当成加速键前缀。
pub fn escape_menu_label(text: &str) -> String {
    text.replace('&', "&&")
}

/// 托盘右键菜单：显示/隐藏、总览、刷新入口、关于、自启与退出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuModel {
    pub visible_label: &'static str,
    pub overview: &'static str,
    pub refresh: &'static str,
    pub about: &'static str,
    pub autostart_label: String,
    pub autostart_checked: bool,
    pub settings: &'static str,
    pub mode: SummaryMode,
    pub mode_title: &'static str,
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
                "Hide taskbar summary"
            } else {
                "Show taskbar summary"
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
        settings: if english {
            "Settings…"
        } else {
            SETTINGS_LABEL
        },
        mode: panel.preferences.mode,
        mode_title: mode_title(language),
        exit: if english { "Exit" } else { EXIT_LABEL },
    }
}

/// 摘要窗右键菜单：刷新、置顶、模式、显示设置、总览与退出。
///
/// 刷新与置顶只在目标确有对应账号时出现；置顶达到上限时禁用并写明原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuModel {
    pub refresh_label: Option<String>,
    pub pin_label: Option<String>,
    pub pin_provider: Option<Provider>,
    pub pin_checked: bool,
    pub pin_enabled: bool,
    pub slots: u8,
    pub urgent_first: bool,
    pub mode: SummaryMode,
    pub mode_title: &'static str,
    pub hide: &'static str,
    pub overview: &'static str,
    pub settings: &'static str,
    pub exit: &'static str,
}

pub fn context(target: &Target, panel: &Panel, summary: &Summary) -> ContextMenuModel {
    context_for(target, panel, summary, panel.language)
}

pub fn context_for(
    target: &Target,
    panel: &Panel,
    summary: &Summary,
    language: Language,
) -> ContextMenuModel {
    let english = language.is_en();
    let refresh_label = match interact::refresh_plan(panel, summary, target) {
        RefreshPlan::None => None,
        RefreshPlan::Single(row) => Some(format!(
            "{}{}{}",
            if english { "Refresh (" } else { "刷新（" },
            interact::truncate(row.public_alias(), interact::ALIAS_MAX_CHARS),
            if english { ")" } else { "）" }
        )),
        RefreshPlan::Group(_, count) => Some(if english {
            format!("Refresh… ({count} accounts)")
        } else {
            format!("刷新…（{count} 个账号）")
        }),
    };
    let mark = match target {
        Target::Cell(mark) if mark != URGENT_MARK => Some(mark.as_str()),
        _ => None,
    };
    let provider = mark.and_then(|mark| {
        panel
            .rows
            .iter()
            .find(|row| provider_mark(row.account.provider) == mark)
            .map(|row| row.account.provider)
    });
    let pinned = provider
        .map(|provider| panel.preferences.pins.contains(&provider))
        .unwrap_or(false);
    let enabled = pinned || panel.preferences.pins.len() < MAX_PINS;
    let pin_label = provider.zip(mark).map(|(_, mark)| match (pinned, enabled) {
        (true, _) => {
            if english {
                format!("Unpin {mark}")
            } else {
                format!("取消置顶 {mark}")
            }
        }
        (false, true) => {
            if english {
                format!("Pin {mark}")
            } else {
                format!("置顶 {mark}")
            }
        }
        (false, false) => {
            if english {
                format!("Pin {mark} (limit {MAX_PINS} reached)")
            } else {
                format!("置顶 {mark}（已达 {MAX_PINS} 家上限）")
            }
        }
    });
    ContextMenuModel {
        refresh_label,
        pin_label,
        pin_provider: provider,
        pin_checked: pinned,
        pin_enabled: enabled,
        slots: panel.preferences.slots,
        urgent_first: panel.preferences.urgent_first,
        mode: panel.preferences.mode,
        mode_title: mode_title(language),
        hide: if english {
            "Hide taskbar summary"
        } else {
            HIDE_LABEL
        },
        overview: if english { "Overview" } else { OVERVIEW_LABEL },
        settings: if english {
            "Settings…"
        } else {
            SETTINGS_LABEL
        },
        exit: if english { "Exit" } else { EXIT_LABEL },
    }
}

/// 摘要窗右键菜单命令，与 Win32 菜单项一一对应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextCommand {
    Pin,
    Slots(u8),
    Urgent(bool),
    Mode(SummaryMode),
    Hide,
    Overview,
    Settings,
    Exit,
}

impl ContextMenuModel {
    /// 把菜单命令映射为请求；置顶不可用时不下发，避免假入口。
    pub fn request(&self, command: ContextCommand) -> Option<interact::Request> {
        match command {
            ContextCommand::Pin => {
                if !self.pin_enabled {
                    return None;
                }
                let provider = self.pin_provider?;
                Some(interact::Request::Action(crate::Action::Pin(
                    provider,
                    !self.pin_checked,
                )))
            }
            ContextCommand::Slots(slots) => Some(interact::Request::Action(crate::Action::Slots(
                slots.clamp(2, 3),
            ))),
            ContextCommand::Urgent(enabled) => {
                Some(interact::Request::Action(crate::Action::Urgent(enabled)))
            }
            ContextCommand::Mode(mode) => {
                Some(interact::Request::Action(crate::Action::Mode(mode)))
            }
            ContextCommand::Hide => Some(interact::Request::Action(crate::Action::Visible(false))),
            ContextCommand::Overview => Some(interact::Request::Open(View::All)),
            ContextCommand::Settings => Some(interact::Request::OpenSettings),
            ContextCommand::Exit => Some(interact::Request::Exit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Detail;
    use crate::autostart::{AutostartError, autostart_command};
    use agentmochi_core::{
        model::Account,
        summary::{Cell, Preferences, Tone},
    };
    use std::path::Path;

    fn view_with(command: Result<String, AutostartError>, state: AutostartState) -> AutostartView {
        AutostartView { command, state }
    }

    fn detail(id: u64, provider: Provider, alias: &str, urgent: bool, confirm: bool) -> Detail {
        Detail {
            private: false,
            account: Account {
                id,
                provider,
                alias: alias.to_owned(),
                enabled: true,
            },
            urgent,
            hover: Default::default(),
            lines: vec!["窗口 45%".to_owned()],
            confirmation: confirm.then(|| format!("将刷新 {alias}，是否继续？")),
        }
    }

    fn panel(pins: Vec<Provider>, slots: u8, visible: bool) -> Panel {
        Panel {
            sprite_links: Default::default(),
            ball_account: None,
            ring_style: Default::default(),
            summary: Summary::default(),
            preferences: Preferences {
                visible,
                slots,
                pins,
                urgent_first: true,
                ..Preferences::default()
            },
            rows: vec![
                detail(1, Provider::Deepseek, "个人", false, true),
                detail(2, Provider::Deepseek, "工作", true, false),
                detail(3, Provider::Kimi, "测试", false, true),
            ],
            notice: String::new(),
            language: agentmochi_core::settings::Language::ZhCn,
        }
    }

    fn summary(cells: &[(&str, &str)], folded: usize) -> Summary {
        Summary {
            cells: cells
                .iter()
                .map(|(mark, text)| Cell {
                    mark: (*mark).to_owned(),
                    text: (*text).to_owned(),
                    percent: None,
                    tone: Tone::Green,
                })
                .collect(),
            folded,
            visible: true,
        }
    }

    #[test]
    fn menu_has_only_real_actions_and_reflects_autostart_state() {
        let command = autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap();
        let shown = panel(vec![], 3, true);

        let disabled = model(
            &view_with(Ok(command.clone()), AutostartState::Disabled),
            &shown,
        );
        assert_eq!(disabled.about, "关于 AgentMochi");
        assert_eq!(disabled.exit, "退出");
        assert_eq!(disabled.autostart_label, "登录时自动启动");
        assert!(!disabled.autostart_checked);
        // 托盘新增的显示/隐藏、总览与刷新入口都指向已实现的操作。
        assert_eq!(disabled.visible_label, "隐藏任务栏摘要");
        assert_eq!(disabled.overview, "总览");
        assert_eq!(disabled.refresh, "刷新账号…");
        assert_eq!(disabled.settings, "设置…");
        assert_eq!(
            model(
                &view_with(Ok(command.clone()), AutostartState::Disabled),
                &panel(vec![], 3, false)
            )
            .visible_label,
            "显示任务栏摘要"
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
    fn context_menu_offers_refresh_pin_modes_and_settings() {
        let panel = panel(vec![], 3, true);
        let summary = summary(&[("DS", "45%"), ("KM", "3 个告急")], 0);
        let target = Target::Cell("DS".to_owned());
        let menu = context(&target, &panel, &summary);
        // DS 有两个账号：刷新先打开明细选择，不猜账号。
        assert_eq!(menu.refresh_label.as_deref(), Some("刷新…（2 个账号）"));
        assert_eq!(menu.pin_label.as_deref(), Some("置顶 DS"));
        assert_eq!(menu.pin_provider, Some(Provider::Deepseek));
        assert!(menu.pin_enabled && !menu.pin_checked);
        assert_eq!(menu.slots, 3);
        assert!(menu.urgent_first);
        assert_eq!(menu.overview, "总览");
        assert_eq!(menu.exit, "退出");
        assert_eq!(menu.hide, "隐藏任务栏摘要");
        assert_eq!(menu.settings, "设置…");

        // 单账号且可刷新：直接显示账号别名。
        let km = context(&Target::Cell("KM".to_owned()), &panel, &summary);
        assert_eq!(km.refresh_label.as_deref(), Some("刷新（测试）"));
        // 没有确认文案的账号不出现刷新入口。
        let no_confirm = Panel {
            rows: vec![detail(3, Provider::Kimi, "测试", false, false)],
            ..panel.clone()
        };
        assert_eq!(
            context(&Target::Cell("KM".to_owned()), &no_confirm, &summary).refresh_label,
            None
        );
        // 合并告急格不提供置顶，也不按服务匹配；唯一告急账号没有确认文案时不出现刷新入口。
        let merged = context(&Target::Cell(URGENT_MARK.to_owned()), &panel, &summary);
        assert_eq!(merged.pin_label, None);
        assert_eq!(merged.pin_provider, None);
        assert_eq!(merged.refresh_label, None);
        // 多个告急账号时刷新先打开告急视图。
        let mut two_urgent = panel.clone();
        two_urgent.rows[2].urgent = true;
        let merged = context(&Target::Cell(URGENT_MARK.to_owned()), &two_urgent, &summary);
        assert_eq!(merged.refresh_label.as_deref(), Some("刷新…（2 个账号）"));
        assert_eq!(merged.pin_label, None);
        // 折叠入口的刷新先打开折叠视图。
        assert!(
            context(&Target::Folded, &panel, &summary)
                .refresh_label
                .is_none()
        );
        assert_eq!(context(&Target::None, &panel, &summary).refresh_label, None);
    }

    #[test]
    fn pin_menu_reflects_pins_and_blocks_third_pin() {
        let summary = summary(&[("DS", "45%"), ("KM", "12%")], 0);
        let target = Target::Cell("DS".to_owned());

        let pinned = context(&target, &panel(vec![Provider::Deepseek], 2, true), &summary);
        assert_eq!(pinned.pin_label.as_deref(), Some("取消置顶 DS"));
        assert!(pinned.pin_checked && pinned.pin_enabled);
        assert_eq!(
            pinned.request(ContextCommand::Pin),
            Some(interact::Request::Action(crate::Action::Pin(
                Provider::Deepseek,
                false
            )))
        );

        // 已有两家置顶且 DS 不在其中：菜单禁用并写明原因。
        let full = context(
            &target,
            &panel(vec![Provider::Kimi, Provider::Openrouter], 2, true),
            &summary,
        );
        assert!(full.pin_label.as_deref().unwrap().contains("已达 2 家上限"));
        assert!(!full.pin_enabled);
        assert_eq!(full.request(ContextCommand::Pin), None);
    }

    #[test]
    fn context_commands_map_to_actions_and_views() {
        let menu = context(
            &Target::Cell("DS".to_owned()),
            &panel(vec![], 2, true),
            &summary(&[("DS", "45%")], 0),
        );
        assert_eq!(
            menu.request(ContextCommand::Slots(3)),
            Some(interact::Request::Action(crate::Action::Slots(3)))
        );
        assert_eq!(
            menu.request(ContextCommand::Urgent(false)),
            Some(interact::Request::Action(crate::Action::Urgent(false)))
        );
        assert_eq!(
            menu.request(ContextCommand::Hide),
            Some(interact::Request::Action(crate::Action::Visible(false)))
        );
        assert_eq!(
            menu.request(ContextCommand::Overview),
            Some(interact::Request::Open(View::All))
        );
        assert_eq!(
            menu.request(ContextCommand::Settings),
            Some(interact::Request::OpenSettings)
        );
        assert_eq!(
            menu.request(ContextCommand::Exit),
            Some(interact::Request::Exit)
        );
        // 模式只接受 2 或 3 格。
        assert_eq!(
            menu.request(ContextCommand::Slots(9)),
            Some(interact::Request::Action(crate::Action::Slots(3)))
        );
        assert_eq!(provider_mark(Provider::Deepseek), "DS");
    }

    #[test]
    fn menu_labels_escape_ampersand_and_keep_alias_readable() {
        assert_eq!(escape_menu_label("刷新（研发&测试）"), "刷新（研发&&测试）");
        assert_eq!(escape_menu_label("置顶 DS"), "置顶 DS");
        // 带 & 的长别名在菜单里仍然只显示截断后的文本，并转义加速键前缀。
        let panel = Panel {
            rows: vec![detail(
                9,
                Provider::Deepseek,
                "研发&测试&很长的别名超出上限",
                false,
                true,
            )],
            ..panel(vec![], 3, true)
        };
        let menu = context(
            &Target::Cell("DS".to_owned()),
            &panel,
            &summary(&[("DS", "45%")], 0),
        );
        let label = menu.refresh_label.expect("可刷新账号有刷新入口");
        assert!(label.contains('…'));
        let escaped = escape_menu_label(&label);
        assert!(escaped.contains("&&"));
        assert!(!escaped.replace("&&", "").contains('&'));
    }

    #[test]
    fn english_menu_and_context_are_localized_without_hiding_real_entries() {
        let panel = panel(vec![], 3, true);
        let command = autostart_command(Path::new(r"C:\AgentMochi\agentmochi.exe")).unwrap();
        let menu = model_for(
            &view_with(Ok(command), AutostartState::Disabled),
            &panel,
            agentmochi_core::settings::Language::EnUs,
        );
        assert_eq!(menu.settings, "Settings…");
        assert_eq!(menu.exit, "Exit");
        assert_eq!(menu.autostart_label, "Start on sign-in");
        let summary = summary(&[("DS", "45%")], 0);
        let ctx = context_for(
            &Target::Cell("DS".to_owned()),
            &panel,
            &summary,
            agentmochi_core::settings::Language::EnUs,
        );
        assert_eq!(ctx.settings, "Settings…");
        assert_eq!(
            ctx.request(ContextCommand::Settings),
            Some(interact::Request::OpenSettings)
        );
        assert_eq!(ctx.mode_title, "Display mode");
        assert_eq!(mode_label(Language::EnUs, SummaryMode::Quiet), "Quiet");
        assert_eq!(
            ctx.request(ContextCommand::Mode(SummaryMode::Carousel)),
            Some(interact::Request::Action(crate::Action::Mode(
                SummaryMode::Carousel
            )))
        );
    }

    #[test]
    fn context_menu_switches_all_six_modes_without_touching_pins() {
        let mut p = panel(vec![Provider::Deepseek, Provider::Kimi], 3, true);
        p.preferences.mode = SummaryMode::Carousel;
        let summary = summary(&[("DS", "45%")], 0);
        let menu = context(&Target::Cell("DS".to_owned()), &p, &summary);
        assert_eq!(menu.mode, SummaryMode::Carousel);
        assert_eq!(menu.mode_title, "显示模式");
        assert!(menu.pin_checked);
        for mode in SummaryMode::ALL {
            assert_eq!(
                menu.request(ContextCommand::Mode(mode)),
                Some(interact::Request::Action(crate::Action::Mode(mode)))
            );
            assert!(!mode_label(Language::ZhCn, mode).is_empty());
            assert!(!mode_label(Language::EnUs, mode).is_empty());
        }
        // 切换模式请求只带模式，不清空置顶或授权。
        assert_eq!(
            menu.request(ContextCommand::Mode(SummaryMode::Quiet)),
            Some(interact::Request::Action(crate::Action::Mode(
                SummaryMode::Quiet
            )))
        );
    }
}
