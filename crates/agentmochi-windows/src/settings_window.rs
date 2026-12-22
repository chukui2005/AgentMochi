//! 原生设置窗口：中英文、登录自启、显示、刷新、提醒、内置角色与历史保留期。
//!
//! 控件只读写内存表单；保存请求投递回托盘消息循环，磁盘写入在后台设置线程完成。
//! 换肤由独立进程校验与应用，和常规设置表单分开。

use crate::{
    Panel,
    interact::Request,
    overlay::{Rect, create_font, normalize_dpi, primary_monitor, scale},
    tray::post_request,
    wide,
};
use agentmochi_core::{
    accounts::provider_key,
    settings::{Language, Settings, SettingsForm},
    summary::{Preferences, SummaryMode, parse_provider_name},
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{COLOR_WINDOW, DeleteObject, HFONT},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{
            BN_CLICKED, BS_OWNERDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
            ES_AUTOHSCROLL, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, GetWindowTextW,
            HWND_TOPMOST, IDC_ARROW, IsWindowVisible, LoadCursorW, RegisterClassExW, SW_HIDE,
            SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SendMessageW, SetForegroundWindow,
            SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_CLOSE, WM_COMMAND,
            WM_DESTROY, WM_SETFONT, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_TOOLWINDOW, WS_POPUP,
            WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
        },
    },
};

mod skin_menu;
pub(crate) mod style;

const CLASS_NAME: &str = "AgentMochiSettings";
const WINDOW_TITLE_ZH: &str = "AgentMochi 设置";
const WINDOW_TITLE_EN: &str = "AgentMochi Settings";
const FONT_DIP: i32 = 14;
const WIDTH_DIP: i32 = 796;
const HEIGHT_DIP: i32 = 612;
const NAV: i32 = 50;
const PAGES: [(&str, &str, &str, &str); 4] = [
    (
        "通用",
        "General",
        "选择界面语言，调整本机数据的更新与保留时间。",
        "Language, startup and local data preferences.",
    ),
    (
        "任务栏",
        "Taskbar",
        "单击额度球打开仪表盘，右键切换显示模式。",
        "Click the ball for usage. Right-click to switch modes.",
    ),
    (
        "提醒",
        "Alerts",
        "按剩余额度提醒。紧急阈值应低于警告阈值。",
        "Alerts use remaining quota. Set critical below warning.",
    ),
    (
        "精灵",
        "Sprites",
        "触发预警时，精灵在屏幕右下角短暂出现。",
        "Sprites appear briefly in the lower right on alerts.",
    ),
];

const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const SS_NOPREFIX: u32 = 0x0080;
const ES_READONLY: u32 = 0x0800;
const ES_MULTILINE: u32 = 0x0004;
const CBS_DROPDOWNLIST: u32 = 0x0003;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const CB_ADDSTRING: u32 = 0x0143;
const CB_RESETCONTENT: u32 = 0x014B;

const ID_ENGLISH: i32 = 1;
const ID_AUTOSTART: i32 = 2;
const ID_VISIBLE: i32 = 3;
const ID_SLOTS3: i32 = 4;
const ID_URGENT: i32 = 5;
const ID_TOAST: i32 = 6;
const ID_CHARACTER: i32 = 7;
const ID_QUIET_ENABLED: i32 = 9;
const ID_REFRESH_EDIT: i32 = 10;
const ID_WARNING_EDIT: i32 = 11;
const ID_EMERGENCY_EDIT: i32 = 12;
const ID_COOLDOWN_EDIT: i32 = 13;
const ID_RETENTION_EDIT: i32 = 14;
const ID_QUIET_START_EDIT: i32 = 15;
const ID_QUIET_END_EDIT: i32 = 16;
const ID_SAVE: i32 = 17;
const ID_CLOSE: i32 = 18;
const ID_REFRESH_LABEL: i32 = 19;
const ID_WARNING_LABEL: i32 = 20;
const ID_EMERGENCY_LABEL: i32 = 21;
const ID_COOLDOWN_LABEL: i32 = 22;
const ID_RETENTION_LABEL: i32 = 23;
const ID_QUIET_START_LABEL: i32 = 24;
const ID_QUIET_END_LABEL: i32 = 25;
const ID_SKIN_NOTE: i32 = 26;
const ID_MODE_NOTE: i32 = 27;
const ID_NOTICE: i32 = 28;
const ID_CAROUSEL_ALL: i32 = 29;
const ID_MODE_LABEL: i32 = 30;
const ID_MODE_COMBO: i32 = 31;
const ID_FIXED_LABEL: i32 = 32;
const ID_FIXED_EDIT: i32 = 33;
const ID_CAROUSEL_LABEL: i32 = 34;
const ID_CAROUSEL_EDIT: i32 = 35;
const ID_ACTIVE_LABEL: i32 = 36;
const ID_ACTIVE_EDIT: i32 = 37;

/// 设置窗口所有可见文案；切换语言时更新控件文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    pub title: &'static str,
    pub english: &'static str,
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
    pub mode_note: &'static str,
    pub save: &'static str,
    pub close: &'static str,
    pub invalid: &'static str,
    pub submitted: &'static str,
}

