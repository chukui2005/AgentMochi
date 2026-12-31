//! Settings drafts and independent account onboarding.
mod connections;
mod indicator;
mod onboarding;
mod placement;
mod portraits;
mod relays;
mod search;
mod sprites;
mod statistics;
mod subscriptions;
mod updates;
use crate::{
    interact::{Request, SpriteSource},
    panels::*,
};
use agentmochi_core::{
    model::{Account, Provider},
    settings::{Language, PrivacyWrite, Settings, SettingsForm},
    summary::{Preferences, SummaryMode},
};
use agentmochi_ui::egui::{
    Align, Button, Label, Layout, Margin, Pos2, RichText, TextEdit, Ui, vec2,
};
use std::{cell::RefCell, rc::Rc};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
};
mod skin_menu;

pub(crate) fn service_name(provider: Provider) -> &'static str {
    onboarding::SERVICES
        .iter()
        .find(|(p, _)| *p == provider)
        .map(|(_, name)| *name)
        .unwrap_or("—")
}

/// Only show a disambiguator when two accounts actually share a name.
fn account_label<'a>(
    account: &Account,
    mut peers: impl Iterator<Item = &'a Account>,
    en: bool,
) -> String {
    let service = service_name(account.provider);
    let alias = &account.alias;
    if peers.any(|a| a.provider == account.provider && a.id != account.id && a.alias == *alias) {
        let label = if en { "Account" } else { "账号" };
        format!("{service} · {label} {} · {alias}", account.id)
    } else if alias.eq_ignore_ascii_case(service) {
        service.to_owned()
    } else {
        format!("{service} · {alias}")
    }
}

const WINDOW_TITLE_ZH: &str = "AgentMochi 设置";
const WINDOW_TITLE_EN: &str = "AgentMochi Settings";
const PAGES: [(&str, &str, &str, &str); 10] = [
    (
        "通用",
        "General",
        "管理启动方式、语言与数据偏好。",
        "Manage startup, language and data preferences.",
    ),
    (
        "任务栏",
        "Taskbar",
        "悬停查看剩余用量和重置时间，单击打开仪表盘。",
        "Hover for remaining usage and reset times. Click to open the dashboard.",
    ),
    (
        "提醒",
        "Alerts",
        "按剩余额度提醒。紧急阈值不能高于警告阈值。",
        "Alerts use remaining quota. Keep critical at or below warning.",
    ),
    (
        "精灵",
        "Sprites",
        "按需安装皮肤。精灵只在预警时出现，显示 5 秒。",
        "Download on demand. Alerts appear for five seconds.",
    ),
    (
        "添加账号",
        "Add account",
        "选择服务，为这个账号取一个容易辨认的名称。",
        "Select a service and choose a name for this account.",
    ),
    (
        "连接与授权",
        "Connections",
        "识别只检查本机程序。测试和后台监控分别授权。",
        "Detection checks local executables. Authorize tests and monitoring separately.",
    ),
    (
        "中转站",
        "Relays",
        "手动查询余额。每个站点使用独立的密钥。",
        "Check balances manually. Each site uses its own key.",
    ),
    (
        "订阅",
        "Subscriptions",
        "记录费用和下一次续费日期。这里只修改本机记录。",
        "Track costs and the next renewal. Changes stay on this PC.",
    ),
    (
        "用量统计",
        "Usage",
        "查看 Token 日报、站点用量和服务状态。",
        "Review daily tokens, relay usage and service status.",
    ),
    (
        "更新",
        "Updates",
        "查看新版本，选择何时更新。",
        "Check for a new version and choose when to update.",
    ),
];

/// 设置窗口所有可见文案；切换语言时更新控件文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    pub title: &'static str,

    pub autostart: &'static str,
    pub visible: &'static str,
    pub urgent: &'static str,
    pub toast: &'static str,
    pub character: &'static str,
    pub quiet_enabled: &'static str,
    pub refresh: &'static str,
    pub warning: &'static str,
    pub emergency: &'static str,
    pub cooldown: &'static str,
    pub retention: &'static str,
    pub quiet_start: &'static str,
    pub quiet_end: &'static str,
    pub skin_note: &'static str,
    pub save: &'static str,
    pub close: &'static str,
    pub invalid: &'static str,
    pub submitted: &'static str,
}

pub fn labels(language: Language) -> Labels {
    if language.is_en() {
        Labels {
            title: WINDOW_TITLE_EN,

            autostart: "Start when I sign in",
            visible: "Show usage on the taskbar",
            urgent: "Prioritize low usage limits in Auto",
            toast: "Text alerts when no sprite is shown",
            character: "Show sprites on alerts",
            quiet_enabled: "Enable custom quiet hours",
            refresh: "Refresh interval (seconds)",
            warning: "Warning threshold (%)",
            emergency: "Emergency threshold (%)",
            cooldown: "Same-level cooldown (minutes)",
            retention: "History retention (days)",
            quiet_start: "Quiet start",
            quiet_end: "Quiet end",
            skin_note: "Local skins…",
            save: "Save",
            close: "Close",
            invalid: "Invalid settings (check thresholds, ranges and HH:MM). Nothing was saved.",
            submitted: "Save requested. Changes apply in the background.",
        }
    } else {
        Labels {
            title: WINDOW_TITLE_ZH,

            autostart: "登录 Windows 时启动",
            visible: "在任务栏显示用量",
            urgent: "自动模式下告急优先",
            toast: "未显示精灵时用文字提醒",
            character: "预警时显示精灵",
            quiet_enabled: "启用自定义免打扰时段",
            refresh: "刷新间隔 · 秒",
            warning: "警告阈值 · %",
            emergency: "紧急阈值 · %",
            cooldown: "同级提醒间隔 · 分钟",
            retention: "历史保留期 · 天",
            quiet_start: "免打扰开始",
            quiet_end: "免打扰结束",
            skin_note: "本地皮肤…",
            save: "保存",
            close: "关闭",
            invalid: "设置无效（请检查阈值倒置、范围或 HH:MM），未保存任何更改。",
            submitted: "已提交保存，更改在后台写入。",
        }
    }
}

