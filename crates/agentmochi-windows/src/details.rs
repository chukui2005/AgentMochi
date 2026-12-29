//! Read-only account details with per-account, one-shot refresh consent.
use crate::{
    Detail, Panel,
    interact::{self, Request, View},
    panels::*,
};
use agentmochi_core::settings::localized;
use agentmochi_ui::egui::{Color32, RichText, Ui};
use std::{cell::RefCell, rc::Rc};
use windows_sys::Win32::Foundation::HWND;

pub type Details = Window<Accounts>;
/// Refresh consent is tied to exactly one selected account and its current notice.
struct RefreshConsent {
    account: agentmochi_core::model::Account,
    text: String,
    language: agentmochi_core::settings::Language,
}

impl RefreshConsent {
    fn for_row(row: &Detail, language: agentmochi_core::settings::Language) -> Option<Self> {
        if !row.account.enabled || row.private {
            return None;
        }
        Some(Self {
            account: row.account.clone(),
            text: row.confirmation.clone()?,
            language,
        })
    }

    fn matches(&self, row: &Detail, language: agentmochi_core::settings::Language) -> bool {
        !row.private
            && self.account == row.account
            && self.language == language
            && row.confirmation.as_ref() == Some(&self.text)
    }
}

pub struct Accounts {
    panel: Panel,