pub fn labels(language: Language) -> Labels {
    if language.is_en() {
        Labels {
            title: WINDOW_TITLE_EN,
            english: "English  ·  英文界面",
            autostart: "Start when I sign in",
            visible: "Show taskbar summary",
            slots3: "Three smart slots (off = two)",
            urgent: "Urgent services take priority",
            toast: "Windows notifications",
            character: "Show a 5-second sprite alert",
            quiet_enabled: "Enable custom quiet hours",
            refresh: "Refresh interval (seconds)",
            warning: "Warning threshold (%)",
            emergency: "Emergency threshold (%)",
            cooldown: "Same-level cooldown (minutes)",
            retention: "History retention (days)",
            quiet_start: "Quiet start (HH:MM)",
            quiet_end: "Quiet end (HH:MM)",
            mode: "Taskbar display mode",
            fixed: "Fixed services (2–4, in order)",
            carousel_all: "Rotate normal services (off = pinned only)",
            carousel_interval: "Carousel interval (3–60 s)",
            active_window: "Activity expiry (s)",
            skin_note: "Sprite skins    ·    Import skin.json or reset…",
            mode_note: "Active mode reads file timestamps only. Authorize with:\nagentmochi summary activity authorize <service> <path>",
            save: "Save",
            close: "Close",
            invalid: "Invalid settings (check thresholds, ranges and HH:MM). Nothing was saved.",
            submitted: "Save requested. Changes apply in the background.",
        }
    } else {
        Labels {
            title: WINDOW_TITLE_ZH,
            english: "English  ·  英文界面",
            autostart: "登录 Windows 时启动",
            visible: "显示任务栏摘要",
            slots3: "智能模式显示三格（关闭后显示两格）",
            urgent: "告急服务优先占位",
            toast: "Windows 通知",
            character: "预警时显示精灵动画（5 秒）",
            quiet_enabled: "启用自定义免打扰时段",
            refresh: "刷新间隔（秒）",
            warning: "警告阈值（%）",
            emergency: "紧急阈值（%）",
            cooldown: "同级提醒间隔（分钟）",
            retention: "历史保留期（天）",
            quiet_start: "免打扰开始（HH:MM）",
            quiet_end: "免打扰结束（HH:MM）",
            mode: "任务栏显示模式",
            fixed: "固定模式服务（2–4 个，按顺序）",
            carousel_all: "轮播全部正常服务（关闭后仅轮播置顶）",
            carousel_interval: "轮播间隔（3–60 秒）",
            active_window: "活跃过期窗口（秒）",
            skin_note: "精灵皮肤    ·    导入 skin.json 或恢复默认…",
            mode_note: "活跃模式仅在授权后读取文件修改时间。\nagentmochi summary activity authorize <服务> <绝对路径>",
            save: "保存",
            close: "关闭",
            invalid: "设置无效（请检查阈值倒置、范围或 HH:MM），未保存任何更改。",
            submitted: "已提交保存，更改在后台写入。",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    pub english: Rect,
    pub autostart: Rect,
    pub visible: Rect,
    pub slots3: Rect,
    pub urgent: Rect,
    pub toast: Rect,
    pub character: Rect,
    pub quiet_enabled: Rect,
    pub refresh_label: Rect,
    pub refresh_edit: Rect,
    pub warning_label: Rect,
    pub warning_edit: Rect,
    pub emergency_label: Rect,
    pub emergency_edit: Rect,
    pub cooldown_label: Rect,
    pub cooldown_edit: Rect,
    pub retention_label: Rect,
    pub retention_edit: Rect,
    pub quiet_start_label: Rect,
    pub quiet_start_edit: Rect,
    pub quiet_end_label: Rect,
    pub quiet_end_edit: Rect,
    pub mode_label: Rect,
    pub mode_combo: Rect,
    pub fixed_label: Rect,
    pub fixed_edit: Rect,
    pub carousel_all: Rect,
    pub carousel_label: Rect,
    pub carousel_edit: Rect,
    pub active_label: Rect,
    pub active_edit: Rect,
    pub skin_note: Rect,
    pub mode_note: Rect,
    pub notice: Rect,
    pub save: Rect,
    pub close: Rect,
}

pub fn layout(client_w: i32, client_h: i32, dpi: u32) -> Controls {
    let px = |v| scale(v, dpi);
    let x = px(238);
    let right = client_w - px(48);
    let y = |n| px(108 + 48 * n);
    let left = |n| Rect::new(x, y(n), right, y(n) + px(34));
    let field = |n| {
        let l = right - px(188);
        (
            Rect::new(x, y(n) + px(7), l - px(16), y(n) + px(31)),
            Rect::new(l, y(n) + px(7), right - px(8), y(n) + px(29)),
        )
    };
    let (refresh_label, refresh_edit) = field(3);
    let (retention_label, retention_edit) = field(4);
    let (warning_label, warning_edit) = field(1);
    let (emergency_label, emergency_edit) = field(2);
    let (cooldown_label, cooldown_edit) = field(3);
    let (quiet_start_label, quiet_start_edit) = field(5);
    let (quiet_end_label, quiet_end_edit) = field(6);
    let (mode_label, mut mode_combo) = field(0);
    mode_combo.bottom += px(192);
    let (fixed_label, fixed_edit) = field(3);
    let (carousel_label, carousel_edit) = field(5);
    let (active_label, active_edit) = field(6);
    let skin_note = left(5);
    let mode_note = Rect::new(px(220), px(451), client_w - px(24), px(503));
    let bottom = client_h - px(20);
    let save = Rect::new(
        client_w - px(134),
        bottom - px(36),
        client_w - px(30),
        bottom,
    );
    let close = Rect::new(save.left - px(108), save.top, save.left - px(10), bottom);
    let notice = Rect::new(
        px(220),
        save.top - px(6),
        close.left - px(10),
        bottom + px(10),
    );
    Controls {
        english: left(0),
        autostart: left(1),
        visible: left(2),
        slots3: left(1),
        urgent: left(2),
        toast: left(0),
        character: left(4),
        quiet_enabled: left(4),
        carousel_all: left(4),
        refresh_label,
        refresh_edit,
        warning_label,
        warning_edit,
        emergency_label,
        emergency_edit,
        cooldown_label,
        cooldown_edit,
        retention_label,
        retention_edit,
        quiet_start_label,
        quiet_start_edit,
        quiet_end_label,
        quiet_end_edit,
        mode_label,
        mode_combo,
        fixed_label,
        fixed_edit,
        carousel_label,
        carousel_edit,
        active_label,
        active_edit,
        skin_note,
        mode_note,
        notice,
        save,
        close,
    }
}

struct Handles {
    english: HWND,
    autostart: HWND,
    visible: HWND,
    slots3: HWND,
    urgent: HWND,
    toast: HWND,
    character: HWND,
    quiet_enabled: HWND,
    carousel_all: HWND,
    refresh_label: HWND,
    refresh_edit: HWND,
    warning_label: HWND,
    warning_edit: HWND,
    emergency_label: HWND,
    emergency_edit: HWND,
    cooldown_label: HWND,
    cooldown_edit: HWND,
    retention_label: HWND,
    retention_edit: HWND,
    quiet_start_label: HWND,
    quiet_start_edit: HWND,
    quiet_end_label: HWND,
    quiet_end_edit: HWND,
    mode_label: HWND,
    mode_combo: HWND,
    fixed_label: HWND,
    fixed_edit: HWND,
    carousel_label: HWND,
    carousel_edit: HWND,
    active_label: HWND,
    active_edit: HWND,
    skin_note: HWND,
    mode_note: HWND,
    notice: HWND,
    save: HWND,
    close: HWND,
}

impl Handles {
    fn all(&self) -> [HWND; 36] {
        [
            self.english,
            self.autostart,
            self.visible,
            self.slots3,
            self.urgent,
            self.toast,
            self.character,
            self.quiet_enabled,
            self.carousel_all,
            self.refresh_label,
            self.refresh_edit,
            self.warning_label,
            self.warning_edit,
            self.emergency_label,
            self.emergency_edit,
            self.cooldown_label,
            self.cooldown_edit,
            self.retention_label,
            self.retention_edit,
            self.quiet_start_label,
            self.quiet_start_edit,
            self.quiet_end_label,
            self.quiet_end_edit,
            self.mode_label,
            self.mode_combo,
            self.fixed_label,
            self.fixed_edit,
            self.carousel_label,
            self.carousel_edit,
            self.active_label,
            self.active_edit,
            self.skin_note,
            self.mode_note,
            self.notice,
            self.save,
            self.close,
        ]
    }
}

struct State {
    settings: Settings,
    preferences: Preferences,
    refresh_seconds: u32,
    language: Language,
    dirty: bool,
    notice: String,
}

struct Shared {
    state: RefCell<State>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    handles: Handles,
    font: HFONT,
    dpi: Cell<u32>,
    page: Cell<i32>,
    centered: Cell<bool>,
}

pub struct SettingsWindow {
    hwnd: HWND,
    shared: Rc<Shared>,
}

impl SettingsWindow {
    pub fn create(tray_hwnd: HWND, requests: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let mut dpi = normalize_dpi(unsafe { GetDpiForSystem() });
        if let Some(m) = primary_monitor() {
            dpi = dpi
                .min(((m.work.height() - 12) * 96 / HEIGHT_DIP).max(60) as u32)
                .min(((m.work.width() - 12) * 96 / WIDTH_DIP).max(60) as u32);
        }
        let class_name = wide(CLASS_NAME);
        let title = wide(WINDOW_TITLE_ZH);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: null_mut(),
            hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
            hbrBackground: (COLOR_WINDOW + 1) as usize as *mut c_void,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP
                    | WS_CAPTION
                    | WS_SYSMENU
                    | windows_sys::Win32::UI::WindowsAndMessaging::WS_CLIPCHILDREN,
                0,
                0,
                scale(WIDTH_DIP, dpi),
                scale(HEIGHT_DIP, dpi),
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        style::light_title(hwnd);
        let labels = labels(Language::ZhCn);
        let mut client: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        let controls = layout(client.right.max(1), client.bottom.max(1), dpi);
        let mut handles: Vec<HWND> = Vec::with_capacity(28);
        let mut make =
            |class: &str, text: &str, id: i32, style: u32, rect: Rect, ex_style: u32| -> HWND {
                let class_w = wide(class);
                let text_w = wide(text);
                let handle = unsafe {
                    CreateWindowExW(
                        ex_style,
                        class_w.as_ptr(),
                        text_w.as_ptr(),
                        style,
                        rect.left,
                        rect.top,
                        rect.width().max(1),
                        rect.height().max(1),
                        hwnd,
                        id as usize as *mut c_void,
                        module,
                        null_mut(),
                    )
                };
                handles.push(handle);
                handle
            };
        let check = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX;
        let edit = WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32;
        let label = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
        let button = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32;
        let _ = make(
            "BUTTON",
            labels.english,
            ID_ENGLISH,
            check,
            controls.english,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.autostart,
            ID_AUTOSTART,
            check,
            controls.autostart,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.visible,
            ID_VISIBLE,
            check,
            controls.visible,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.slots3,
            ID_SLOTS3,
            check,
            controls.slots3,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.urgent,
            ID_URGENT,
            check,
            controls.urgent,
            0,
        );
        let _ = make("BUTTON", labels.toast, ID_TOAST, check, controls.toast, 0);
        let _ = make(
            "BUTTON",
            labels.character,
            ID_CHARACTER,
            check,
            controls.character,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.quiet_enabled,
            ID_QUIET_ENABLED,
            check,
            controls.quiet_enabled,
            0,
        );
        let _ = make(
            "BUTTON",
            labels.carousel_all,
            ID_CAROUSEL_ALL,
            check,
            controls.carousel_all,
            0,
        );
        let _ = make(
            "STATIC",
            labels.refresh,
            ID_REFRESH_LABEL,
            label,
            controls.refresh_label,
            0,
        );
        let _ = make(
            "EDIT",
            "180",
            ID_REFRESH_EDIT,
            edit,
            controls.refresh_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.warning,
            ID_WARNING_LABEL,
            label,
            controls.warning_label,
            0,
        );
        let _ = make(
            "EDIT",
            "20",
            ID_WARNING_EDIT,
            edit,
            controls.warning_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.emergency,
            ID_EMERGENCY_LABEL,
            label,
            controls.emergency_label,
            0,
        );
        let _ = make(
            "EDIT",
            "5",
            ID_EMERGENCY_EDIT,
            edit,
            controls.emergency_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.cooldown,
            ID_COOLDOWN_LABEL,
            label,
            controls.cooldown_label,
            0,
        );
        let _ = make(
            "EDIT",
            "30",
            ID_COOLDOWN_EDIT,
            edit,
            controls.cooldown_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.retention,
            ID_RETENTION_LABEL,
            label,
            controls.retention_label,
            0,
        );
        let _ = make(
            "EDIT",
            "30",
            ID_RETENTION_EDIT,
            edit,
            controls.retention_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.quiet_start,
            ID_QUIET_START_LABEL,
            label,
            controls.quiet_start_label,
            0,
        );
        let _ = make(
            "EDIT",
            "22:00",
            ID_QUIET_START_EDIT,
            edit,
            controls.quiet_start_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.quiet_end,
            ID_QUIET_END_LABEL,
            label,
            controls.quiet_end_label,
            0,
        );
        let _ = make(
            "EDIT",
            "07:00",
            ID_QUIET_END_EDIT,
            edit,
            controls.quiet_end_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.mode,
            ID_MODE_LABEL,
            label,
            controls.mode_label,
            0,
        );
        let _ = make(
            "COMBOBOX",
            "",
            ID_MODE_COMBO,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST,
            controls.mode_combo,
            0,
        );
        let _ = make(
            "STATIC",
            labels.fixed,
            ID_FIXED_LABEL,
            label,
            controls.fixed_label,
            0,
        );
        let _ = make("EDIT", "", ID_FIXED_EDIT, edit, controls.fixed_edit, 0);
        let _ = make(
            "STATIC",
            labels.carousel_interval,
            ID_CAROUSEL_LABEL,
            label,
            controls.carousel_label,
            0,
        );
        let _ = make(
            "EDIT",
            "10",
            ID_CAROUSEL_EDIT,
            edit,
            controls.carousel_edit,
            0,
        );
        let _ = make(
            "STATIC",
            labels.active_window,
            ID_ACTIVE_LABEL,
            label,
            controls.active_label,
            0,
        );
        let _ = make("EDIT", "180", ID_ACTIVE_EDIT, edit, controls.active_edit, 0);
        let _ = make(
            "BUTTON",
            labels.skin_note,
            ID_SKIN_NOTE,
            button,
            controls.skin_note,
            0,
        );
        let _ = make(
            "STATIC",
            labels.mode_note,
            ID_MODE_NOTE,
            label,
            controls.mode_note,
            0,
        );
        let notice_style = WS_CHILD | WS_VISIBLE | ES_MULTILINE | ES_READONLY;
        let _ = make("EDIT", "", ID_NOTICE, notice_style, controls.notice, 0);
        let _ = make("BUTTON", labels.save, ID_SAVE, button, controls.save, 0);
        let _ = make("BUTTON", labels.close, ID_CLOSE, button, controls.close, 0);
        for n in 0..4 {
            let y = scale(100 + n * 50, dpi);
            make(
                "BUTTON",
                "",
                NAV + n,
                button,
                Rect::new(scale(14, dpi), y, scale(176, dpi), y + scale(42, dpi)),
                0,
            );
        }
        if handles.len() != 40 || handles.iter().any(|handle| handle.is_null()) {
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        for &control in &handles[..9] {
            style::switch(control, dpi);
        }
        let handles = Handles {
            english: handles[0],
            autostart: handles[1],
            visible: handles[2],
            slots3: handles[3],
            urgent: handles[4],
            toast: handles[5],
            character: handles[6],
            quiet_enabled: handles[7],
            carousel_all: handles[8],
            refresh_label: handles[9],
            refresh_edit: handles[10],
            warning_label: handles[11],
            warning_edit: handles[12],
            emergency_label: handles[13],
            emergency_edit: handles[14],
            cooldown_label: handles[15],
            cooldown_edit: handles[16],
            retention_label: handles[17],
            retention_edit: handles[18],
            quiet_start_label: handles[19],
            quiet_start_edit: handles[20],
            quiet_end_label: handles[21],
            quiet_end_edit: handles[22],
            mode_label: handles[23],
            mode_combo: handles[24],
            fixed_label: handles[25],
            fixed_edit: handles[26],
            carousel_label: handles[27],
            carousel_edit: handles[28],
            active_label: handles[29],
            active_edit: handles[30],
            skin_note: handles[31],
            mode_note: handles[32],
            notice: handles[33],
            save: handles[34],
            close: handles[35],
        };
        style::switch(handles.mode_combo, dpi);
        let font = unsafe { create_font(scale(FONT_DIP, dpi), 400) };
        if !font.is_null() {
            for control in handles.all() {
                unsafe { SendMessageW(control, WM_SETFONT, font as usize, 1) };
            }
        }
        let shared = Rc::new(Shared {
            state: RefCell::new(State {
                settings: Settings::default(),
                preferences: Preferences::default(),
                refresh_seconds: 180,
                language: Language::ZhCn,
                dirty: false,
                notice: String::new(),
            }),
            tray_hwnd,
            requests,
            handles,
            font,
            dpi: Cell::new(dpi),
            page: Cell::new(0),
            centered: Cell::new(false),
        });
        let window = Rc::new(Self {
            hwnd,
            shared: Rc::clone(&shared),
        });
        unsafe {
            let raw = Rc::into_raw(shared);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        }
        Some(window)
    }

    pub fn show(
        &self,
        settings: &Settings,
        preferences: &Preferences,
        refresh_seconds: u32,
        notice: &str,
    ) {
        {
            let mut state = self.shared.state.borrow_mut();
            state.settings = settings.clone();
            state.preferences = preferences.clone();
            state.refresh_seconds = refresh_seconds;
            state.language = settings.language;
            state.dirty = false;
            state.notice = notice.to_owned();
        }
        style::select_page(self.hwnd, &self.shared, 0);
        apply_labels(self.hwnd, &self.shared);
        populate(self.hwnd, &self.shared);
        if !self.shared.centered.replace(true) {
            let dpi = self.shared.dpi.get();
            let size = (scale(WIDTH_DIP, dpi), scale(HEIGHT_DIP, dpi));
            let (x, y) = primary_monitor()
                .map(|info| {
                    (
                        info.work.left + ((info.work.width() - size.0) / 2).max(0),
                        info.work.top + ((info.work.height() - size.1) / 2).max(0),
                    )
                })
                .unwrap_or((0, 0));
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    size.0,
                    size.1,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
        }
    }

    /// 后台保存结果与设置变化后更新提示和语言；不覆盖正在编辑的字段。
    pub fn update(&self, panel: &Panel, settings: &Settings) {
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            return;
        }
        let (language_changed, notice) = {
            let mut state = self.shared.state.borrow_mut();
            let changed = state.language != settings.language && !state.dirty;
            if changed {
                state.language = settings.language;
            }
            state.notice = panel.notice.clone();
            (changed, panel.notice.clone())
        };
        if language_changed {
            apply_labels(self.hwnd, &self.shared);
        }
        set_text(self.shared.handles.notice, &notice);
    }

    pub fn set_notice(&self, notice: Option<String>) {
        let text = notice.unwrap_or_default();
        self.shared.state.borrow_mut().notice = text.clone();
        set_text(self.shared.handles.notice, &text);
    }

    pub fn destroy(&self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    unsafe { SetWindowTextW(hwnd, text.as_ptr()) };
}

fn get_text(hwnd: HWND) -> String {
    let mut buffer = vec![0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..len as usize])
        .trim()
        .to_owned()
}

fn checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED }
}

