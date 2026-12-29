//! Filter public page names and settings only. Never index account data or text fields.
use super::{Language, PAGES, labels};
use crate::panels::{CONTROL_RADIUS, FOCUS, LINE, PAPER, SIDE, SUB};
use agentmochi_ui::egui::{
    FontId, Frame, Key, Margin, Modifiers, Popup, Rect, RichText, Sense, StrokeKind, TextEdit, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

const TERMS: [&str; PAGES.len()] = [
    "界面语言 简体中文 英文 自启动 开机自启 开机启动 隐私模式 隐藏 历史记录 language english startup autostart privacy mode",
    "用量球 用量环 显示样式 单行 进度条 indicator style inline single line progress bar 任务栏 显示 隐藏 余额 周期 重置 告急 优先 ring ball taskbar show hide balance reset priority urgent 展示方式 显示厂商 自动 轮换 轮询 并排 10 秒轮换 服务商 providers auto rotate parallel side by side",
    "提醒位置 精灵位置 文字提醒 屏幕 显示器 预览文字 拖动 副屏 alert position display location move sprite preview text 预警 通知 阈值 警告 紧急 冷却 免打扰 静音 notification toast threshold warning emergency critical cooldown quiet hours mute",
    "精灵皮肤 预警动画 推荐 预览 下载 安装 移除 本地皮肤 skin pack animation preview download install remove",
    "新增 新建 账户 名称 new create name",
    "账号 账户 后台监控 自动监控 自动刷新 登录 授权 测试连接 密钥 余额 account monitor login authorize test key balance codex deepseek",
    "自定义 站点 中转 密钥 余额 custom site key balance relay",
    "续费 账单 费用 套餐 billing plan cost renewal",
    "日报 统计 导入 服务状态 token report import status",
    "检查更新 自动更新 版本 下载 check version download",
];

fn matches(page: usize, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    // Build only on the first search in the settings process. Reuse public
    // captions so a phrase copied from a control also finds its page.
    static INDEX: std::sync::LazyLock<[String; PAGES.len()]> = std::sync::LazyLock::new(|| {
        let mut pages = std::array::from_fn(|i| {
            let (zh, en, ..) = PAGES[i];
            format!("{zh} {en} {}", TERMS[i]).to_ascii_lowercase()
        });
        for lang in [Language::ZhCn, Language::EnUs] {
            let t = labels(lang);
            let fields: [&[&str]; 4] = [
                &[t.autostart, t.refresh, t.retention],
                &[t.visible, t.urgent],
                &[
                    t.toast,
                    t.warning,
                    t.emergency,
                    t.cooldown,
                    t.quiet_enabled,
                    t.quiet_start,
                    t.quiet_end,
                ],
                &[t.character, t.skin_note],
            ];
            for (index, labels) in pages.iter_mut().zip(fields) {
                for label in labels {
                    index.push(' ');
                    index.push_str(&label.to_ascii_lowercase());
                }
            }
        }
        pages
    });
    query
        .split_whitespace()
        .all(|word| INDEX[page].contains(word))
}

pub(super) struct Results {
    pub visible: [bool; PAGES.len()],
    pub open: Option<usize>,
}

pub(super) fn filter(ui: &mut Ui, text: &mut String, en: bool) -> Results {
    let rect = Rect::from_min_max(pos2(14., 55.), pos2(SIDE - 14., 85.));
    let search_id = ui.make_persistent_id("settings-filter");
    let shortcut =
        !Popup::is_any_open(ui.ctx()) && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F));
    if shortcut {
        ui.memory_mut(|m| m.request_focus(search_id));
    }
    let p = ui.painter().clone();
    let border = p.add(agentmochi_ui::egui::Shape::Noop);
    let label = if en { "Find settings" } else { "查找设置" };
    let input = ui.put(
        Rect::from_min_max(rect.min, rect.max - vec2(26., 0.)),
        TextEdit::singleline(text)
            .id(search_id)
            .frame(Frame::NONE.inner_margin(Margin {
                left: 27,
                right: 0,
                top: 6,
                bottom: 6,
            }))
            .hint_text(RichText::new(label).size(13.).color(SUB))
            .font(FontId::proportional(13.))
            .char_limit(64)
            .desired_width(f32::INFINITY),
    );
    let submit = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let c = rect.left_center() + vec2(13., -1.);
    p.set(
        border,
        agentmochi_ui::egui::Shape::rect_filled(rect, CONTROL_RADIUS, PAPER),
    );
    p.rect_stroke(
        rect,
        CONTROL_RADIUS,
        (1., if input.has_focus() { FOCUS } else { LINE }),
        StrokeKind::Inside,
    );
    p.circle_stroke(c, 4.3, (1.35, SUB));
    p.line_segment([c + vec2(3., 3.), c + vec2(6.5, 6.5)], (1.35, SUB));
    let end = Rect::from_center_size(rect.right_center() - vec2(13., 0.), vec2(24., 24.));
    if text.is_empty() && !input.has_focus() {
        p.text(
            rect.right_center() - vec2(8., 0.),
            agentmochi_ui::egui::Align2::RIGHT_CENTER,
            "Ctrl+F",
            FontId::proportional(12.),
            SUB,
        );
    }
    if !text.is_empty() {
        let clear = ui.interact(end, search_id.with("clear"), Sense::click());
        let label = if en { "Clear search" } else { "清空搜索" };
        clear.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        if clear.hovered() {
            p.rect_filled(end, CONTROL_RADIUS, LINE);
        }
        if clear.has_focus() {
            p.rect_stroke(end, CONTROL_RADIUS, (1., FOCUS), StrokeKind::Inside);
        }
        for h in [-4., 4.] {
            let d = vec2(4., h);
            p.line_segment([end.center() - d, end.center() + d], (1.35, SUB));
        }
        if clear.clicked() {
            text.clear();
            input.request_focus();
            ui.ctx().request_repaint();
        }
    } else if ui
        .interact(
            end,
            search_id.with("focus"),
            Sense::click() - Sense::FOCUSABLE,
        )
        .clicked()
    {
        input.request_focus();
    }
    let query = text.trim().to_ascii_lowercase();
    let visible = std::array::from_fn(|i| matches(i, &query));
    let open = if submit && !query.is_empty() && visible.iter().filter(|v| **v).count() == 1 {
        visible.iter().position(|v| *v)
    } else {
        if submit {
            input.request_focus()
        }
        None
    };
    Results { visible, open }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_window::{Content, Draft, Repair, save_settings_frame};
    use agentmochi_core::{
        settings::{Language, Settings, SettingsForm},
        summary::Preferences,
    };
    use agentmochi_ui::{
        egui::{Event, PointerButton},
        surface::Surface,
    };

    fn sample(language: Language) -> Draft {
        let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        form.language = language;
        Draft::new(form, "")
    }

    fn frame(draft: &mut Draft, s: &mut Surface, events: Vec<Event>) {
        s.input.events = events;
        for _ in 0..2 {
            s.frame(824, 574, 1., |ui| {
                assert!(draft.frame(ui).0.is_none());
            });
        }
    }

    fn key(key: Key, ctrl: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                ctrl,
                command: ctrl,
                ..Default::default()
            },
        }
    }
    fn pointer_button(pos: agentmochi_ui::egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    fn click(d: &mut Draft, s: &mut Surface, x: f32, y: f32) {
        let pos = pos2(x, y);
        for pressed in [true, false] {
            frame(
                d,
                s,
                vec![Event::PointerMoved(pos), pointer_button(pos, pressed)],
            );
        }
    }

    #[test]
    fn alert_preview_map_handles_a_drag_and_focus_stays_for_arrows() {
        for language in [Language::ZhCn, Language::EnUs] {
            let mut draft = sample(language);
            draft.page = 2;
            let initial = draft.form.clone();
            let mut s = Surface::default();
            frame(&mut draft, &mut s, vec![]);
            click(&mut draft, &mut s, 633., 106.);
            let position = |d: &Draft| (d.form.alert_position.x, d.form.alert_position.y);
            assert_eq!(position(&draft), (0, 0));
            let start = pos2(637., 110.);
            let center = pos2(704., 141.);
            frame(
                &mut draft,
                &mut s,
                vec![Event::PointerMoved(start), pointer_button(start, true)],
            );
            frame(&mut draft, &mut s, vec![Event::PointerMoved(center)]);
            frame(&mut draft, &mut s, vec![pointer_button(center, false)]);
            assert_eq!(position(&draft), (500, 500));
            frame(&mut draft, &mut s, vec![key(Key::ArrowUp, false)]);
            frame(&mut draft, &mut s, vec![key(Key::ArrowLeft, false)]);
            assert_eq!(position(&draft), (475, 475));
            assert_eq!(
                draft.validated().unwrap().alert_position,
                draft.form.alert_position
            );
            click(&mut draft, &mut s, 366., 173.);
            assert_eq!(draft.validated(), Ok(initial));
        }
    }

    #[test]
    fn provider_choices_follow_the_draft() {
        use agentmochi_core::{model::Provider, summary::ProviderMode};
        for (lang, name) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
            let mut d = sample(lang);
            d.page = 1;
            d.providers = vec![Provider::Codex, Provider::Deepseek];
            let mut s = Surface::default();
            frame(&mut d, &mut s, vec![]);
            save_settings_frame(&s, &format!("layout-{name}"), 824, 574);
            click(&mut d, &mut s, 648., 207.);
            assert_eq!(d.form.provider_layout.mode, ProviderMode::Rotate);
            click(&mut d, &mut s, 600., 251.);
            assert_eq!(d.form.provider_layout.providers, [Provider::Codex]);
            click(&mut d, &mut s, 526., 251.);
            assert_eq!(d.form.provider_layout.providers, [Provider::Codex]);
            click(&mut d, &mut s, 739., 207.);
            d.page = 0;
            frame(&mut d, &mut s, vec![]);
            d.page = 1;
            frame(&mut d, &mut s, vec![]);
            assert_eq!(
                d.validated().unwrap().provider_layout.mode,
                ProviderMode::Parallel
            );
            assert_eq!(
                d.validated().unwrap().provider_layout.providers,
                [Provider::Codex]
            );
            click(&mut d, &mut s, 354., 251.);
            assert!(d.form.provider_layout.providers.is_empty());
            frame(&mut d, &mut s, vec![Event::PointerGone]);
            save_settings_frame(&s, &format!("parallel-{name}"), 824, 574);
            d.providers = Provider::ALL.to_vec();
            frame(&mut d, &mut s, vec![]);
            save_settings_frame(&s, &format!("layout-all-{name}"), 824, 574);
        }
    }

    #[test]
    fn style_cards_have_stable_hits_and_keep_the_draft_between_pages() {
        use agentmochi_core::summary::IndicatorStyle::{Inline, Progress, Ring};
        for lang in [Language::ZhCn, Language::EnUs] {
            let mut d = sample(lang);
            d.page = 1;
            let mut s = Surface::default();
            frame(&mut d, &mut s, vec![]);
            let base = s.pixels.clone();
            save_settings_frame(&s, "no-providers", 824, 574);
            frame(&mut d, &mut s, vec![Event::PointerMoved(pos2(500., 387.))]);
            assert_ne!(base, s.pixels);
            for (i, (a, b)) in base.iter().zip(&s.pixels).enumerate() {
                if a != b {
                    assert!((405..602).contains(&(i % 824)), "{},{}", i % 824, i / 824);
                }
            }
            click(&mut d, &mut s, 403., 387.);
            click(&mut d, &mut s, 604., 387.);
            click(&mut d, &mut s, 708., 474.);
            assert_eq!(d.form.indicator_style, Ring);
            click(&mut d, &mut s, 500., 387.);
            assert_eq!(d.validated().unwrap().indicator_style, Inline);
            d.page = 0;
            frame(&mut d, &mut s, vec![]);
            d.page = 1;
            frame(&mut d, &mut s, vec![Event::PointerGone]);
            assert_eq!(d.form.indicator_style, Inline);
            click(&mut d, &mut s, 711., 387.);
            assert_eq!(d.form.indicator_style, Progress);
            click(&mut d, &mut s, 305., 387.);
            assert_eq!(d.form.indicator_style, Ring);
        }
    }

    #[test]
    fn hiding_the_ring_keeps_priority_and_disables_its_switch() {
        let mut draft = sample(Language::ZhCn);
        draft.page = 1;
        let mut surface = Surface::default();
        frame(&mut draft, &mut surface, vec![]);
        click(&mut draft, &mut surface, 400., 119.);
        assert!(draft.form.summary_visible);
        click(&mut draft, &mut surface, 764., 119.);
        assert!(!draft.form.summary_visible);
        frame(&mut draft, &mut surface, vec![]);
        click(&mut draft, &mut surface, 764., 163.);
        assert!(draft.form.urgent_first);
        click(&mut draft, &mut surface, 764., 119.);
        frame(&mut draft, &mut surface, vec![]);
        click(&mut draft, &mut surface, 764., 163.);
        assert!(draft.form.summary_visible);
        assert!(!draft.form.urgent_first);
    }

    #[test]
    fn bilingual_terms_and_empty_results_use_only_public_settings() {
        for (text, page) in [
            ("自启", 0),
            ("开机自启", 0),
            ("隐私模式", 0),
            ("start when i sign in", 0),
            ("免打扰时段", 2),
            ("预警时显示精灵", 3),
            ("精灵位置", 2),
            ("副屏", 2),
            ("alert position", 2),
            ("隐私", 0),
            ("刷新间隔", 0),
            ("privacy", 0),
            ("用量环", 1),
            ("轮换", 1),
            ("并排", 1),
            ("side by side", 1),
            ("单行", 1),
            ("进度条", 1),
            ("indicator style", 1),
            ("single line", 1),
            ("progress bar", 1),
            ("critical", 2),
            ("皮肤", 3),
            ("skin", 3),
            ("账户 new", 4),
            ("监控", 5),
            ("中转", 6),
            ("billing", 7),
            ("token", 8),
            ("version", 9),
        ] {
            let pages: Vec<_> = (0..PAGES.len()).filter(|&i| matches(i, text)).collect();
            assert_eq!(pages, [page], "{text}");
        }
        assert!((0..PAGES.len()).all(|i| matches(i, "  ")));
        for removed in [
            "local-private-alias",
            "轮播",
            "点阵",
            "智能模式",
            "carousel",
            "dot matrix",
        ] {
            assert!(!(0..PAGES.len()).any(|i| matches(i, removed)), "{removed}");
        }
    }

    #[test]
    fn shortcut_filters_without_switching_and_enter_preserves_drafts() {
        for (lang, term, name) in [
            (Language::ZhCn, "RING", "zh"),
            (Language::EnUs, "用量环", "en"),
        ] {
            let mut d = sample(lang);
            let mut s = Surface::default();
            d.refresh = "90".into();
            frame(&mut d, &mut s, vec![]);
            save_settings_frame(&s, &format!("general-{name}"), 824, 574);
            frame(&mut d, &mut s, vec![key(Key::F, true)]);
            frame(&mut d, &mut s, vec![Event::Text(term.into())]);
            assert_eq!(d.query, term);
            assert_eq!(d.page, 0);
            save_settings_frame(&s, &format!("search-{name}"), 824, 574);
            frame(&mut d, &mut s, vec![key(Key::Enter, false)]);
            assert_eq!(d.page, 1);
            assert!(d.query.is_empty());
            assert_eq!(d.validated().unwrap().refresh_seconds, 90);
        }
    }

    #[test]
    fn pointer_clear_escape_and_result_reach_the_right_page() {
        let mut d = sample(Language::ZhCn);
        let mut s = Surface::default();
        frame(&mut d, &mut s, vec![]);
        click(&mut d, &mut s, 75., 70.);
        frame(&mut d, &mut s, vec![Event::Text("no matches".into())]);
        assert_eq!(d.query, "no matches");
        save_settings_frame(&s, "search-no-match", 824, 574);
        click(&mut d, &mut s, 157., 70.);
        assert!(d.query.is_empty());
        frame(&mut d, &mut s, vec![Event::Text("阈值".into())]);
        assert_eq!(d.query, "阈值");
        click(&mut d, &mut s, 90., 111.);
        assert_eq!(d.page, 2);
        assert!(d.query.is_empty());
        d.query = "更新".into();
        assert!(d.dismiss_filter());
        assert!(!d.dismiss_filter());
        assert_eq!(d.page, 2);
    }

    #[test]
    fn failed_save_focuses_only_the_bad_editor_even_when_hidden() {
        for (lang, name) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
            let mut d = sample(lang);
            let mut s = Surface::default();
            d.query = "启动".into();
            d.refresh = "120".into();
            d.form.quiet_hours_enabled = false;
            d.start.clear();
            let problem = d.validated().unwrap_err();
            assert_eq!(problem.2, Repair::QuietStart);
            d.show_invalid(problem);
            assert!(d.query.is_empty());
            assert_eq!(d.page, 2);
            frame(&mut d, &mut s, vec![]);
            save_settings_frame(&s, &format!("repair-{name}"), 824, 574);
            frame(&mut d, &mut s, vec![Event::Text("19:20".into())]);
            assert_eq!(d.start, "19:20");
            assert_eq!(d.validated().unwrap().refresh_seconds, 120);
            assert!(!d.focus_repair);
        }
    }
}