    view: View,
    selected: Option<u64>,
    notice: Option<String>,
    pending: Option<RefreshConsent>,
}
impl Default for Accounts {
    fn default() -> Self {
        Self {
            panel: Panel::default(),

            view: View::All,
            selected: None,
            notice: None,
            pending: None,
        }
    }
}
impl Details {
    pub fn create(tray: HWND, q: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        Self::build(tray, q, Accounts::default())
    }
    pub fn show(&self, view: View, hint: Option<&str>, panel: &Panel) {
        {
            let mut s = self.state.borrow_mut();
            s.panel = panel.clone();
            s.pending = None;
            s.view = view;
            s.notice = hint.map(str::to_owned);
        }
        self.open();
    }
    pub fn update(&self, panel: &Panel) {
        if !self.visible() {
            return;
        }
        let mut s = self.state.borrow_mut();
        if s.panel == *panel {
            return;
        }
        s.panel = panel.clone();
        s.validate_consent();
        drop(s);
        self.redraw();
    }
    pub fn set_notice(&self, notice: Option<String>) {
        self.state.borrow_mut().notice = notice;
        self.redraw();
    }
}
impl Accounts {
    fn page_label(&self) -> &'static str {
        if self.english() {
            "Account details"
        } else {
            "账号详情"
        }
    }

    fn validate_consent(&mut self) {
        if self.pending.as_ref().is_some_and(|ask| {
            self.selection()
                .is_none_or(|r| !ask.matches(r, self.panel.language))
        }) {
            self.pending = None;
            self.notice = Some(localized(
                self.panel.language,
                "账号信息已变化，请重新确认。",
                "Account details changed. Review the account again.",
            ));
        }
    }

    fn accept_refresh(&mut self) -> Option<Request> {
        self.validate_consent();
        let account = self.pending.take()?.account;
        Some(Request::Action(crate::Action::Refresh(account)))
    }
    fn rows(&mut self) -> Vec<usize> {
        let rows = interact::view_rows(&self.panel, &self.view);
        if !rows
            .iter()
            .any(|i| Some(self.panel.rows[*i].account.id) == self.selected)
        {
            self.selected = rows.first().map(|i| self.panel.rows[*i].account.id);
        }
        rows
    }
    fn selection(&self) -> Option<&Detail> {
        self.panel
            .rows
            .iter()
            .find(|r| Some(r.account.id) == self.selected)
    }
}
pub enum Command {
    Refresh,
    Decide(dialog::Choice),
    Connect(u64),
    Switch(Detail),
    Provider,
    All,
}
fn reading(u: &mut Ui, line: &str) {
    use agentmochi_ui::egui::{FontId, Sense, vec2};
    let split = line
        .split_once('：')
        .or_else(|| line.split_once(": "))
        .or_else(|| line.split_once(" · "));
    let width = u.available_width();
    if let Some((label, value)) = split {
        let layout = |text: &str, color| {
            u.painter()
                .layout_no_wrap(text.into(), FontId::proportional(14.), color)
        };
        let left = layout(label, SUB);
        let right = layout(value, INK);
        if left.size().x + right.size().x + 24. <= width {
            let (r, _) = u.allocate_exact_size(vec2(width, 32.), Sense::hover());
            let painter = u.painter();
            painter.galley(r.left_center() - vec2(0., left.size().y / 2.), left, SUB);
            painter.galley(
                r.right_center() - vec2(right.size().x, right.size().y / 2.),
                right,
                INK,
            );
            return;
        }
    }
    // Keep unstructured guidance and long values intact and selectable.
    u.add_space(4.);
    u.label(line);
    u.add_space(4.);
}
impl Content for Accounts {
    type Action = Command;
    fn handle_escape(&mut self) -> bool {
        self.pending.take().is_some()
    }
    fn closing(&mut self) {
        // Hidden details windows outlive their surfaces. Do not retain aliases,
        // consent prompts or the full set of readings between openings.
        *self = Self::default();
    }
    const CLASS: &'static str = "AgentMochiDetails";
    fn english(&self) -> bool {
        self.panel.language.is_en()
    }
    fn title(&self) -> String {
        // Alt+Tab and hidden HWNDs must not keep aliases, account IDs or the consent text.
        format!("AgentMochi · {}", self.page_label())
    }
    fn draw(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut action = None;
        let en = self.panel.language.is_en();
        self.validate_consent();
        if let Some(request) = &self.pending {
            let service = crate::settings_window::service_name(request.account.provider);
            let title = if en {
                format!("Refresh {service}?")
            } else {
                format!("刷新 {service} 账号？")
            };
            return dialog::confirm(
                ui,
                en,
                &title,
                &request.text,
                if en { "Refresh once" } else { "确认刷新" },
            )
            .map(Command::Decide);
        }
        let rows = self.rows();
        let labels = interact::list_labels(&self.panel, &rows);
        sidebar(
            ui,
            &format!(
                "{}   ·   {}",
                if en { "Accounts" } else { "账号" },
                rows.len()
            ),
            |u| {
                for (i, label) in rows.iter().zip(&labels) {
                    let id = self.panel.rows[*i].account.id;
                    if u.push_id(id, |u| {
                        account_nav(
                            u,
                            &self.panel.rows[*i],
                            label,
                            self.selected == Some(id),
                            en,
                        )
                    })
                    .inner
                    {
                        self.selected = Some(id);
                        self.notice = None;
                    }
                }
            },
        );
        let title = if matches!(self.view, View::Account(_)) {
            if en {
                "Local readings. Refreshing requires confirmation.".into()
            } else {
                "这里显示本地记录，手动刷新前会请你确认。".into()
            }
        } else {
            interact::view_title(&self.panel, &self.view)
        };
        header(ui, self.page_label(), &title);
        let row = self.selection();
        let notice = self.notice.as_deref().unwrap_or(&self.panel.notice);
        body(ui, self.selected, |u| {
            if !notice.is_empty() {
                u.colored_label(SUB, notice);
            }
            if let Some(row) = row {
                group(u, |u| {
                    let tone = if row.urgent {
                        Color32::from_rgb(186, 47, 82)
                    } else {
                        INK
                    };
                    u.horizontal(|u| {
                        account_icon(
                            u,
                            agentmochi_core::summary::provider_mark(row.account.provider),
                        );
                        u.add_space(4.);
                        u.vertical(|u| {
                            u.label(
                                RichText::new(format!(
                                    "{}   {}",
                                    crate::settings_window::service_name(row.account.provider),
                                    row.public_alias()
                                ))
                                .size(19.)
                                .color(tone),
                            );
                            if let Some(first) = row.lines.first() {
                                let mut status = format!("#{}    {first}", row.account.id);
                                if row.urgent {
                                    status.push_str(if en { "    Urgent" } else { "    告急" });
                                }
                                if !row.account.enabled {
                                    status.push_str(if en {
                                        "    Disabled"
                                    } else {
                                        "    已停用"
                                    });
                                }
                                u.colored_label(SUB, status);
                            }
                        });
                    });
                });
                if row.lines.len() > 1 {
                    group(u, |u| {
                        for (i, line) in row.lines.iter().skip(1).enumerate() {
                            if i > 0 {
                                let (r, _) = u.allocate_exact_size(
                                    agentmochi_ui::egui::vec2(u.available_width(), 6.),
                                    agentmochi_ui::egui::Sense::hover(),
                                );
                                u.painter().line_segment(
                                    [r.left_center(), r.right_center()],
                                    (1_f32, LINE),
                                );
                            }
                            reading(u, line);
                        }
                    });
                }
                u.label(
                    RichText::new(if en {
                        "Changing the displayed account leaves sign-in and billing unchanged."
                    } else {
                        "切换查看账号只影响本机显示，第三方登录、配置和计费保持不变。"
                    })
                    .size(13.)
                    .color(SUB),
                );
            } else {
                u.label(interact::details_text(&self.panel, &[], ""));
            }
        });
        footer(ui, |u| {
            if let Some(r) = row {
                use agentmochi_core::model::Provider;
                if matches!(
                    r.account.provider,
                    Provider::Codex | Provider::GithubCopilot
                ) {
                    if u.add_enabled_ui(r.account.enabled, |u| {
                        primary(u, if en { "Connections" } else { "连接与授权" })
                    })
                    .inner
                    .clicked()
                    {
                        action = Some(Command::Connect(r.account.id));
                    }
                } else if u
                    .add_enabled_ui(
                        !r.private && r.confirmation.is_some() && r.account.enabled,
                        |u| primary(u, if en { "Refresh" } else { "刷新账号" }),
                    )
                    .inner
                    .clicked()
                {
                    action = Some(Command::Refresh);
                }
                if u.add_enabled_ui(r.account.enabled, |u| {
                    u.button(if en {
                        "Use for view"
                    } else {
                        "设为查看账号"
                    })
                })
                .inner
                .clicked()
                {
                    action = Some(Command::Switch(r.clone()));
                }
                if !matches!(self.view, View::Provider(_))
                    && u.button(if en {
                        "Same service"
                    } else {
                        "同服务账号"
                    })
                    .clicked()
                {
                    action = Some(Command::Provider);
                }
            }
            if !matches!(self.view, View::All)
                && u.button(if en { "All accounts" } else { "全部账号" })
                    .clicked()
            {
                action = Some(Command::All);
            }
        });
        action
    }
    fn dispatch(w: &Details, a: Command) {
        let lang = w.state.borrow().panel.language;
        let mut notice = None;
        match a {
            Command::Connect(id) => w.send(Request::OpenConnection(id)),
            Command::Refresh => {
                let mut s = w.state.borrow_mut();
                s.pending = s.selection().and_then(|r| RefreshConsent::for_row(r, lang));
            }
            Command::Decide(dialog::Choice::Accept) => {
                let request = w.state.borrow_mut().accept_refresh();
                if let Some(request) = request {
                    w.send(request);
                } else {
                    return;
                }
            }
            Command::Decide(dialog::Choice::Cancel) => {
                w.state.borrow_mut().pending = None;
                notice = Some(localized(lang, "已取消刷新。", "Refresh cancelled."));
            }
            Command::Switch(r) => {
                if r.account.enabled {
                    w.send(Request::Action(crate::Action::SelectViewAccount(r.account)));
                }
            }
            Command::Provider => {
                let mut s = w.state.borrow_mut();
                if let Some(r) = s.selection() {
                    s.view = View::Provider(r.account.provider);
                    if s.rows().len() == 1 {
                        notice = Some(localized(
                            lang,
                            "该服务只有这一个账号。",
                            "Only one account for this service.",
                        ));
                    }
                }
            }
            Command::All => w.state.borrow_mut().view = View::All,
        }
        w.set_notice(notice);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_core::model::{Account, Provider};
    fn sample() -> Panel {
        let mut panel = Panel::default();
        for (id, provider, alias) in [
            (1, Provider::Codex, "个人"),
            (2, Provider::Deepseek, "工作"),
            (3, Provider::Deepseek, "备用"),
        ] {
            panel.rows.push(Detail {
                private: false,
                account: Account {
                    id,
                    provider,
                    alias: alias.into(),
                    enabled: id != 3,
                },
                urgent: false,
                hover: Default::default(),
                lines: vec![
                    "状态正常 · 已连接".into(),
                    "上次更新 · 2 分钟前".into(),
                    "5 小时窗口 · 剩余 74%".into(),
                    "7 天窗口 · 剩余 52%".into(),
                    "下次重置 · 2 小时 16 分".into(),
                ],
                confirmation: (id == 1).then(|| "确认刷新？".into()),
            });
        }
        panel
    }
    fn reviewing() -> Accounts {
        let mut panel = sample();
        let row = &mut panel.rows[1];
        row.confirmation = Some(
            concat!(
                "账号 #2\n将查询 DeepSeek 的余额，固定地址 https://api.deepseek.com/user/balance\n",
                "读取本机 DPAPI 凭据并联网查询一次。\n仅本次授权，不写入后台监控授权。"
            )
            .into(),
        );
        let pending = RefreshConsent::for_row(row, panel.language);
        Accounts {
            panel,
            selected: Some(2),
            view: View::Account(2),
            pending,
            ..Default::default()
        }
    }

    #[test]
    fn refresh_requires_confirmation_and_keeps_original_account() {
        let mut s = reviewing();
        let row = &mut s.panel.rows[1];
        let expected = row.account.clone();
        row.confirmation = None;
        assert!(RefreshConsent::for_row(row, s.panel.language).is_none());
        assert!(s.accept_refresh().is_none());
        let mut s = reviewing();
        let Some(Request::Action(crate::Action::Refresh(account))) = s.accept_refresh() else {
            panic!("expected the reviewed account");
        };
        assert_eq!(account, expected);
    }

    #[test]
    fn consent_is_one_shot_and_expires_on_identity_or_authorization_changes() {
        let mut s = reviewing();
        s.panel.rows[1].lines.clear();
        s.panel.rows.swap(0, 1);
        assert!(
            matches!(s.accept_refresh(),Some(Request::Action(crate::Action::Refresh(account))) if account.id==2)
        );
        assert!(s.accept_refresh().is_none());
        for change in 0..8 {
            let mut s = reviewing();
            let r = &mut s.panel.rows[1];
            match change {
                0 => s.selected = Some(1),
                1 => r.account.enabled = false,
                2 => r.private = true,
                3 => r.account.alias = "Changed alias".into(),
                4 => r.confirmation = None,
                5 => r.confirmation = Some("Changed scope".into()),
                6 => s.panel.language = agentmochi_core::settings::Language::EnUs,
                _ => {
                    s.panel.rows.remove(1);
                }
            }
            assert!(s.accept_refresh().is_none());
            assert!(s.pending.is_none());
        }
        let mut s = reviewing();
        assert!(s.handle_escape());
        assert!(s.accept_refresh().is_none());
        assert_eq!(s.selected, Some(2));
        let mut s = reviewing();
        s.closing();
        assert!(s.pending.is_none());
    }

    #[test]
    fn refresh_proposal_uses_the_tool_window_at_every_scale() {
        use agentmochi_core::settings::Language;
        let mut s = reviewing();
        for (language, code) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
            if language.is_en() {
                s.panel.language = language;
                s.panel.rows[1].confirmation = Some(
                    concat!(
                        "Account #2\nhttps://api.deepseek.com/user/balance\n",
                        "Read this account’s local DPAPI credential for one online query. ",
                        "This will not enable background monitoring."
                    )
                    .into(),
                );
                s.pending = RefreshConsent::for_row(&s.panel.rows[1], language);
            }
            let mut surface = agentmochi_ui::surface::Surface::default();
            for scale in [1., 1.25, 1.5, 2.] {
                let [w, h] = Accounts::SIZE.map(|n| (n * scale) as usize);
                surface.frame(w, h, scale, |ui| {
                    assert!(s.frame(ui).0.is_none());
                });
                assert!(s.pending.is_some());
                assert_eq!(
                    s.title(),
                    if language.is_en() {
                        "AgentMochi · Account details"
                    } else {
                        "AgentMochi · 账号详情"
                    }
                );
                crate::settings_window::save_settings_frame(
                    &surface,
                    &format!("refresh-{code}-{w}"),
                    w,
                    h,
                );
                assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            }
        }
    }