fn minutes_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn parse_minutes(raw: &str) -> Option<u16> {
    let (hour, minute) = raw.trim().split_once(':')?;
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

pub type SettingsWindow = Window<Draft>;
pub struct Draft {
    saved_form: SettingsForm,
    taskbar_accounts: Vec<Account>,
    account: onboarding::Form,
    saved_privacy: bool,
    connections: connections::Form,
    relays: relays::Form,
    plans: subscriptions::Form,
    statistics: statistics::Form,
    updates: updates::Form,
    sprites: sprites::Form,
    placement: placement::Editor,
    restore: Option<Provider>,
    query: String,
    form: SettingsForm,
    refresh: String,
    retention: String,
    warning: String,
    emergency: String,
    cooldown: String,
    start: String,
    end: String,
    pub(crate) page: usize,
    notice: String,
    last_notice: String,
    error: bool,
    repair: Option<Repair>,
    focus_repair: bool,
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Repair {
    QuietStart,
    QuietEnd,
    Refresh,
    Retention,
    Warning,
    Emergency,
    Cooldown,
    Other,
}
pub enum Command {
    Save,
    Close,
    Skin(Pos2),
    Position,
    Restore(dialog::Choice),
    Preview(
        Option<(
            agentmochi_core::sprites::Pack,
            agentmochi_core::alerts::EventKind,
        )>,
    ),
    ConnectService(Provider),
    Details(u64),
    Connect(u64),
    Add(Provider),
    Browse(Provider),
    ImportDaily,
    Status(Provider),
    UpdateFolder,
}
impl Draft {
    fn can_edit_local_skin(&self) -> bool {
        self.page == 3 && !self.updates.installing() && self.sprites.local_available()
    }

    fn clear_secrets(&mut self) {
        self.connections.clear_key();
        self.account.clear_key();
        self.relays.clear();
    }

    fn sync_privacy(&mut self, enabled: bool) {
        self.restore = None;
        self.saved_privacy = enabled;
        self.saved_form.privacy = enabled;
        // Also update the editable copy: saving an unrelated field must
        // not undo privacy enabled from a different window.
        self.form.privacy = enabled;
        if enabled {
            self.clear_secrets();
            self.sprites.hide_offer();
        }
    }

    fn recall_page(&mut self, page: crate::settings_host::Page) {
        use crate::settings_host::Page;
        self.restore = None;
        self.query.clear();
        if matches!(page, Page::General) {
            self.connections.clear_key();
            return;
        }
        self.clear_secrets();
        let private = self.form.privacy || self.saved_privacy;
        match page {
            Page::General => {}
            Page::Add => self.page = 4,
            Page::Connection(id) => {
                self.page = 5;
                if !private {
                    self.connections.inspect(Some(id));
                }
            }
            Page::Relay(id) => {
                self.page = 6;
                if !private {
                    self.relays.open(Some(id));
                }
            }
        }
    }

    fn new(mut f: SettingsForm, notice: &str) -> Self {
        f.summary_mode = SummaryMode::Ball;
        Self {
            saved_form: f.clone(),
            taskbar_accounts: Vec::new(),
            account: Default::default(),
            saved_privacy: f.privacy,
            connections: Default::default(),
            relays: Default::default(),
            plans: Default::default(),
            statistics: Default::default(),
            updates: Default::default(),
            sprites: Default::default(),
            placement: Default::default(),
            restore: None,
            query: String::new(),
            refresh: f.refresh_seconds.to_string(),
            retention: f.history_retention_days.to_string(),
            warning: f.warning_percent.to_string(),
            emergency: f.emergency_percent.to_string(),
            cooldown: f
                .cooldown_minutes
                .map(|n| n.to_string())
                .unwrap_or_default(),
            start: minutes_text(f.quiet_start_minute),
            end: minutes_text(f.quiet_end_minute),
            form: f,
            page: 0,
            notice: notice.into(),
            last_notice: notice.into(),
            error: false,
            repair: None,
            focus_repair: false,
        }
    }
    fn submission(&self) -> Result<SettingsForm, (usize, &'static str, Repair)> {
        let mut form = self.validated()?;
        form.privacy_write = if form.privacy == self.saved_privacy {
            PrivacyWrite::Keep
        } else {
            PrivacyWrite::FromForm
        };
        Ok(form)
    }

    fn validated(&self) -> Result<SettingsForm, (usize, &'static str, Repair)> {
        use agentmochi_core::{history::*, settings::*};
        let mut f = self.form.clone();
        let tr = |zh, eng| if f.language.is_en() { eng } else { zh };
        let number = |raw: &str, min, max| {
            raw.trim()
                .parse::<u32>()
                .ok()
                .filter(|v| (min..=max).contains(v))
        };
        f.refresh_seconds =
            number(&self.refresh, MIN_REFRESH_SECONDS, MAX_REFRESH_SECONDS).ok_or((
                0,
                tr(
                    "刷新间隔需为 1–86400 秒。",
                    "Refresh interval must be 1–86400 seconds.",
                ),
                Repair::Refresh,
            ))?;
        f.history_retention_days = number(&self.retention, MIN_RETENTION_DAYS, MAX_RETENTION_DAYS)
            .ok_or((
                0,
                tr(
                    "历史保留期需为 1–3650 天。",
                    "Keep history for 1–3650 days.",
                ),
                Repair::Retention,
            ))?;
        f.warning_percent = number(&self.warning, 0, 100).ok_or((
            2,
            tr("警告阈值需为 0–100%。", "Warning must be 0–100%."),
            Repair::Warning,
        ))?;
        f.emergency_percent = number(&self.emergency, 0, f.warning_percent).ok_or((
            2,
            tr(
                "紧急阈值需在 0 与警告阈值之间。",
                "Critical must be between 0 and the warning threshold.",
            ),
            Repair::Emergency,
        ))?;
        f.cooldown_minutes = if self.cooldown.trim().is_empty() {
            None
        } else {
            Some(number(&self.cooldown, 0, MAX_COOLDOWN_MINUTES).ok_or((
                2,
                tr(
                    "同级提醒间隔需为 0–1440 分钟，或留空。",
                    "Enter 0–1440 minutes or leave blank.",
                ),
                Repair::Cooldown,
            ))?)
        };
        let hours = |field| {
            (
                2,
                tr(
                    "免打扰起止时间需不同，请按 HH:MM 填写。",
                    "Enter different start and end times in HH:MM format.",
                ),
                field,
            )
        };
        f.quiet_start_minute = parse_minutes(&self.start).ok_or(hours(Repair::QuietStart))?;
        f.quiet_end_minute = parse_minutes(&self.end)
            .filter(|m| *m != f.quiet_start_minute)
            .ok_or(hours(Repair::QuietEnd))?;
        if !f.validate() {
            return Err((self.page, labels(f.language).invalid, Repair::Other));
        }
        Ok(f)
    }

    fn show_invalid(&mut self, (page, message, repair): (usize, &'static str, Repair)) {
        self.query.clear();
        self.page = page;
        self.repair = Some(repair);
        self.focus_repair = true;
        self.error = true;
        self.notice = message.into();
    }
}
impl SettingsWindow {
    pub fn start_form(
        &self,
        form: SettingsForm,
        notice: &str,
        creator: crate::AccountCreator,
        page: crate::settings_host::Page,
        services: crate::services::Services,
    ) {
        let mut draft = Draft::new(form, notice);
        draft.account.creator = Some(creator);
        draft.connections.service = Some(services.connector);
        draft.relays.service = Some(services.relays);
        draft.plans.service = Some(services.plans);
        draft.statistics.service = Some(services.statistics);
        draft.updates.service = Some(services.updates);
        draft.updates.open();
        draft.sprites.open(services.sprites);
        self.state.replace(draft);
        self.recall(page);
    }
    pub fn recall(&self, page: crate::settings_host::Page) {
        self.state.borrow_mut().recall_page(page);
        self.open();
    }
    pub fn finish_work(&self) {
        let mut draft = self.state.borrow_mut();
        draft.account.finish();
        draft.connections.finish();
        draft.relays.finish();
        draft.plans.finish();
        draft.updates.finish();
        draft.sprites.finish();
        draft.statistics.finish();
    }
    pub fn create(tray: HWND, q: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        Self::build(
            tray,
            q,
            Draft::new(
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300),
                "",
            ),
        )
    }
    #[cfg(test)]
    pub fn show(&self, settings: &Settings, prefs: &Preferences, refresh: u32, notice: &str) {
        if !self.visible() {
            self.state.replace(Draft::new(
                SettingsForm::from_parts(settings, prefs, refresh),
                notice,
            ));
        }
        self.open();
    }
    #[cfg(test)]
    pub fn update(&self, panel: &crate::Panel, _settings: &Settings) {
        self.update_notice(&panel.notice);
    }
    pub fn update_taskbar_accounts(&self, taskbar_accounts: Vec<Account>) {
        self.state.borrow_mut().taskbar_accounts = taskbar_accounts;
        self.redraw();
    }
    pub fn update_links(&self, links: agentmochi_core::sprites::Links) {
        self.state.borrow_mut().sprites.update_links(links);
        self.redraw();
    }
    pub fn update_saved(&self, form: SettingsForm) {
        self.state.borrow_mut().saved_form = form;
        self.redraw();
    }
    pub fn update_privacy(&self, enabled: bool) {
        self.state.borrow_mut().sync_privacy(enabled);
        if enabled {
            self.discard_surface();
        }
        self.redraw();
    }
    pub fn update_notice(&self, notice: &str) {
        if !self.visible() || self.state.borrow().last_notice == notice {
            return;
        }
        let mut s = self.state.borrow_mut();
        s.last_notice = notice.into();
        if !s.error {
            s.notice = notice.into();
        }
        drop(s);
        self.redraw();
    }
    fn preview(&self, skin: Option<(SpriteSource, agentmochi_core::alerts::EventKind, &str)>) {
        let (language, position) = {
            let mut draft = self.state.borrow_mut();
            if !draft.error {
                draft.notice.clear();
            }
            (draft.form.language, draft.form.alert_position)
        };
        let label = if language.is_en() {
            "Preview"
        } else {
            "预览"
        };
        let skin = skin.map(|(source, kind, name)| crate::interact::SpriteCue {
            source,
            kind,
            title: format!("{label} · {name}"),
        });
        self.send(Request::Preview(crate::interact::Preview {
            position,
            language,
            skin,
        }));
    }

    pub fn set_notice(&self, notice: Option<String>) {
        self.state.borrow_mut().notice = notice.unwrap_or_default();
        self.redraw();
    }
}
fn choice<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, label: &str) {
    // The default selectable adds a stroke only on hover, changing its measured width.
    let selected = *current == value;
    let inverse = selected && crate::glass::contrast();
    let mut button = Button::new(RichText::new(label).color(if inverse { PAPER } else { INK }))
        .selected(selected)
        .min_size(vec2(84., 32.))
        .stroke(agentmochi_ui::egui::Stroke::NONE);
    if inverse {
        button = button.fill(INK);
    }
    let response = ui.add(button);
    if response.has_focus() {
        ui.painter().rect_stroke(
            if inverse {
                response.rect.expand(2.)
            } else {
                response.rect
            },
            CONTROL_RADIUS,
            (1_f32, FOCUS),
            agentmochi_ui::egui::StrokeKind::Inside,
        );
    }
    if response.clicked() {
        *current = value;
    }
}

fn field(ui: &mut Ui, name: &str, value: &mut String, width: f32) {
    editor(ui, name, value, width, false, None);
}
fn editor(
    ui: &mut Ui,
    name: &str,
    value: &mut String,
    width: f32,
    focus: bool,
    hint: Option<&str>,
) {
    ui.horizontal(|u| {
        u.set_height(ROW);
        u.label(name);
        if let Some(hint) = hint {
            use agentmochi_ui::egui::{
                Align2, FontId, RectAlign, Sense, Tooltip, WidgetInfo, WidgetType,
            };
            let (rect, response) =
                u.allocate_exact_size(vec2(18., 18.), Sense::focusable_noninteractive());
            response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, hint));
            let active = response.hovered() || response.has_focus();
            let ink = if active { FOCUS } else { SUB };
            u.painter().circle_stroke(rect.center(), 7., (1., ink));
            u.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "?",
                FontId::proportional(12.),
                ink,
            );
            if active {
                let space = u.max_rect().right() - width - rect.right() - 24.;
                let mut tooltip = Tooltip::for_widget(&response).width(space.clamp(150., 270.));
                tooltip.popup = tooltip.popup.align(RectAlign::RIGHT).gap(6.);
                tooltip.show(|u| {
                    u.label(hint);
                });
            }
        }
        u.with_layout(Layout::right_to_left(Align::Center), |u| {
            let r = u.add(
                TextEdit::singleline(value)
                    .desired_width(width)
                    .char_limit(128)
                    .margin(Margin::symmetric(9, 5)),
            );
            if focus {
                r.request_focus();
                r.scroll_to_me(Some(Align::Center));
            } else if r.gained_focus() {
                r.scroll_to_me(None);
            }
        });
    });
}
impl Content for Draft {
    type Action = Command;
    fn handle_escape(&mut self) -> bool {
        if self.restore.take().is_some() {
            return true;
        }
        let filtered = !self.query.is_empty();
        self.query.clear();
        filtered
    }
    fn allow_close(&mut self) -> bool {
        if self.updates.installing() {
            return false;
        }
        if self.sprites.allow_close() {
            true
        } else {
            self.account.clear_key();
            self.connections.clear_key();
            self.relays.clear();
            self.page = 3;
            false
        }
    }
    fn closing(&mut self) {
        self.restore = None;
        self.sprites.cancel();
        self.updates.cancel();
        self.clear_secrets();
    }
    const CLASS: &'static str = "AgentMochiSettings";
    fn english(&self) -> bool {
        self.form.language.is_en()
    }
    fn title(&self) -> String {
        labels(self.form.language).title.into()
    }
    fn draw(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut action = None;
        let en = self.english();
        let private = self.form.privacy || self.saved_privacy;
        self.updates.poll(ui);
        if self.updates.installing() {
            ui.disable();
        }
        self.sprites.poll(ui, private);
        if let Some(service) = self.restore {
            if self.can_edit_local_skin() {
                let name = service_name(service);
                let (title, message, button) = if en {
                    (
                        "Restore default skin?",
                        format!(
                            "Remove the custom skin for {name}.\nThe next alert will use the service’s animation pack if installed."
                        ),
                        "Restore",
                    )
                } else {
                    (
                        "恢复默认皮肤？",
                        format!(
                            "将移除 {name} 的本地自定义皮肤。\n若已安装该服务的精灵动画包，下次提醒将使用该动画包。"
                        ),
                        "确认恢复",
                    )
                };
                return dialog::confirm(ui, en, title, &message, button).map(Command::Restore);
            }
            self.restore = None;
        }
        let f = &mut self.form;
        let t = labels(f.language);
        let recommendations = self.sprites.count();
        let results = search::filter(ui, &mut self.query, en);
        sidebar(ui, "", |u| {
            if !results.visible.contains(&true) {
                u.add_space(6.);
                u.label(
                    RichText::new(if en {
                        "No settings found"
                    } else {
                        "没有匹配的设置"
                    })
                    .size(13.)
                    .color(SUB),
                );
                return;
            }
            let symbols = [
                Symbol::General,
                Symbol::Taskbar,
                Symbol::Alerts,
                Symbol::Sprites,
                Symbol::Add,
                Symbol::Connect,
                Symbol::Relay,
                Symbol::Calendar,
                Symbol::Stats,
                Symbol::Updates {
                    ready: self.updates.info.offer_install(),
                },
            ];
            for (i, ((zh, eng, ..), symbol)) in PAGES.iter().zip(symbols).enumerate() {
                if !results.visible[i] {
                    continue;
                }
                if i == 4 && self.query.trim().is_empty() {
                    u.add_space(6.);
                    let (r, _) = u.allocate_exact_size(
                        vec2(u.available_width(), 1.),
                        agentmochi_ui::egui::Sense::hover(),
                    );
                    u.painter()
                        .hline(r.shrink2(vec2(12., 0.)).x_range(), r.center().y, (1., LINE));
                    u.add_space(6.);
                }
                let badge;
                let title = if i == 3 && recommendations > 0 {
                    badge = format!("{} · {recommendations}", if en { eng } else { zh });
                    &badge
                } else if i == 9 && self.updates.info.offer_install() {
                    if en {
                        "Update ready"
                    } else {
                        "更新已就绪"
                    }
                } else if i == 9 && self.updates.info.newer() {
                    if en {
                        "Update available"
                    } else {
                        "更新  ·  有新版本"
                    }
                } else if en {
                    eng
                } else {
                    zh
                };
                let clicked = u
                    .push_id(i, |u| nav(u, title, i == self.page, Some(symbol)))
                    .inner;
                if clicked || results.open == Some(i) {
                    self.query.clear();
                    u.ctx().request_repaint();
                    if self.page == i {
                        continue;
                    }
                    self.account.clear_key();
                    if self.page == 5 {
                        self.connections.clear_key();
                        self.sprites.hide_offer();
                    }
                    if self.page == 6 {
                        self.relays.clear();
                    }
                    if i == 3 {
                        self.sprites.refresh();
                    }
                    if i == 9 {
                        self.updates.open();
                    }
                    if i == 8 && !private {
                        self.statistics.open();
                    }
                    if i == 7 && !private {
                        self.plans.open();
                    }
                    if i == 6 && !private {
                        self.relays.open(None)
                    }
                    if i == 5 && !private {
                        self.connections.inspect(None);
                    }
                    self.page = i;
                }
            }
        });
        let (zh, eng, sub, desc) = PAGES[self.page];
        if private && (4..=8).contains(&self.page) {
            header(
                ui,
                if en { eng } else { zh },
                if en {
                    "Privacy mode is on."
                } else {
                    "隐私模式已开启。"
                },
            );
            body(ui, "private-page", |u| {
                group(u, |u| {
                    u.label(if en {
                        "Turn off privacy mode in General and save to manage account data."
                    } else {
                        "如需管理账号，请在「通用」中关闭隐私模式并保存。"
                    });
                    if primary(u, if en { "General" } else { "前往通用" }).clicked() {
                        self.page = 0;
                    }
                });
            });
            return None;
        }
        if self.page == 4 {
            return self.account.draw(ui, en);
        }
        header(ui, if en { eng } else { zh }, if en { desc } else { sub });
        if self.page == 3 {
            return self
                .sprites
                .draw(ui, en, &mut f.character_enabled, &self.notice);
        }
        if self.page == 5 {
            return self.connections.draw(ui, en, &mut self.sprites);
        }
        if self.page == 9 {
            let unsaved = self.updates.info.offer_install()
                && self.validated().as_ref().ok() != Some(&self.saved_form);
            return self
                .updates
                .draw(ui, en, self.sprites.transferring(), unsaved);
        }
        if self.page == 8 {
            return self.statistics.draw(ui, en);
        }
        if self.page == 7 {
            return self.plans.draw(ui, en);
        }
        if self.page == 6 {
            return self.relays.draw(ui, en);
        }
        let focus = std::mem::take(&mut self.focus_repair)
            .then_some(self.repair)
            .flatten();
        let number = |u: &mut Ui, title: &str, text: &mut String, field| {
            let hint = (field == Repair::Cooldown).then_some(if en {
                "Leave blank for one alert per level for each metric in a quota period."
            } else {
                "不填则只提醒一次。\n每个指标、周期和提醒级别分别计算。"
            });
            editor(u, title, text, 100., focus == Some(field), hint);
        };
        body(ui, self.page, |u| {
            u.push_id(self.page, |u| match self.page {
                0 => {
                    group(u, |u| {
                        u.horizontal(|u| {
                            u.set_height(ROW);
                            u.label(if en { "Language" } else { "界面语言" });
                            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                choice(u, &mut f.language, Language::EnUs, "English");
                                choice(u, &mut f.language, Language::ZhCn, "简体中文");
                            });
                        });
                        row_rule(u);
                        toggle(u, t.autostart, &mut f.autostart);
                        row_rule(u);
                        toggle(u, if en { "Privacy mode" } else { "隐私模式" }, &mut f.privacy);
                        u.label(
                            RichText::new(if en {
                                "Hide account names, balances and billing details. Percentages stay visible."
                            } else {
                                "共享屏幕时隐藏账号名、金额和订阅信息，保留额度百分比。"
                            })
                            .size(13.)
                            .color(SUB),
                        );
                    });
                    group(u, |u| {
                        number(u, t.refresh, &mut self.refresh, Repair::Refresh);
                        row_rule(u);
                        number(u, t.retention, &mut self.retention, Repair::Retention);
                    });
                }
                1 => {
                    group(u, |u| {
                        toggle(u, t.visible, &mut f.summary_visible);
                        row_rule(u);
                        u.add_enabled_ui(f.summary_visible && f.provider_layout.mode == agentmochi_core::summary::ProviderMode::Auto, |u| {
                            toggle(u, t.urgent, &mut f.urgent_first);
                        });
                        row_rule(u);
                        indicator::layout(u, en, &mut f.provider_layout, &self.taskbar_accounts, private);
                    });
                    u.add_space(8.);
                    indicator::picker(u, en, &mut f.indicator_style);
                }
                2 => {
                    if self.placement.draw(u, en, &mut f.alert_position) {
                        action = Some(Command::Preview(None));
                    }
                    group(u, |u| {
                        toggle(u, t.toast, &mut f.toast_enabled);
                        number(u, t.warning, &mut self.warning, Repair::Warning);
                        number(u, t.emergency, &mut self.emergency, Repair::Emergency);
                        number(u, t.cooldown, &mut self.cooldown, Repair::Cooldown);
                        row_rule(u);
                        toggle(u, t.quiet_enabled, &mut f.quiet_hours_enabled);
                        if f.quiet_hours_enabled || matches!(self.repair, Some(Repair::QuietStart | Repair::QuietEnd)) {
                            number(u, t.quiet_start, &mut self.start, Repair::QuietStart);
                            number(u, t.quiet_end, &mut self.end, Repair::QuietEnd);
                        }
                    });
                }
                _ => unreachable!("separate settings page"),
            });
        });
        footer(ui, |u| {
            if primary(u, t.save).clicked() {
                action = Some(Command::Save);
            }
            if u.add(Button::new(t.close).min_size(vec2(80., 32.)))
                .clicked()
            {
                action = Some(Command::Close);
            }
            u.add(
                Label::new(RichText::new(&self.notice).size(13.).color(if self.error {
                    INK
                } else {
                    SUB
                }))
                .wrap(),
            );
        });
        action
    }
    fn dispatch(w: &SettingsWindow, a: Command) {
        match a {
            Command::Save => {
                let mut s = w.state.borrow_mut();
                let t = labels(s.form.language);
                match s.submission() {
                    Ok(form) => {
                        s.error = false;
                        s.repair = None;
                        s.notice = t.submitted.into();
                        drop(s);
                        w.send(Request::SaveSettings(Box::new(form)));
                    }
                    Err(error) => s.show_invalid(error),
                }
            }
            Command::Close => unsafe {
                PostMessageW(w.hwnd, WM_CLOSE, 0, 0);
            },
            Command::Details(id) => {
                w.send(Request::Open(crate::interact::View::Account(id)));
            }
            Command::Position => {
                let mut draft = w.state.borrow_mut();
                draft.page = 2;
                draft.query.clear();
            }
            Command::Preview(selection) => {
                let en = w.state.borrow().english();
                w.preview(
                    selection.map(|(p, kind)| (SpriteSource::Downloaded(p), kind, p.name(en))),
                );
            }
            Command::ConnectService(provider) => {
                let mut draft = w.state.borrow_mut();
                draft.connections.for_provider(provider);
                draft.page = 5;
            }
            Command::Connect(id) => {
                let mut draft = w.state.borrow_mut();
                draft.connections.inspect(Some(id));
                draft.page = 5;
            }
            Command::Add(provider) => {
                let mut draft = w.state.borrow_mut();
                draft.account.prepare(provider);
                draft.page = 4;
            }
            Command::ImportDaily => {
                if let Some(path) = skin_menu::pick_file(w.hwnd, "JSON (*.json)\0*.json\0") {
                    w.state.borrow_mut().statistics.preview(path.into());
                }
            }
            Command::UpdateFolder => {
                updates::open_folder(&w.state, |path| updates::shell_open(w.hwnd, path));
            }
            Command::Status(provider) => {
                if !statistics::open_status(w.hwnd, provider) {
                    w.state.borrow_mut().statistics.link_error = true;
                    w.redraw();
                }
            }
            Command::Browse(provider) => {
                let filter = match provider {
                    Provider::Codex => "Codex (codex.exe)\0codex.exe\0",
                    Provider::GithubCopilot => {
                        "GitHub Copilot (copilot-runtime.exe)\0copilot-runtime.exe\0"
                    }
                    _ => return,
                };
                if let Some(path) = skin_menu::pick_file(w.hwnd, filter) {
                    w.state.borrow_mut().connections.set_path(path);
                }
            }
            Command::Restore(choice) => {
                let mut d = w.state.borrow_mut();
                if let Some(service) = d.restore.take()
                    && choice == dialog::Choice::Accept
                    && d.can_edit_local_skin()
                {
                    d.sprites
                        .apply_local(service, skin_menu::LocalSkin::Restore);
                }
            }
            Command::Skin(pos) => {
                let en = w.state.borrow().form.language.is_en();
                skin_menu::show(w.hwnd, en, w, w.screen(pos));
                w.redraw();
            }
        }
    }
}
#[cfg(test)]
pub(crate) fn save_settings_frame(
    surface: &agentmochi_ui::surface::Surface,
    name: &str,
    width: usize,
    height: usize,
) {
    crate::save_frame(
        name,
        width as u32,
        height as u32,
        png::ColorType::Rgb,
        || {
            surface
                .pixels
                .iter()
                .flat_map(|[b, g, r, _]| [*r, *g, *b])
                .collect()
        },
    );
}
#[cfg(test)]
mod interaction {
    use super::{Content, Draft};
    use agentmochi_ui::{
        egui::{Event, Modifiers, PointerButton, pos2},
        surface::Surface,
    };