fn set_checked(hwnd: HWND, on: bool) {
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, if on { BST_CHECKED } else { 0 }, 0);
    }
}

fn apply_labels(hwnd: HWND, shared: &Shared) {
    let (language, preferences_mode) = {
        let state = shared.state.borrow();
        (state.language, state.preferences.mode)
    };
    for (i, (zh, en, _, _)) in PAGES.iter().enumerate() {
        set_text(
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetDlgItem(hwnd, NAV + i as i32)
            },
            if language.is_en() { en } else { zh },
        );
    }
    let text = labels(language);
    let handles = &shared.handles;
    for (control, value) in [
        (handles.english, text.english),
        (handles.autostart, text.autostart),
        (handles.visible, text.visible),
        (handles.slots3, text.slots3),
        (handles.urgent, text.urgent),
        (handles.toast, text.toast),
        (handles.character, text.character),
        (handles.quiet_enabled, text.quiet_enabled),
        (handles.refresh_label, text.refresh),
        (handles.warning_label, text.warning),
        (handles.emergency_label, text.emergency),
        (handles.cooldown_label, text.cooldown),
        (handles.retention_label, text.retention),
        (handles.quiet_start_label, text.quiet_start),
        (handles.quiet_end_label, text.quiet_end),
        (handles.mode_label, text.mode),
        (handles.fixed_label, text.fixed),
        (handles.carousel_all, text.carousel_all),
        (handles.carousel_label, text.carousel_interval),
        (handles.active_label, text.active_window),
        (handles.skin_note, text.skin_note),
        (handles.mode_note, text.mode_note),
        (handles.save, text.save),
        (handles.close, text.close),
    ] {
        set_text(control, value);
    }
    let previous = unsafe { SendMessageW(handles.mode_combo, CB_GETCURSEL, 0, 0) } as isize;
    unsafe {
        SendMessageW(handles.mode_combo, CB_RESETCONTENT, 0, 0);
        for mode in SummaryMode::ALL {
            let item = wide(mode_label(language, mode));
            SendMessageW(handles.mode_combo, CB_ADDSTRING, 0, item.as_ptr() as isize);
        }
    }
    let selected = if previous >= 0 && (previous as usize) < SummaryMode::ALL.len() {
        previous as usize
    } else {
        mode_index(preferences_mode)
    };
    unsafe {
        SendMessageW(handles.mode_combo, CB_SETCURSEL, selected, 0);
    }
    let title = wide(text.title);
    unsafe {
        SetWindowTextW(hwnd, title.as_ptr());
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 1);
    };
}