    #[test]
    fn hiding_details_discards_previous_account_and_prompt() {
        let mut state = Accounts {
            panel: sample(),
            selected: Some(1),
            notice: Some("private-fixture".into()),
            ..Default::default()
        };
        assert!(state.panel.rows[0].confirmation.is_some());
        state.closing();
        assert!(state.panel.rows.is_empty());
        assert!(state.selected.is_none() && state.notice.is_none());
    }

    #[test]
    fn filtered_selection_tracks_id() {
        let mut s = Accounts {
            panel: sample(),
            selected: Some(2),
            ..Default::default()
        };
        s.panel.rows.swap(0, 1);
        s.rows();
        assert_eq!(s.selected, Some(2));
        s.view = View::Provider(Provider::Deepseek);
        s.panel.rows.remove(0);
        s.rows();
        assert_eq!(s.selected, Some(3));
        assert!(RefreshConsent::for_row(s.selection().unwrap(), s.panel.language).is_none());
        s.view = View::Account(2);
        s.rows();
        assert!(s.selection().is_none());
    }
    #[test]
    fn details_share_the_caption_and_keep_the_selected_account_at_each_scale() {
        let mut data = Accounts {
            panel: sample(),
            view: View::Account(1),
            ..Default::default()
        };
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (w, h, scale) in [(824, 574, 1.), (1236, 861, 1.5), (824, 574, 1.)] {
            surface.frame(w, h, scale, |ui| {
                let (command, caption) = data.frame(ui);
                assert!(command.is_none() && caption.is_none());
            });
            assert_eq!(data.selected, Some(1));
            crate::settings_window::save_settings_frame(&surface, &format!("details-{w}"), w, h);
        }
    }

