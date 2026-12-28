//! Settings drafts and independent account onboarding.
mod connections;
mod onboarding;
mod portraits;
mod relays;
mod search;
mod sprites;
mod statistics;
mod subscriptions;
mod updates;
use crate::{interact::Request, panels::*, tray::post_request};
use agentmochi_core::{
    model::Provider,
    settings::{Language, Settings, SettingsForm},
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

const WINDOW_TITLE_ZH: &str = "AgentMochi 设置";
const WINDOW_TITLE_EN: &str = "AgentMochi Settings";
const PAGES: [(&str, &str, &str, &str); 10] = [
    (
        "通用",
        "General",
        "设置语言、开机启动、隐私和数据刷新频率。",
        "Manage language, startup, privacy and data refresh.",
    ),
    (
        "任务栏",
        "Taskbar",
        "单击任务栏图标查看用量，右键可切换模式。",
        "Click the taskbar icon for usage. Right-click to switch modes.",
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
        "按需安装皮肤。预警时，精灵在屏幕右下角显示 5 秒。",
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
        "检查新版本并下载已验证的 Windows 安装包或便携包。",
        "Check and download verified Windows releases.",
    ),
];

/// 设置窗口所有可见文案；切换语言时更新控件文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    pub title: &'static str,

    pub autostart: &'static str,
    pub visible: &'static str,
    pub slots3: &'static str,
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
    pub mode: &'static str,
    pub fixed: &'static str,
    pub carousel_all: &'static str,
    pub carousel_interval: &'static str,
    pub active_window: &'static str,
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
            visible: "Show taskbar summary",
            slots3: "Three smart slots (off = two)",
            urgent: "Urgent services take priority",
            toast: "Windows notifications",
            character: "Show sprites on alerts",
            quiet_enabled: "Enable custom quiet hours",
            refresh: "Refresh interval (seconds)",
            warning: "Warning threshold (%)",
            emergency: "Emergency threshold (%)",
            cooldown: "Same-level cooldown (minutes)",
            retention: "History retention (days)",
            quiet_start: "Quiet start (HH:MM)",
            quiet_end: "Quiet end (HH:MM)",
            mode: "Taskbar display mode",
            fixed: "Choose 2–4 services in display order.",
            carousel_all: "Rotate normal services (off = pinned only)",
            carousel_interval: "Carousel interval (3–60 s)",
            active_window: "Activity expiry (s)",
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
            visible: "显示任务栏摘要",
            slots3: "显示三格（关闭时显示两格）",
            urgent: "优先显示告急服务",
            toast: "Windows 通知",
            character: "预警时显示精灵",
            quiet_enabled: "启用自定义免打扰时段",
            refresh: "刷新间隔 · 秒",
            warning: "警告阈值 · %",
            emergency: "紧急阈值 · %",
            cooldown: "同级提醒间隔 · 分钟",
            retention: "历史保留期 · 天",
            quiet_start: "免打扰开始 · HH:MM",
            quiet_end: "免打扰结束 · HH:MM",
            mode: "任务栏显示模式",
            fixed: "按显示顺序选择 2–4 家服务。",
            carousel_all: "轮播全部正常服务 · 关闭时仅轮播置顶",
            carousel_interval: "轮播间隔 · 3–60 秒",
            active_window: "活跃过期窗口 · 秒",
            skin_note: "本地皮肤…",
            save: "保存",
            close: "关闭",
            invalid: "设置无效（请检查阈值倒置、范围或 HH:MM），未保存任何更改。",
            submitted: "已提交保存，更改在后台写入。",
        }
    }
}

fn mode_label(language: Language, mode: SummaryMode) -> &'static str {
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