fn mode_index(mode: SummaryMode) -> usize {
    SummaryMode::ALL
        .iter()
        .position(|candidate| *candidate == mode)
        .unwrap_or(0)
}

fn mode_label(language: Language, mode: SummaryMode) -> &'static str {
    match (language.is_en(), mode) {
        (false, SummaryMode::Ball) => "额度球",
        (true, SummaryMode::Ball) => "Quota ball",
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

fn parse_fixed_services(raw: &str) -> Option<Vec<agentmochi_core::model::Provider>> {
    let mut fixed = Vec::new();
    for token in raw
        .split(|c: char| c.is_whitespace() || c == ',' || c == '，')
        .filter(|token| !token.is_empty())
    {
        let provider = parse_provider_name(token)?;
        if fixed.contains(&provider) {
            return None;
        }
        fixed.push(provider);
    }
    if !fixed.is_empty()
        && !(agentmochi_core::summary::MIN_FIXED_SERVICES
            ..=agentmochi_core::summary::MAX_FIXED_SERVICES)
            .contains(&fixed.len())
    {
        return None;
    }
    Some(fixed)
}

fn populate(hwnd: HWND, shared: &Shared) {
    let state = shared.state.borrow();
    let handles = &shared.handles;
    set_checked(handles.english, state.language == Language::EnUs);
    set_checked(handles.autostart, state.settings.autostart);
    set_checked(handles.visible, state.preferences.visible);
    set_checked(handles.slots3, state.preferences.slots == 3);
    set_checked(handles.urgent, state.preferences.urgent_first);
    set_checked(handles.toast, state.settings.alerts.toast_enabled);
    set_checked(handles.character, state.settings.alerts.character_enabled);
    set_checked(
        handles.quiet_enabled,
        state.settings.alerts.quiet_hours.enabled,
    );
    set_checked(handles.carousel_all, state.preferences.carousel_all);
    unsafe {
        SendMessageW(
            handles.mode_combo,
            CB_SETCURSEL,
            mode_index(state.preferences.mode),
            0,
        );
    }
    let fixed_text = state
        .preferences
        .fixed
        .iter()
        .map(|provider| provider_key(*provider))
        .collect::<Vec<_>>()
        .join(" ");
    set_text(handles.fixed_edit, &fixed_text);
    set_text(
        handles.carousel_edit,
        &state.preferences.carousel_seconds.to_string(),
    );
    set_text(
        handles.active_edit,
        &state.preferences.active_window_seconds.to_string(),
    );
    set_text(handles.refresh_edit, &state.refresh_seconds.to_string());
    set_text(
        handles.warning_edit,
        &state.settings.alerts.warning_percent.to_string(),
    );
    set_text(
        handles.emergency_edit,
        &state.settings.alerts.emergency_percent.to_string(),
    );
    set_text(
        handles.cooldown_edit,
        &state.settings.alerts.cooldown_minutes.to_string(),
    );
    set_text(
        handles.retention_edit,
        &state.settings.history_retention_days.to_string(),
    );
    set_text(
        handles.quiet_start_edit,
        &minutes_text(state.settings.alerts.quiet_hours.start_minute),
    );
    set_text(
        handles.quiet_end_edit,
        &minutes_text(state.settings.alerts.quiet_hours.end_minute),
    );
    set_text(handles.notice, &state.notice);
    let _ = hwnd;
}

fn handle_save(shared: &Shared) {
    let language = shared.state.borrow().language;
    let text = labels(language);
    let handles = &shared.handles;
    let (current_settings, current_prefs, current_refresh) = {
        let state = shared.state.borrow();
        (
            state.settings.clone(),
            state.preferences.clone(),
            state.refresh_seconds,
        )
    };
    let mut form = SettingsForm::from_parts(&current_settings, &current_prefs, current_refresh);
    form.language = if checked(handles.english) {
        Language::EnUs
    } else {
        Language::ZhCn
    };
    form.autostart = checked(handles.autostart);
    form.summary_visible = checked(handles.visible);
    form.summary_slots = if checked(handles.slots3) { 3 } else { 2 };
    form.urgent_first = checked(handles.urgent);
    let mode_selection = unsafe { SendMessageW(handles.mode_combo, CB_GETCURSEL, 0, 0) } as isize;
    let Some(mode) = (mode_selection >= 0)
        .then(|| SummaryMode::ALL.get(mode_selection as usize).copied())
        .flatten()
    else {
        set_text(handles.notice, text.invalid);
        return;
    };
    form.summary_mode = mode;
    form.carousel_all = checked(handles.carousel_all);
    let Some(fixed_services) = parse_fixed_services(&get_text(handles.fixed_edit)) else {
        set_text(handles.notice, text.invalid);
        return;
    };
    form.fixed_services = fixed_services;
    form.toast_enabled = checked(handles.toast);
    form.character_enabled = checked(handles.character);
    form.quiet_hours_enabled = checked(handles.quiet_enabled);
    let Some(refresh) = get_text(handles.refresh_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(warning) = get_text(handles.warning_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(emergency) = get_text(handles.emergency_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(cooldown) = get_text(handles.cooldown_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(retention) = get_text(handles.retention_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(quiet_start) = parse_minutes(&get_text(handles.quiet_start_edit)) else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(quiet_end) = parse_minutes(&get_text(handles.quiet_end_edit)) else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(carousel_seconds) = get_text(handles.carousel_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    let Some(active_window_seconds) = get_text(handles.active_edit).parse::<u32>().ok() else {
        set_text(handles.notice, text.invalid);
        return;
    };
    form.refresh_seconds = refresh;
    form.warning_percent = warning;
    form.emergency_percent = emergency;
    form.cooldown_minutes = cooldown;
    form.history_retention_days = retention;
    form.quiet_start_minute = quiet_start;
    form.quiet_end_minute = quiet_end;
    form.carousel_seconds = carousel_seconds;
    form.active_window_seconds = active_window_seconds;
    if !form.validate() {
        set_text(handles.notice, text.invalid);
        return;
    }
    {
        let mut state = shared.state.borrow_mut();
        state.dirty = false;
        state.notice = text.submitted.to_owned();
    }
    set_text(handles.notice, text.submitted);
    post_request(
        shared.tray_hwnd,
        &shared.requests,
        Request::SaveSettings(Box::new(form)),
    );
}

fn handle_dirty(shared: &Shared, id: i32) {
    let mut state = shared.state.borrow_mut();
    state.dirty = true;
    if id == ID_ENGLISH {
        state.language = if checked(shared.handles.english) {
            Language::EnUs
        } else {
            Language::ZhCn
        };
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared };
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    unsafe { Rc::increment_strong_count(ptr) };
    let shared = unsafe { Rc::from_raw(ptr) };
    if let Some(result) = style::paint(hwnd, msg, wparam, lparam, &shared) {
        return result;
    }
    match msg {
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                match id {
                    NAV..=53 => style::select_page(hwnd, &shared, id - NAV),
                    ID_SKIN_NOTE => {
                        let en = shared.state.borrow().language == Language::EnUs;
                        skin_menu::show(hwnd, en);
                    }
                    ID_SAVE => handle_save(&shared),
                    ID_CLOSE => {
                        unsafe { ShowWindow(hwnd, SW_HIDE) };
                    }
                    ID_ENGLISH => {
                        handle_dirty(&shared, id);
                        apply_labels(hwnd, &shared);
                    }
                    _ => handle_dirty(&shared, id),
                }
            }
            0
        }
        WM_CLOSE => {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            0
        }
        WM_DESTROY => {
            let font = shared.font;
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
            let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared };
            if !raw.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Rc::from_raw(raw));
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens a real Windows settings window without modifying user settings"]
    fn desktop_settings_smoke() {
        let queue = Rc::new(RefCell::new(Vec::new()));
        let window = SettingsWindow::create(null_mut(), queue.clone()).unwrap();
        window.show(&Settings::default(), &Preferences::default(), 300, "");
        let h = &window.shared.handles;
        for (page, control) in [
            (0, h.refresh_edit),
            (1, h.mode_combo),
            (2, h.quiet_start_edit),
            (3, h.skin_note),
        ] {
            unsafe {
                SendMessageW(window.hwnd, WM_COMMAND, (NAV + page) as usize, 0);
                assert_ne!(IsWindowVisible(control), 0);
                assert_eq!(IsWindowVisible(h.english) != 0, page == 0);
            }
        }
        assert_eq!(get_text(h.refresh_edit), "300");
        set_checked(h.english, true);
        unsafe {
            SendMessageW(window.hwnd, WM_COMMAND, ID_ENGLISH as usize, 0);
        }
        assert_eq!(get_text(h.save), labels(Language::EnUs).save);
        set_text(h.warning_edit, "0");
        handle_save(&window.shared);
        assert!(queue.borrow().is_empty());
        set_text(h.warning_edit, "40");
        set_text(h.emergency_edit, "10");
        set_text(h.retention_edit, "30");
        for mode in SummaryMode::ALL {
            let index = mode_index(mode);
            assert_eq!(
                unsafe { SendMessageW(h.mode_combo, CB_SETCURSEL, index, 0) },
                index as isize
            );
        }
        unsafe {
            SendMessageW(
                h.mode_combo,
                CB_SETCURSEL,
                mode_index(SummaryMode::Carousel),
                0,
            );
        }
        set_text(h.active_edit, "240");
        set_text(h.carousel_edit, "2");
        handle_save(&window.shared);
        assert!(queue.borrow().is_empty());
        set_text(h.carousel_edit, "3");
        handle_save(&window.shared);
        assert!(
            matches!(queue.borrow().as_slice(),[Request::SaveSettings(form)] if form.language==Language::EnUs && form.warning_percent==40 && form.history_retention_days==30 && form.summary_mode==SummaryMode::Carousel && form.carousel_seconds==3 && form.active_window_seconds==240)
        );
        window.destroy();
    }
    #[test]
    fn layout_keeps_all_controls_inside_client_at_common_dpis() {
        for dpi in [96, 120, 144, 168] {
            let w = scale(WIDTH_DIP, dpi);
            let h = scale(HEIGHT_DIP, dpi);
            let c = layout(w, h, dpi);
            let client = Rect::new(0, 0, w, h);
            for rect in [
                c.english,
                c.autostart,
                c.visible,
                c.slots3,
                c.urgent,
                c.toast,
                c.character,
                c.quiet_enabled,
                c.carousel_all,
                c.refresh_label,
                c.refresh_edit,
                c.warning_label,
                c.warning_edit,
                c.emergency_label,
                c.emergency_edit,
                c.cooldown_label,
                c.cooldown_edit,
                c.retention_label,
                c.retention_edit,
                c.quiet_start_label,
                c.quiet_start_edit,
                c.quiet_end_label,
                c.quiet_end_edit,
                c.mode_label,
                c.mode_combo,
                c.fixed_label,
                c.fixed_edit,
                c.carousel_label,
                c.carousel_edit,
                c.active_label,
                c.active_edit,
                c.skin_note,
                c.mode_note,
                c.notice,
                c.save,
                c.close,
            ] {
                assert!(client.contains(rect), "dpi {dpi}: {rect:?}");
                assert!(!rect.is_empty(), "dpi {dpi}: {rect:?}");
            }
            assert!(c.close.right <= c.save.left);
            assert!(c.skin_note.bottom <= c.mode_note.top);
            assert!(c.mode_note.bottom <= c.notice.top);
            assert!(c.notice.right <= c.close.left);
        }
    }

    #[test]
    fn labels_offer_skin_import_in_both_languages() {
        let zh = labels(Language::ZhCn);
        let en = labels(Language::EnUs);
        assert_ne!(zh.title, en.title);
        assert!(zh.skin_note.contains("精灵"));
        assert!(zh.skin_note.contains("skin.json"));
        assert!(en.skin_note.contains("Sprite"));
        assert!(en.skin_note.contains("skin.json"));

        assert!(zh.mode_note.contains("activity authorize"));

        assert!(en.mode_note.contains("activity authorize"));
        for mode in SummaryMode::ALL {
            assert!(!mode_label(Language::ZhCn, mode).is_empty());
            assert!(!mode_label(Language::EnUs, mode).is_empty());
            assert_ne!(
                mode_label(Language::ZhCn, mode),
                mode_label(Language::EnUs, mode)
            );
        }
        assert_eq!(mode_label(Language::ZhCn, SummaryMode::DotMatrix), "点阵");
        assert_eq!(
            mode_label(Language::EnUs, SummaryMode::Carousel),
            "Carousel"
        );
        assert_eq!(parse_minutes("22:00"), Some(1320));
        assert_eq!(parse_minutes("7:5"), Some(425));
        assert_eq!(parse_minutes("24:00"), None);
        assert_eq!(minutes_text(1320), "22:00");
        assert_eq!(
            parse_fixed_services("deepseek, kimi glm openrouter"),
            Some(vec![
                agentmochi_core::model::Provider::Deepseek,
                agentmochi_core::model::Provider::Kimi,
                agentmochi_core::model::Provider::Glm,
                agentmochi_core::model::Provider::Openrouter,
            ])
        );
        assert_eq!(parse_fixed_services(""), Some(Vec::new()));
        assert_eq!(parse_fixed_services("deepseek"), None);
        assert_eq!(parse_fixed_services("deepseek deepseek"), None);
        assert_eq!(parse_fixed_services("unknown kimi"), None);
    }
}