    #[test]
    fn long_english_details_scroll_without_switching_account() {
        use agentmochi_ui::{
            egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, pos2, vec2},
            surface::Surface,
        };
        let mut s = Accounts {
            panel: sample(),
            ..Default::default()
        };
        s.panel.language = agentmochi_core::settings::Language::EnUs;
        s.panel.rows[0].account.alias = "Long synthetic account label ".repeat(2);
        s.panel.rows[0].lines = (0..40)
            .map(|i| format!("Quota window {i} · 54% remaining · next update in 7 minutes"))
            .collect();
        let mut surface = Surface::default();
        let render = |surface: &mut Surface, s: &mut Accounts| {
            surface.frame(1030, 718, 1.25, |ui| {
                assert!(s.frame(ui).0.is_none());
            });
        };
        surface
            .input
            .events
            .push(Event::PointerMoved(pos2(510., 300.)));
        render(&mut surface, &mut s);
        render(&mut surface, &mut s);
        let top = surface.pixels.clone();
        surface.input.events.push(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -150.),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        for _ in 0..3 {
            render(&mut surface, &mut s);
        }
        assert_eq!(s.selected, Some(1));
        assert!(top[180 * 1030..530 * 1030] != surface.pixels[180 * 1030..530 * 1030]);
        // The fixed action bar occupies the bottom 64 logical pixels.
        let footer = (718 - 64 * 5 / 4) * 1030;
        assert!(top[footer..] == surface.pixels[footer..]);
    }
    #[test]
    #[ignore = "Opens native tool windows with synthetic data"]
    fn desktop_panels_smoke() {
        use crate::settings_window::SettingsWindow;
        use agentmochi_core::{settings::Settings, summary::Preferences};
        use std::{
            ptr::null_mut,
            time::{Duration, Instant},
        };
        use windows_sys::Win32::{
            Graphics::Gdi::*,
            UI::{HiDpi::*, WindowsAndMessaging::*},
        };
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let q = Rc::new(RefCell::new(Vec::new()));
        let settings = SettingsWindow::create(null_mut(), q.clone()).unwrap();
        let hold = std::env::var("AGENTMOCHI_PANEL_HOLD_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(100);
        let pump = |h, ms| unsafe {
            UpdateWindow(h);
            if ms == hold {
                eprintln!("panel {}", h as usize);
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(ms) {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let click = |h, x: f32, y: f32| unsafe {
            let mut r = Default::default();
            GetClientRect(h, &mut r);
            let scale = (GetDpiForWindow(h) as f32 / 96.)
                .min(r.right as f32 / 824.)
                .min(r.bottom as f32 / 574.);
            let pt = (((y * scale) as isize) << 16) | (x * scale) as isize;
            SendMessageW(h, WM_MOUSEMOVE, 0, pt);
            SendMessageW(h, WM_LBUTTONDOWN, 1, pt);
            SendMessageW(h, WM_LBUTTONUP, 0, pt);
            SendMessageW(h, 0x02a3, 0, 0);
        };
        let check_normal_window = |hwnd| unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW), 0);
            assert_ne!(ex & WS_EX_APPWINDOW, 0);
            assert!(GetWindow(hwnd, GW_OWNER).is_null());
        };
        settings.show(&Settings::default(), &Preferences::default(), 300, "");
        let check_caption = |h| unsafe {
            let mut client = Default::default();
            let mut window = Default::default();
            GetClientRect(h, &mut client);
            GetWindowRect(h, &mut window);
            assert_eq!(client.right, window.right - window.left);
            assert_eq!(client.bottom, window.bottom - window.top);
            let scale = (GetDpiForWindow(h) as f32 / 96.)
                .min(client.right as f32 / 824.)
                .min(client.bottom as f32 / 574.);
            let hit = |x: f32, y: f32| {
                let mut p = windows_sys::Win32::Foundation::POINT {
                    x: (x * scale) as i32,
                    y: (y * scale) as i32,
                };
                ClientToScreen(h, &mut p);
                SendMessageW(
                    h,
                    WM_NCHITTEST,
                    0,
                    ((p.y as isize) << 16) | (p.x as u16 as isize),
                ) as u32
            };
            assert_eq!(hit(30., 32.), HTCAPTION);
            assert_eq!(hit(360., 25.), HTCAPTION);
            assert_eq!(hit(755., 18.), HTCLIENT);
            assert_eq!(hit(801., 18.), HTCLIENT);
            assert_eq!(hit(80., 68.), HTCLIENT);
            assert!(!GetSystemMenu(h, 0).is_null());
        };
        let check_displays = |h| unsafe {
            use windows_sys::Win32::Foundation::RECT;
            unsafe extern "system" fn monitor(
                m: HMONITOR,
                _: HDC,
                _: *mut RECT,
                data: isize,
            ) -> i32 {
                let screens = unsafe { &mut *(data as *mut Vec<RECT>) };
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(m, &mut info) } != 0 {
                    screens.push(info.rcWork);
                }
                1
            }
            let mut screens = Vec::<RECT>::new();
            assert_ne!(
                EnumDisplayMonitors(
                    null_mut(),
                    std::ptr::null(),
                    Some(monitor),
                    (&mut screens as *mut Vec<RECT>) as isize
                ),
                0
            );
            assert!(!screens.is_empty());
            screens.sort_by_key(|s| (s.left, s.top));
            // Do not change any monitor settings. A return trip exposes cumulative rounding.
            for a in screens.iter().chain(screens.iter().rev()) {
                if a.right - a.left < 1300 || a.bottom - a.top < 920 {
                    continue;
                }
                assert_ne!(
                    SetWindowPos(
                        h,
                        null_mut(),
                        a.left + 24,
                        a.top + 24,
                        0,
                        0,
                        SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE
                    ),
                    0
                );
                pump(h, 150);
                check_caption(h);
                let dpi = GetDpiForWindow(h) as f32;
                let mut r = RECT::default();
                GetClientRect(h, &mut r);
                eprintln!(
                    "display left={} dpi={dpi} client={}x{}",
                    a.left, r.right, r.bottom
                );
                let scale = (dpi / 96.)
                    .min((a.right - a.left - 16) as f32 / 824.)
                    .min((a.bottom - a.top - 16) as f32 / 574.);
                assert_eq!(
                    (r.right, r.bottom),
                    ((824. * scale).round() as i32, (574. * scale).round() as i32)
                );
            }
        };
        check_normal_window(settings.hwnd);
        check_displays(settings.hwnd);
        check_caption(settings.hwnd);
        assert!(settings.visible());
        let h = settings.hwnd;
        for i in 0..4 {
            if i != 0 {
                click(h, 90., 111. + 38. * i as f32);
            }
            pump(h, hold);
            assert_eq!(settings.state.borrow().page, i);
            if i == 0 {
                crate::glass::check_idle(h, "settings");
            }
            if i == 1 {
                // An old dropdown target and adjacent whitespace must do nothing.
                click(h, 700., 119.);
                pump(h, 60);
                assert!(settings.visible());
            }
        }
        click(h, 90., 111.);
        pump(h, 60);
        unsafe {
            SendMessageW(h, WM_KEYDOWN, 9, 0);
            SendMessageW(h, WM_KEYUP, 9, 0);
        }
        // Only the switch itself toggles. Click label, whitespace and just above it.
        for (x, y) in [(270., 163.), (510., 163.), (763., 151.), (763., 163.)] {
            click(h, x, y);
            pump(h, 60);
        }
        // Change a numeric field, leave the page, receive a snapshot and return.
        click(h, 732., 314.); // Refresh interval, below privacy guidance.
        unsafe {
            SendMessageW(h, WM_KEYDOWN, 35, 0);
            SendMessageW(h, WM_KEYUP, 35, 0);
            SendMessageW(h, WM_CHAR, 49, 0);
        }
        pump(h, 70);
        click(h, 755., 18.);
        pump(h, 100);
        assert_ne!(unsafe { IsIconic(h) }, 0);
        settings.open();
        pump(h, 60);
        assert_eq!(unsafe { IsIconic(h) }, 0);
        check_normal_window(h);
        click(h, 90., 187.);
        settings.update(&sample(), &Settings::default());
        click(h, 90., 111.);
        pump(h, 70);
        click(h, 735., 550.);
        pump(h, 80);
        {
            let queue = q.borrow();
            let [Request::SaveSettings(f)] = queue.as_slice() else {
                panic!("expected one settings save");
            };
            assert_eq!(f.summary_mode, agentmochi_core::summary::SummaryMode::Ball);
            assert!(f.summary_visible);
            assert_eq!(f.refresh_seconds, 3001);
            assert_ne!(f.autostart, Settings::default().autostart);
        }
        settings.destroy();
        let details = Details::create(null_mut(), q.clone()).unwrap();
        let p = sample();
        details.show(View::All, None, &p);
        check_normal_window(details.hwnd);
        check_caption(details.hwnd);
        check_displays(details.hwnd);
        pump(details.hwnd, hold);
        crate::glass::check_idle(details.hwnd, "details");
        click(details.hwnd, 95., 149.);
        pump(details.hwnd, 100);
        assert_eq!(details.state.borrow().selected, Some(2));
        click(details.hwnd, 730., 540.); // no confirmation => no refresh
        pump(details.hwnd, 50);
        assert_eq!(q.borrow().len(), 1);
        Accounts::dispatch(&details, Command::Provider);
        assert_eq!(details.state.borrow_mut().rows(), vec![1, 2]);
        Accounts::dispatch(&details, Command::Switch(p.rows[2].clone()));
        assert_eq!(q.borrow().len(), 1);
        Accounts::dispatch(&details, Command::All);
        assert_eq!(details.state.borrow_mut().rows(), vec![0, 1, 2]);
        click(details.hwnd, 801., 18.);
        pump(details.hwnd, 60);
        assert!(!details.visible());
        details.show(View::All, None, &p);
        unsafe {
            // Win32 routes Alt+F4 through WM_SYSCOMMAND and WM_CLOSE.
            SendMessageW(details.hwnd, WM_SYSKEYDOWN, 0x73, 1 << 29);
            SendMessageW(
                details.hwnd,
                WM_SYSKEYUP,
                0x73,
                (1 << 29) | (1 << 30) | (1 << 31),
            );
        }
        pump(details.hwnd, 80);
        assert!(!details.visible());
        // Direct only the submitted action to a local queue. No refresh is executed.
        let review = reviewing();
        let review = review.panel;
        let initial = q.borrow().len();
        details.show(View::Account(2), None, &review);
        pump(details.hwnd, 80);
        let check_title = || {
            let mut text = [0u16; 128];
            let n = unsafe { GetWindowTextW(details.hwnd, text.as_mut_ptr(), text.len() as i32) };
            assert_eq!(
                String::from_utf16_lossy(&text[..n as usize]),
                "AgentMochi · 账号详情"
            );
        };
        check_title();
        let begin = || {
            click(details.hwnd, 740., 540.);
            pump(details.hwnd, 80);
            assert!(details.state.borrow().pending.is_some());
        };
        let key = |h, k| unsafe {
            SendMessageW(h, WM_KEYDOWN, k, 0);
            SendMessageW(h, WM_KEYUP, k, 0);
            pump(h, 60);
        };
        begin();
        check_title();
        key(details.hwnd, 27);
        assert!(details.visible());
        assert!(details.state.borrow().pending.is_none());
        begin();
        key(details.hwnd, 13);
        assert_eq!(q.borrow().len(), initial);
        if details.state.borrow().pending.is_some() {
            key(details.hwnd, 27);
        }
        begin();
        let mut private = review.clone();
        private.rows[1].private = true;
        details.update(&private);
        assert!(details.state.borrow().pending.is_none());
        details.update(&review);
        pump(details.hwnd, 80);
        begin();
        click(details.hwnd, 475., 377.);
        pump(details.hwnd, 80);
        assert!(details.state.borrow().pending.is_none());
        assert_eq!(q.borrow().len(), initial);
        begin();
        click(details.hwnd, 584., 377.);
        pump(details.hwnd, 80);
        click(details.hwnd, 584., 377.);
        pump(details.hwnd, 80);
        assert_eq!(q.borrow().len(), initial + 1);
        assert!(
            matches!(q.borrow().last(),Some(Request::Action(crate::Action::Refresh(account))) if account.id==2)
        );
        begin();
        unsafe {
            SendMessageW(details.hwnd, WM_CLOSE, 0, 0);
        }
        assert!(!details.visible());
        check_title();
        assert!(details.state.borrow().pending.is_none());
        assert_eq!(q.borrow().len(), initial + 1);
        details.destroy();
    }
}