fn minutes_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn parse_minutes(raw: &str) -> Option<u16> {
    let (hour, minute) = raw.trim().split_once(':')?;
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn mode_hint(mode: SummaryMode, en: bool) -> &'static str {
    let (zh, eng) = match mode {
        SummaryMode::Ball => (
            "中心图标代表当前服务。将鼠标放在用量环上，可查看剩余值和重置时间。",
            "The icon identifies the service. Hover for remaining usage and reset times.",
        ),
        SummaryMode::Smart => (
            "根据置顶顺序和近期使用情况选择服务。",
            "Show pinned and recently used services first.",
        ),
        SummaryMode::Quiet => (
            "平时只显示一个圆点，可选择在告急时显示读数。",
            "Show a single dot between urgent alerts.",
        ),
        SummaryMode::Fixed => (
            "按你指定的顺序显示服务，只有已启用的账号参与。",
            "Show services in your preferred order. Only enabled accounts appear.",
        ),
        SummaryMode::DotMatrix => (
            "每家服务显示一个小环，悬停查看详细读数。",
            "Show a small ring for each service. Hover for details.",
        ),
        SummaryMode::Carousel => (
            "每次显示最多两家服务，鼠标悬停时暂停轮播。",
            "Rotate up to two services at a time. Hover to pause.",
        ),
        SummaryMode::Active => (
            "只读取已授权文件的修改时间。没有近期活动时，按智能模式排序。",
            "Use authorized file timestamps. Without recent activity, use smart ordering.",
        ),
    };
    if en { eng } else { zh }
}

fn fixed_selectors(u: &mut Ui, selected: &mut Vec<Provider>, en: bool) {
    let count = (selected.len() + 1).clamp(2, 4);
    for index in 0..count {
        u.horizontal(|u| {
            u.set_height(ROW);
            u.label(format!(
                "{} {}",
                if en { "Service" } else { "服务" },
                index + 1
            ));
            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                let empty = if en { "Not selected" } else { "未选择" };
                let current = selected.get(index).copied();
                u.add_enabled_ui(index <= selected.len(), |u| {
                    service_picker(
                        u,
                        picker(("fixed", index), 176., 240.),
                        current,
                        empty,
                        |u| {
                            // egui remembers the popup size on the click frame. Lay out
                            // every row before applying a change, including a removal.
                            let clear = nav(u, empty, current.is_none(), None);
                            let mut picked = None;
                            for (provider, name) in onboarding::SERVICES {
                                if index == selected.len() && selected.contains(&provider) {
                                    continue;
                                }
                                if nav(
                                    u,
                                    name,
                                    current == Some(provider),
                                    Some(Symbol::Service(agentmochi_core::summary::provider_mark(
                                        provider,
                                    ))),
                                ) {
                                    picked = Some(provider);
                                }
                            }
                            if clear {
                                if current.is_some() {
                                    selected.remove(index);
                                }
                                u.close();
                            } else if let Some(provider) = picked {
                                if let Some(other) = selected.iter().position(|p| *p == provider) {
                                    selected.swap(index, other);
                                } else if index == selected.len() {
                                    selected.push(provider);
                                } else {
                                    selected[index] = provider;
                                }
                                u.close();
                            }
                        },
                    );
                });
            });
        });
    }
}

