//! Filter public page names and settings only. Never index account data or text fields.
use super::{Language, PAGES, labels};
use crate::panels::{CONTROL_RADIUS, FOCUS, LINE, PAPER, SIDE, SUB};
use agentmochi_ui::egui::{
    FontId, Frame, Key, Margin, Modifiers, Popup, Rect, RichText, Sense, StrokeKind, TextEdit, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

const TERMS: [&str; PAGES.len()] = [
    "界面语言 简体中文 英文 自启动 开机自启 开机启动 隐私模式 隐藏 历史记录 language english startup autostart privacy mode",
    "用量球 用量环 告急 置顶 优先 智能 安静 固定 点阵 轮播 活跃 模式 ring ball priority urgent pinned smart quiet fixed dots carousel active mode",
    "预警 通知 阈值 警告 紧急 冷却 免打扰 静音 notification toast threshold warning emergency critical cooldown quiet hours mute",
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
                &[t.autostart, t.visible, t.refresh, t.retention],
                &[
                    t.mode,
                    t.urgent,
                    t.slots3,
                    t.fixed,
                    t.carousel_all,
                    t.carousel_interval,
                    t.active_window,
                ],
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
    use crate::settings_window::{Content, Draft, Repair, background, save_settings_frame};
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
                background(ui);
                assert!(draft.draw(ui).is_none());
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
    fn click(d: &mut Draft, s: &mut Surface, x: f32, y: f32) {
        let pos = pos2(x, y);
        for pressed in [true, false] {
            frame(
                d,
                s,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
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
            ("隐私", 0),
            ("刷新间隔", 0),
            ("privacy", 0),
            ("轮播", 1),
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
        assert!(!(0..PAGES.len()).any(|i| matches(i, "local-private-alias")));
    }

    #[test]
    fn shortcut_filters_without_switching_and_enter_preserves_drafts() {
        for (lang, term, name) in [
            (Language::ZhCn, "CAROUSEL", "zh"),
            (Language::EnUs, "轮播", "en"),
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