    pub(super) fn frame(draft: &mut Draft, s: &mut Surface, events: Vec<Event>) {
        s.input.events = events;
        for _ in 0..2 {
            draw_frame(draft, s);
        }
    }

    fn draw_frame(draft: &mut Draft, s: &mut Surface) {
        s.frame(824, 574, 1., |ui| {
            assert!(draft.frame(ui).0.is_none());
        });
    }

    pub(super) fn settle(d: &mut Draft, s: &mut Surface, pending: impl Fn(&Draft) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pending(d) {
            assert!(std::time::Instant::now() < deadline, "job did not finish");
            draw_frame(d, s);
        }
    }

    pub(super) fn pointer_button(pos: agentmochi_ui::egui::Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    pub(super) fn click(d: &mut Draft, s: &mut Surface, x: f32, y: f32) {
        let pos = pos2(x, y);
        for pressed in [true, false] {
            frame(
                d,
                s,
                vec![Event::PointerMoved(pos), pointer_button(pos, pressed)],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_labels_only_disambiguate_duplicate_names() {
        let work = Account {
            id: 7,
            provider: Provider::Deepseek,
            alias: "Work".into(),
            enabled: true,
        };
        let mut accounts = [
            work.clone(),
            Account {
                id: 8,
                alias: "Home".into(),
                ..work.clone()
            },
        ];
        assert_eq!(
            account_label(&work, accounts.iter(), false),
            "DeepSeek · Work"
        );
        accounts[1].alias.clone_from(&work.alias);
        for en in [true, false] {
            assert_ne!(
                account_label(&work, accounts.iter(), en),
                account_label(&accounts[1], accounts.iter(), en)
            );
        }
    }

    #[test]
    fn blank_cooldown_round_trips_and_hover_explains_it() {
        use agentmochi_ui::{
            egui::{Event, pos2},
            surface::Surface,
        };
        let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        form.quiet_hours_enabled = true;
        let mut d = Draft::new(form, "");
        d.page = 2;
        d.cooldown = " ".into();
        let saved = d.validated().unwrap();
        assert_eq!(saved.cooldown_minutes, None);
        assert!(Draft::new(saved, "").cooldown.is_empty());
        d.cooldown.clear();
        let mut s = Surface::default();
        interaction::frame(&mut d, &mut s, vec![]);
        save_settings_frame(&s, "quiet-hours", 824, 574);
        let before = s.pixels.clone();
        interaction::frame(&mut d, &mut s, vec![Event::PointerMoved(pos2(364., 386.))]);
        save_settings_frame(&s, "cooldown-help", 824, 574);
        assert!(
            (375..398)
                .any(|y| before[y * 824 + 400..y * 824 + 650]
                    != s.pixels[y * 824 + 400..y * 824 + 650]),
            "tooltip missing"
        );
        assert!(
            (415..445)
                .all(|y| before[y * 824 + 224..y * 824 + 370]
                    == s.pixels[y * 824 + 224..y * 824 + 370]),
            "help obscures quiet hours label"
        );
        d.cooldown = "0".into();
        assert_eq!(d.validated().unwrap().cooldown_minutes, Some(0));
        for input in ["-1", "1441", "5a"] {
            d.cooldown = input.into();
            assert_eq!(d.validated().unwrap_err().2, Repair::Cooldown);
        }
        for language in [Language::ZhCn, Language::EnUs] {
            let text = labels(language);
            assert!(!text.quiet_start.contains("HH:MM") && !text.quiet_end.contains("HH:MM"));
        }
    }

    #[test]
    fn hovering_choices_keeps_neighbors_stationary() {
        use agentmochi_ui::{
            egui::{Event, pos2},
            surface::Surface,
        };
        let mut surface = Surface::default();
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300),
            "",
        );
        for (page, x, y, left, right) in [
            (0, 740., 119., 692, 788), // English next to the selected language
            (0, 650., 119., 600, 692),
            (0, 90., 149., 0, 183),    // sidebar
            (0, 660., 542., 620, 710), // Close next to Save
            (0, 750., 542., 710, 810),
            (1, 766., 119., 724, 788), // ring switch
        ] {
            draft.page = page;
            let mut draw = |event| {
                interaction::frame(&mut draft, &mut surface, vec![event]);
                surface.pixels.clone()
            };
            let base = draw(Event::PointerGone);
            let hover = draw(Event::PointerMoved(pos2(x, y)));
            for (i, (a, b)) in base.iter().zip(&hover).enumerate() {
                if a != b {
                    assert!(
                        (left..right).contains(&(i % 824)) && (i / 824).abs_diff(y as usize) <= 19,
                        "hover {x},{y} moved pixel {},{}",
                        i % 824,
                        i / 824
                    );
                }
            }
        }
    }
    #[test]
    fn draft_only_submits_an_intentional_privacy_change() {
        let mut draft = Draft::new(
            SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 180),
            "",
        );
        draft.warning = "40".into();
        for private in [false, true, false] {
            draft.sync_privacy(private);
            assert_eq!(
                draft.submission().unwrap().privacy_write,
                PrivacyWrite::Keep
            );
            draft.form.privacy = !private;
            let form = draft.submission().unwrap();
            assert_eq!(form.privacy_write, PrivacyWrite::FromForm);
            assert_eq!(form.privacy, !private);
            assert_eq!(form.warning_percent, 40);
        }
    }

    #[test]
    fn old_drafts_save_as_ring_without_changing_other_preferences() {
        for mode in SummaryMode::ALL {
            let mut f =
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
            f.summary_mode = mode;
            f.fixed_services = vec![Provider::Kimi, Provider::Deepseek];
            f.summary_visible = false;
            f.urgent_first = false;
            let mut draft = Draft::new(f.clone(), "");
            f.summary_mode = SummaryMode::Ball;
            assert_eq!(draft.validated(), Ok(f));
            draft.warning = "101".into();
            assert_eq!(draft.validated().unwrap_err().2, Repair::Warning);
            draft.warning = "40".into();
            draft.start = "24:00".into();
            assert_eq!(draft.validated().unwrap_err().2, Repair::QuietStart);
            draft.start = draft.end.clone();
            assert_eq!(draft.validated().unwrap_err().2, Repair::QuietEnd);
        }
    }

    #[test]
    fn restore_can_be_dismissed_without_editing_the_draft() {
        let f = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        let mut d = Draft::new(f, "");
        d.page = 3;
        d.query = "skin".to_owned();
        d.cooldown = "62".into();
        d.restore = Some(Provider::Deepseek);
        assert!(d.handle_escape());
        assert_eq!(d.restore, None);
        assert_eq!(d.query, "skin");
        assert_eq!(d.cooldown, "62");
        assert!(!d.sprites.transferring());
        d.restore = Some(Provider::Codex);
        d.recall_page(crate::settings_host::Page::Add);
        assert!(d.restore.is_none());
        d.page = 3;
        let mut surface = agentmochi_ui::surface::Surface::default();
        for (language, name) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
            d.form.language = language;
            d.restore = Some(Provider::ClaudeCode);
            let [w, h] = Draft::SIZE.map(|n| n as usize);
            surface.frame(w, h, 1., |ui| {
                assert!(d.frame(ui).0.is_none());
            });
            save_settings_frame(&surface, &format!("restore-{name}"), w, h);
            assert_eq!(d.restore, Some(Provider::ClaudeCode));
            d.closing();
            assert_eq!(d.restore, None);
        }
    }