pub type SettingsWindow = Window<Draft>;
pub struct Draft {
    account: onboarding::Form,
    saved_privacy: bool,
    connections: connections::Form,
    relays: relays::Form,
    plans: subscriptions::Form,
    statistics: statistics::Form,
    updates: updates::Form,
    sprites: sprites::Form,
    skin_jobs: Vec<std::thread::JoinHandle<()>>,
    query: String,
    form: SettingsForm,
    refresh: String,
    retention: String,
    warning: String,
    emergency: String,
    cooldown: String,
    start: String,
    end: String,
    fixed: Vec<Provider>,
    carousel: String,
    active: String,
    pub(crate) page: usize,
    notice: String,
    last_notice: String,
    error: bool,
    repair: Option<Repair>,
    focus_repair: bool,
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Repair {
    Fixed,
    Carousel,
    Active,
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
    Preview(
        agentmochi_core::sprites::Pack,
        agentmochi_core::alerts::EventKind,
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
    fn clear_secrets(&mut self) {
        self.connections.clear_key();
        self.account.clear_key();
        self.relays.clear();
    }

    fn sync_privacy(&mut self, enabled: bool) {
        self.saved_privacy = enabled;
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

    fn new(f: SettingsForm, notice: &str) -> Self {
        Self {
            account: Default::default(),
            saved_privacy: f.privacy,
            connections: Default::default(),
            relays: Default::default(),
            plans: Default::default(),
            statistics: Default::default(),
            updates: Default::default(),
            sprites: Default::default(),
            skin_jobs: Vec::new(),
            query: String::new(),
            refresh: f.refresh_seconds.to_string(),
            retention: f.history_retention_days.to_string(),
            warning: f.warning_percent.to_string(),
            emergency: f.emergency_percent.to_string(),
            cooldown: f.cooldown_minutes.to_string(),
            start: minutes_text(f.quiet_start_minute),
            end: minutes_text(f.quiet_end_minute),
            fixed: f.fixed_services.clone(),
            carousel: f.carousel_seconds.to_string(),
            active: f.active_window_seconds.to_string(),
            form: f,
            page: 0,
            notice: notice.into(),
            last_notice: notice.into(),
            error: false,
            repair: None,
            focus_repair: false,
        }
    }
    fn validated(&self) -> Result<SettingsForm, (usize, &'static str, Repair)> {
        use agentmochi_core::{history::*, settings::*, summary::*};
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
        f.cooldown_minutes = number(&self.cooldown, 0, MAX_COOLDOWN_MINUTES).ok_or((
            2,
            tr(
                "同级提醒间隔需为 0–1440 分钟。",
                "Cooldown must be 0–1440 minutes.",
            ),
            Repair::Cooldown,
        ))?;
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
        if (f.summary_mode == SummaryMode::Fixed || !self.fixed.is_empty())
            && (!(MIN_FIXED_SERVICES..=MAX_FIXED_SERVICES).contains(&self.fixed.len())
                || self
                    .fixed
                    .iter()
                    .enumerate()
                    .any(|(i, p)| self.fixed[..i].contains(p)))
        {
            return Err((
                1,
                tr(
                    "固定模式需选择 2–4 家不同服务。",
                    "Select 2–4 different services for Fixed mode.",
                ),
                Repair::Fixed,
            ));
        }
        f.fixed_services.clone_from(&self.fixed);
        f.carousel_seconds = number(&self.carousel, MIN_CAROUSEL_SECONDS, MAX_CAROUSEL_SECONDS)
            .ok_or((
                1,
                tr(
                    "轮播间隔需为 3–60 秒。",
                    "Carousel interval must be 3–60 seconds.",
                ),
                Repair::Carousel,
            ))?;
        f.active_window_seconds = number(
            &self.active,
            MIN_ACTIVE_WINDOW_SECONDS,
            MAX_ACTIVE_WINDOW_SECONDS,
        )
        .ok_or((
            1,
            tr(
                "活跃过期窗口需为 1–86400 秒。",
                "Activity expiry must be 1–86400 seconds.",
            ),
            Repair::Active,
        ))?;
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
        for work in draft.skin_jobs.drain(..) {
            let _ = work.join();
        }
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
    pub fn update_links(&self, links: agentmochi_core::sprites::Links) {
        self.state.borrow_mut().sprites.update_links(links);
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
    editor(ui, name, value, width, false);
}
fn editor(ui: &mut Ui, name: &str, value: &mut String, width: f32, focus: bool) {
    ui.horizontal(|u| {
        u.set_height(ROW);
        u.label(name);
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
    fn dismiss_filter(&mut self) -> bool {
        let filtered = !self.query.is_empty();
        self.query.clear();
        filtered
    }
    fn allow_close(&mut self) -> bool {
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
        self.sprites.cancel();
        self.updates.cancel();
        self.clear_secrets();
    }
    const CLASS: &'static str = "AgentMochiSettings";
    fn title(&self) -> String {
        labels(self.form.language).title.into()
    }
    fn draw(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut action = None;
        let f = &mut self.form;
        let en = f.language.is_en();
        let t = labels(f.language);
        let private = f.privacy || self.saved_privacy;
        self.updates.poll(ui);
        self.skin_jobs.retain(|job| !job.is_finished());
        self.sprites.poll(ui, private, !self.skin_jobs.is_empty());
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
                Symbol::Updates,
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
            return self.updates.draw(ui, en);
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
            editor(u, title, text, 100., focus == Some(field));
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
                        toggle(u, t.autostart, &mut f.autostart);
                        toggle(u, t.visible, &mut f.summary_visible);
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
                        number(u, t.retention, &mut self.retention, Repair::Retention);
                    });
                }
                1 => {
                    group(u, |u| {
                        u.horizontal(|u| {
                            u.set_height(ROW);
                            u.label(t.mode);
                            u.with_layout(Layout::right_to_left(Align::Center), |u| {
                                picker("taskbar_mode", 176., 300.).selected_text(mode_label(f.language, f.summary_mode)).show_ui(u, |u| {
                                    for m in SummaryMode::ALL {
                                        if nav(u, mode_label(f.language, m), m == f.summary_mode, None) {
                                            f.summary_mode = m;
                                            u.close();
                                        }
                                    }
                                });
                            });
                        });
                        toggle(u, t.urgent, &mut f.urgent_first);
                        if f.summary_mode == SummaryMode::Smart {
                            let mut three = f.summary_slots == 3;
                            toggle(u, t.slots3, &mut three);
                            f.summary_slots = if three { 3 } else { 2 };
                        }
                    });
                    u.label(RichText::new(mode_hint(f.summary_mode, en)).size(13.).color(SUB));
                    u.add_space(8.);
                    if f.summary_mode == SummaryMode::Ball {
                        ring_legend(u, en);
                    }
                    // Retain all drafts. If a hidden edit is invalid, expose it for repair.
                    if f.summary_mode == SummaryMode::Fixed || self.repair == Some(Repair::Fixed) {
                        group(u, |u| {
                            u.label(t.fixed);
                            fixed_selectors(u, &mut self.fixed, en);
                        });
                    }
                    if f.summary_mode == SummaryMode::Carousel || self.repair == Some(Repair::Carousel) {
                        group(u, |u| {
                            toggle(u, t.carousel_all, &mut f.carousel_all);
                            number(u, t.carousel_interval, &mut self.carousel, Repair::Carousel);
                        });
                    }
                    if f.summary_mode == SummaryMode::Active || self.repair == Some(Repair::Active) {
                        group(u, |u| {
                            number(u, t.active_window, &mut self.active, Repair::Active);
                        });
                    }
                }
                2 => {
                    group(u, |u| {
                        toggle(u, t.toast, &mut f.toast_enabled);
                        number(u, t.warning, &mut self.warning, Repair::Warning);
                        number(u, t.emergency, &mut self.emergency, Repair::Emergency);
                        number(u, t.cooldown, &mut self.cooldown, Repair::Cooldown);
                    });
                    group(u, |u| {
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
                match s.validated() {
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
            Command::Preview(pack, kind) => {
                let lang = w.state.borrow().form.language;
                let en = lang.is_en();
                w.send(Request::Preview(
                    crate::interact::SpriteSource::Downloaded(pack),
                    kind,
                    format!(
                        "{} · {}",
                        if en { "Preview" } else { "预览" },
                        pack.name(en)
                    ),
                    lang,
                ));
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
                w.state.borrow_mut().updates.open_folder(w.hwnd);
                w.redraw();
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
            Command::Skin(pos) => {
                let en = w.state.borrow().form.language.is_en();
                skin_menu::show(w.hwnd, en, w, w.screen(pos));
                w.state.borrow_mut().sprites.refresh();
                w.redraw();
            }
        }
    }
}
#[cfg(test)]
fn save_settings_frame(
    surface: &agentmochi_ui::surface::Surface,
    name: &str,
    width: usize,
    height: usize,
) {
    if let Some(dir) = std::env::var_os("MOCHI_SETTINGS_FRAMES") {
        let path = std::path::PathBuf::from(dir).join(format!("{name}.png"));
        let mut encoder = png::Encoder::new(
            std::fs::File::create(path).unwrap(),
            width as u32,
            height as u32,
        );
        encoder.set_color(png::ColorType::Rgb);
        let bytes = surface
            .pixels
            .iter()
            .flat_map(|[b, g, r, _]| [*r, *g, *b])
            .collect::<Vec<_>>();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&bytes)
            .unwrap();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
            (1, 700., 119., 600, 788), // mode picker
        ] {
            draft.page = page;
            let mut draw = |event| {
                surface.input.events.push(event);
                for _ in 0..2 {
                    surface.frame(824, 574, 1., |ui| {
                        background(ui);
                        assert!(draft.draw(ui).is_none());
                    });
                }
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
    fn fixed_menu_still_reaches_later_options_after_picking_the_first() {
        use agentmochi_ui::{
            egui::{Event, PointerButton, pos2},
            surface::Surface,
        };
        let mut form = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        form.summary_mode = SummaryMode::Fixed;
        form.fixed_services = vec![Provider::Glm, Provider::Kimi];
        let mut draft = Draft::new(form, "");
        draft.page = 1;
        let mut surface = Surface::default();
        let mut click = |y, draft: &mut Draft| {
            let pos = pos2(665., y);
            surface.input.events.push(Event::PointerMoved(pos));
            for pressed in [None, Some(true), Some(false), None, None] {
                if let Some(pressed) = pressed {
                    surface.input.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                surface.frame(824, 574, 1., |ui| {
                    background(ui);
                    assert!(draft.draw(ui).is_none());
                });
            }
        };
        click(300., &mut draft);
        click(379., &mut draft);
        assert_eq!(draft.fixed, [Provider::Deepseek, Provider::Kimi]);
        click(300., &mut draft);
        click(417., &mut draft);
        let saved = draft.validated().unwrap();
        assert_eq!(saved.fixed_services, [Provider::Kimi, Provider::Deepseek]);
    }

    #[test]
    fn settings_roundtrip() {
        for m in SummaryMode::ALL {
            let mut form =
                SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
            form.summary_mode = m;
            form.fixed_services = vec![Provider::Deepseek, Provider::Kimi];
            let mut draft = Draft::new(form.clone(), "");
            assert_eq!(draft.validated(), Ok(form));
            draft.warning = "0".into();
            assert!(draft.validated().is_err());
            draft.warning = "40".into();
            draft.carousel = "2".into();
            assert!(draft.validated().is_err());
            draft.carousel = "3".into();
            draft.start = "24:00".into();
            assert!(draft.validated().is_err());
            draft.start = "09:00".into();
            draft.fixed = vec![Provider::Kimi, Provider::Kimi];
            assert!(draft.validated().is_err());
        }
    }

    #[test]
    fn errors_identify_hidden_editors_without_changing_the_draft() {
        let f = SettingsForm::from_parts(&Settings::default(), &Preferences::default(), 300);
        let mut draft = Draft::new(f, "");
        draft.form.summary_mode = SummaryMode::Ball;
        draft.carousel = "61".into();
        let (page, _, repair) = draft.validated().unwrap_err();
        assert_eq!((page, repair), (1, Repair::Carousel));
        draft.carousel = "40".into();
        draft.start = draft.end.clone();
        let (page, _, repair) = draft.validated().unwrap_err();
        assert_eq!((page, repair), (2, Repair::QuietEnd));
        draft.start = "16:47".into();
        draft.fixed = vec![Provider::Kimi];
        assert_eq!(draft.validated().unwrap_err().2, Repair::Fixed);
        draft.fixed.push(Provider::Codex);
        let saved = draft.validated().unwrap();
        assert_eq!(saved.summary_mode, SummaryMode::Ball);
        assert_eq!(saved.fixed_services, draft.fixed);
        assert_eq!(saved.carousel_seconds, 40);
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
            let mut draft = Draft::new(f.clone(), "");
            let w = (824. * scale) as usize;
            let h = (574. * scale) as usize;
            for page in 0..PAGES.len() {
                draft.page = page;
                surface.frame(w, h, scale, |ui| {
                    background(ui);
                    assert!(draft.draw(ui).is_none());
                });
                assert_eq!(draft.validated(), Ok(f.clone()));
                assert_eq!(surface.pixels[w * 10 + 10], [248, 247, 247, 255]);
                assert!(surface.pixels.contains(&[235, 99, 37, 255]));
            }
        }
    }
}