    #[test]
    fn pages_keep_values_at_all_scales() {
        use agentmochi_ui::surface::Surface;
        let mut surface = Surface::default();
        for (i, scale) in [1., 1.25, 1.5, 2.].into_iter().enumerate() {
            let mut f =
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
            f.language = if i % 2 == 0 {
                Language::ZhCn
            } else {
                Language::EnUs
            };
            f.summary_mode = SummaryMode::Ball;
            let mut draft = Draft::new(f.clone(), "");
            let w = (824. * scale) as usize;
            let h = (574. * scale) as usize;
            let mut caption = None;
            for page in 0..PAGES.len() {
                draft.page = page;
                surface.frame(w, h, scale, |ui| {
                    assert!(draft.frame(ui).0.is_none());
                });
                assert_eq!(draft.validated(), Ok(f.clone()));
                // A button drawn over the system actions used to be obscured and unclickable.
                let corner: Vec<_> = surface
                    .pixels
                    .chunks_exact(w)
                    .take((46. * scale) as usize)
                    .flat_map(|row| &row[w - (108. * scale) as usize..])
                    .copied()
                    .collect();
                assert!(
                    caption.get_or_insert_with(|| corner.clone()) == &corner,
                    "page {page} paints over the caption at scale {scale}"
                );
                if page < 4 {
                    save_settings_frame(&surface, &format!("page-{page}-{w}"), w, h);
                }
                assert_eq!(surface.pixels[w * 10 + 10], [248, 247, 247, 255]);
                assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            }
        }
    }
}
