//! 明细工具窗：可关闭的无任务栏按钮窗口，只读面板内存快照。
//!
//! 列表列出当前视图的全部候选账号（别名与 ID），正文只显示所选账号的固定标签行；
//! 刷新按钮在确认框（默认“否”）后派发所选账号的原始对象，不使用实时列表下标。
//! 列表元素不变时不重建，避免每秒倒计时刷新把滚动位置重置回顶部。
//! 布局与文本都是纯函数，可离线测试；窗口过程不持有 `RefCell` 借用再调用 Win32。

use crate::{
    Detail, Panel,
    interact::{self, Request, View},
    overlay::{self, Rect, create_font, normalize_dpi, primary_monitor, scale},
    tray::post_request,
    wide,
};
use agentmochi_core::{
    settings::{Language, localized},
    summary::Summary,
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
    Graphics::Gdi::{COLOR_BTNFACE, HFONT},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{EM_GETFIRSTVISIBLELINE, EM_LINESCROLL, EM_SETSEL},
        HiDpi::{GetDpiForSystem, GetDpiForWindow},
        WindowsAndMessaging::{
            BN_CLICKED, BS_OWNERDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
            ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA, GetClientRect,
            GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, IsWindowVisible, LB_ADDSTRING,
            LB_GETCURSEL, LB_GETITEMDATA, LB_RESETCONTENT, LB_SETCURSEL, LB_SETITEMDATA,
            LBN_SELCHANGE, LBS_NOTIFY, LoadCursorW, MoveWindow, RegisterClassExW, SW_HIDE,
            SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SendMessageW, SetForegroundWindow,
            SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_CLOSE, WM_COMMAND,
            WM_DESTROY, WM_SETFONT, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_TOOLWINDOW, WS_POPUP,
            WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiDetails";
const WINDOW_TITLE: &str = "AgentMochi 明细";
const FONT_DIP: i32 = 13;

// 控件编号，与 WM_COMMAND 的 wParam 低字一一对应。
const ID_LIST: i32 = 1;
const ID_BODY: i32 = 2;
const ID_REFRESH: i32 = 3;
const ID_SAME_PROVIDER: i32 = 4;
const ID_OVERVIEW: i32 = 5;
const ID_CLOSE: i32 = 6;
const ID_SWITCH: i32 = 7;

const REFRESH_LABEL: &str = "刷新所选账号";
const SAME_PROVIDER_LABEL: &str = "同服务账号";
const SWITCH_LABEL: &str = "切换查看账号";
const OVERVIEW_LABEL: &str = "总览";
const CLOSE_LABEL: &str = "关闭";

// 尺寸以 96 DPI 逻辑像素给出，布局时按实际 DPI 缩放。
const WIDTH_DIP: i32 = 738;
const HEIGHT_DIP: i32 = 526;
const PAD_DIP: i32 = 32;
const GAP_DIP: i32 = 8;
const BUTTON_HEIGHT_DIP: i32 = 36;
const BUTTON_WIDTH_DIP: i32 = 122;
const LIST_HEIGHT_DIP: i32 = 72;

/// 明细窗控件位置（客户区坐标）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    pub list: Rect,
    pub body: Rect,
    pub refresh: Rect,
    pub same_provider: Rect,
    pub switch: Rect,
    pub overview: Rect,
    pub close: Rect,
}

/// 纯函数：按客户区尺寸与 DPI 排布列表、正文和按钮。
pub fn layout(client_w: i32, client_h: i32, dpi: u32) -> Controls {
    let pad = scale(PAD_DIP, dpi);
    let gap = scale(GAP_DIP, dpi);
    let button_h = scale(BUTTON_HEIGHT_DIP, dpi);
    let button_w = scale(BUTTON_WIDTH_DIP, dpi);
    let right = (client_w - pad).max(pad + 1);
    let buttons_top = (client_h - pad - button_h).max(pad);
    let list_top = pad + scale(40, dpi);
    let room = (buttons_top - gap - list_top).max(2);
    let list_h = scale(LIST_HEIGHT_DIP, dpi).min((room / 2).max(1));
    let list = Rect::new(pad, list_top, right, list_top + list_h);
    let body_top = list.bottom + gap * 5;
    let body = Rect::new(
        pad,
        body_top,
        right,
        (buttons_top - gap * 3).max(body_top + 1),
    );
    let refresh = Rect::new(pad, buttons_top, pad + button_w, buttons_top + button_h);
    let same_provider = Rect::new(
        refresh.right + gap,
        buttons_top,
        refresh.right + gap + button_w,
        buttons_top + button_h,
    );
    let switch = Rect::new(
        same_provider.right + gap,
        buttons_top,
        same_provider.right + gap + button_w,
        buttons_top + button_h,
    );
    let overview = Rect::new(
        switch.right + gap,
        buttons_top,
        switch.right + gap + button_w,
        buttons_top + button_h,
    );
    let close_left = (client_w - pad - button_w).max(pad);
    let close = Rect::new(
        close_left,
        buttons_top,
        (close_left + button_w).min(right),
        buttons_top + button_h,
    );
    Controls {
        list,
        body,
        refresh,
        same_provider,
        switch,
        overview,
        close,
    }
}

/// 纯函数：把窗口尺寸居中到屏幕工作区，放不下时贴左上角而不是移出屏幕。
pub fn center_in(screen: Rect, size: (i32, i32)) -> (i32, i32) {
    let (width, height) = size;
    let x = screen.left + ((screen.width() - width) / 2).max(0);
    let y = screen.top + ((screen.height() - height) / 2).max(0);
    (x, y)
}

struct Shared {
    state: RefCell<DetailsState>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    list: HWND,
    body: HWND,
    refresh: HWND,
    same_provider: HWND,
    switch: HWND,
    overview: HWND,
    close: HWND,
    font: HFONT,
    centered: Cell<bool>,
}

struct DetailsState {
    panel: Panel,
    summary: Summary,
    view: View,
    /// 选中的账号 ID；面板更新后按 ID 重新定位，不用行号。
    selected: Option<u64>,
    local_notice: Option<String>,
    dpi: u32,
    /// 列表里当前的账号 ID 与条目文本，未变化时不重建列表。
    listed_ids: Vec<u64>,
    listed_labels: Vec<String>,
    title: String,
    body: String,
    /// 正文当前展示的账号；切换账号时把滚动位置回到顶部。
    body_account: Option<u64>,
    button_language: Language,
}

/// 明细窗；由托盘运行时按需创建并在退出时销毁。
pub struct Details {
    hwnd: HWND,
    shared: Rc<Shared>,
}

impl Details {
    /// 创建隐藏的明细窗；失败时返回 `None`，托盘菜单仍可工作。
    pub fn create(tray_hwnd: HWND, requests: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let dpi = normalize_dpi(unsafe { GetDpiForSystem() });
        let class_name = wide(CLASS_NAME);
        let window_name = wide(WINDOW_TITLE);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: null_mut(),
            hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
            // 系统对话框底色（COLOR_BTNFACE + 1），避免子控件周围出现未绘制黑块。
            hbrBackground: (COLOR_BTNFACE + 1) as usize as *mut c_void,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name.as_ptr(),
                window_name.as_ptr(),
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
        let list = child(hwnd, "LISTBOX", "", ID_LIST, listbox_style(), 0);
        crate::settings_window::style::light_title(hwnd);
        let body = child(hwnd, "EDIT", "", ID_BODY, body_style(), 0);
        let refresh = child(hwnd, "BUTTON", REFRESH_LABEL, ID_REFRESH, button_style(), 0);
        let same_provider = child(
            hwnd,
            "BUTTON",
            SAME_PROVIDER_LABEL,
            ID_SAME_PROVIDER,
            button_style(),
            0,
        );
        let switch = child(hwnd, "BUTTON", SWITCH_LABEL, ID_SWITCH, button_style(), 0);
        let overview = child(
            hwnd,
            "BUTTON",
            OVERVIEW_LABEL,
            ID_OVERVIEW,
            button_style(),
            0,
        );
        let close = child(hwnd, "BUTTON", CLOSE_LABEL, ID_CLOSE, button_style(), 0);
        if list.is_null()
            || body.is_null()
            || refresh.is_null()
            || same_provider.is_null()
            || switch.is_null()
            || overview.is_null()
            || close.is_null()
        {
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        // 按 DPI 创建界面字体，退出销毁窗口时释放。
        unsafe {
            SendMessageW(
                list,
                windows_sys::Win32::UI::WindowsAndMessaging::LB_SETITEMHEIGHT,
                0,
                scale(36, dpi) as isize,
            );
        }
        let font = unsafe { create_font(scale(FONT_DIP, dpi), 400) };
        if !font.is_null() {
            for control in [list, body, refresh, same_provider, switch, overview, close] {
                unsafe { SendMessageW(control, WM_SETFONT, font as usize, 1) };
            }
        }
        let shared = Rc::new(Shared {
            state: RefCell::new(DetailsState {
                panel: Panel::default(),
                summary: Summary::default(),
                view: View::All,
                selected: None,
                local_notice: None,
                dpi,
                listed_ids: Vec::new(),
                listed_labels: Vec::new(),
                title: String::new(),
                body: String::new(),
                body_account: None,
                button_language: Language::ZhCn,
            }),
            tray_hwnd,
            requests,
            list,
            body,
            refresh,
            same_provider,
            switch,
            overview,
            close,
            font,
            centered: Cell::new(false),
        });
        let details = Rc::new(Self {
            hwnd,
            shared: Rc::clone(&shared),
        });
        unsafe {
            // 窗口自己持有一份强引用：确认框重入期间即使托盘销毁明细窗也不会悬空。
            let raw = Rc::into_raw(shared);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        }
        Some(details)
    }

    /// 打开并显示指定视图；`hint` 是本次打开的提示文案。
    pub fn show(&self, view: View, hint: Option<&str>, panel: &Panel, summary: &Summary) {
        {
            let mut state = self.shared.state.borrow_mut();
            state.panel = panel.clone();
            state.summary = summary.clone();
            state.view = view;
            state.local_notice = hint.map(str::to_owned);
            state.dpi = normalize_dpi(unsafe { GetDpiForWindow(self.hwnd) });
        }
        // 首次显示时居中到主屏工作区，之后保持用户拖动后的位置。
        if !self.shared.centered.replace(true) {
            let dpi = self.shared.state.borrow().dpi;
            let size = (scale(WIDTH_DIP, dpi), scale(HEIGHT_DIP, dpi));
            let screen = primary_monitor().map(|info| info.work);
            let (x, y) = match screen {
                Some(work) => center_in(work, size),
                None => (0, 0),
            };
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
        apply_layout(self.hwnd, &self.shared);
        sync(self.hwnd, &self.shared);
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
        }
    }

    /// 面板更新后刷新文本；列表条目未变化时不重建，账号消失时选中项回到第一项。
    pub fn update(&self, panel: &Panel, summary: &Summary) {
        {
            let mut state = self.shared.state.borrow_mut();
            if state.panel == *panel && state.summary == *summary {
                return;
            }
            state.panel = panel.clone();
            state.summary = summary.clone();
        }
        // 关闭隐藏后不再逐秒更新控件；重新打开时由 show 统一同步。
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            return;
        }
        sync(self.hwnd, &self.shared);
    }

    /// 派发失败等本地反馈；`None` 表示回到面板自带的 notice。
    pub fn set_notice(&self, notice: Option<String>) {
        {
            let mut state = self.shared.state.borrow_mut();
            state.local_notice = notice;
        }
        refresh_body(&self.shared);
    }

    pub fn destroy(&self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

fn listbox_style() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT, LBS_OWNERDRAWFIXED,
    };
    WS_CHILD
        | WS_VISIBLE
        | WS_VSCROLL
        | WS_TABSTOP
        | ((LBS_NOTIFY | LBS_HASSTRINGS | LBS_OWNERDRAWFIXED | LBS_NOINTEGRALHEIGHT) as u32)
}

fn body_style() -> u32 {
    WS_CHILD
        | WS_VISIBLE
        | WS_TABSTOP
        | WS_VSCROLL
        | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32
}

fn button_style() -> u32 {
    WS_CHILD | WS_VISIBLE | WS_TABSTOP | (BS_OWNERDRAW as u32)
}

fn child(parent: HWND, class: &str, text: &str, id: i32, style: u32, ex_style: u32) -> HWND {
    let class = wide(class);
    let text = wide(text);
    unsafe {
        CreateWindowExW(
            ex_style,
            class.as_ptr(),
            text.as_ptr(),
            style,
            0,
            0,
            0,
            0,
            parent,
            id as usize as *mut c_void,
            GetModuleHandleW(null()),
            null_mut(),
        )
    }
}

fn shared_strong(hwnd: HWND) -> Option<Rc<Shared>> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

fn release_shared(hwnd: HWND) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared };
    if ptr.is_null() {
        return;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Rc::from_raw(ptr));
    }
}

fn apply_layout(hwnd: HWND, shared: &Shared) {
    let mut client: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return;
    }
    let dpi = normalize_dpi(unsafe { GetDpiForWindow(hwnd) });
    let controls = layout(client.right, client.bottom, dpi);
    for (control, rect) in [
        (shared.list, controls.list),
        (shared.body, controls.body),
        (shared.refresh, controls.refresh),
        (shared.same_provider, controls.same_provider),
        (shared.switch, controls.switch),
        (shared.overview, controls.overview),
        (shared.close, controls.close),
    ] {
        unsafe {
            MoveWindow(
                control,
                rect.left,
                rect.top,
                rect.width().max(1),
                rect.height().max(1),
                1,
            )
        };
    }
}

/// 视图里的全部候选账号行、选中行下标与选中账号 ID。
///
/// 列表保留全部候选，正文只显示选中的那一个账号。
fn view_selection(state: &mut DetailsState) -> (Vec<usize>, Option<usize>, Option<u64>) {
    let rows = interact::view_rows(&state.panel, &state.summary, &state.view);
    let ids: Vec<u64> = rows
        .iter()
        .filter_map(|index| state.panel.rows.get(*index))
        .map(|row| row.account.id)
        .collect();
    // 选中项只在当前视图可见的账号里保留；账号消失时回到第一项。
    if !state.selected.map(|id| ids.contains(&id)).unwrap_or(false) {
        state.selected = ids.first().copied();
    }
    let selected = state
        .selected
        .and_then(|id| ids.iter().position(|candidate| *candidate == id));
    (rows, selected, state.selected)
}

/// 列表、正文与标题都在一次借用里算好，随后在借用外更新控件。
fn sync(hwnd: HWND, shared: &Shared) {
    let (ids, labels, body, body_account, title_change, selected, rebuild, language_change) = {
        let mut state = shared.state.borrow_mut();
        let (rows, selected, body_account) = view_selection(&mut state);
        let labels = interact::list_labels(&state.panel, &rows);
        let ids: Vec<u64> = rows
            .iter()
            .filter_map(|index| state.panel.rows.get(*index))
            .map(|row| row.account.id)
            .collect();
        let notice = state
            .local_notice
            .clone()
            .unwrap_or_else(|| state.panel.notice.clone());
        // 正文只传选中账号的那一行，列表仍是全部候选。
        let body_rows = interact::body_rows(&rows, selected);
        let body = interact::details_text(&state.panel, &body_rows, &notice);
        let title = format!(
            "{WINDOW_TITLE} · {}",
            interact::view_title(&state.panel, &state.view)
        );
        let rebuild = state.listed_ids != ids || state.listed_labels != labels;
        if rebuild {
            state.listed_ids = ids.clone();
            state.listed_labels = labels.clone();
        }
        let title_change = if state.title != title {
            state.title = title.clone();
            Some(title)
        } else {
            None
        };
        let language_change = if state.button_language != state.panel.language {
            state.button_language = state.panel.language;
            Some(state.panel.language)
        } else {
            None
        };
        (
            ids,
            labels,
            body,
            body_account,
            title_change,
            selected,
            rebuild,
            language_change,
        )
    };
    if let Some(language) = language_change {
        apply_button_language(shared, language);
    }
    apply_body(shared, body, body_account);
    unsafe {
        if rebuild {
            SendMessageW(shared.list, LB_RESETCONTENT, 0, 0);
            for (position, (label, id)) in labels.iter().zip(ids.iter()).enumerate() {
                let text = wide(label);
                SendMessageW(shared.list, LB_ADDSTRING, 0, text.as_ptr() as LPARAM);
                SendMessageW(
                    shared.list,
                    LB_SETITEMDATA,
                    position,
                    *id as usize as LPARAM,
                );
            }
        }
        if let Some(index) = selected {
            SendMessageW(shared.list, LB_SETCURSEL, index, 0);
        }
        if let Some(title) = title_change {
            let text = wide(&title);
            SetWindowTextW(hwnd, text.as_ptr());
        }
    }
}

fn apply_button_language(shared: &Shared, language: Language) {
    let refresh = localized(language, REFRESH_LABEL, "Refresh account");
    let same_provider = localized(language, SAME_PROVIDER_LABEL, "Same service");
    let switch = localized(language, SWITCH_LABEL, "Switch account");
    let overview = localized(language, OVERVIEW_LABEL, "Overview");
    let close = localized(language, CLOSE_LABEL, "Close");
    for (control, label) in [
        (shared.refresh, refresh),
        (shared.same_provider, same_provider),
        (shared.switch, switch),
        (shared.overview, overview),
        (shared.close, close),
    ] {
        let text = wide(&label);
        unsafe { SetWindowTextW(control, text.as_ptr()) };
    }
}

/// 正文只在内容变化或切换账号时写入。
///
/// 同一账号保留原来的滚动位置（每秒倒计时不会把正文拉回顶部）；切换账号回到顶部。
/// 这里不判断窗口是否可见：首次显示时正文写入发生在 `ShowWindow` 之前。
fn apply_body(shared: &Shared, body: String, account: Option<u64>) {
    let (changed, reset) = {
        let mut state = shared.state.borrow_mut();
        let reset = state.body_account != account;
        let changed = state.body != body || reset;
        state.body = body.clone();
        state.body_account = account;
        (changed, reset)
    };
    if !changed {
        return;
    }
    let text = wide(&body);
    unsafe {
        let top = if reset {
            0
        } else {
            SendMessageW(shared.body, EM_GETFIRSTVISIBLELINE, 0, 0) as i32
        };
        SetWindowTextW(shared.body, text.as_ptr());
        if reset {
            SendMessageW(shared.body, EM_SETSEL, 0, 0);
        } else {
            let after = SendMessageW(shared.body, EM_GETFIRSTVISIBLELINE, 0, 0) as i32;
            let delta = top - after;
            if delta != 0 {
                SendMessageW(shared.body, EM_LINESCROLL, 0, delta as isize);
            }
        }
    }
}

/// 只更新正文，不重建列表，避免在选中变化回调里递归重置滚动位置。
fn refresh_body(shared: &Shared) {
    let (body, account) = {
        let mut state = shared.state.borrow_mut();
        let (rows, selected, account) = view_selection(&mut state);
        let notice = state
            .local_notice
            .clone()
            .unwrap_or_else(|| state.panel.notice.clone());
        let body_rows = interact::body_rows(&rows, selected);
        let body = interact::details_text(&state.panel, &body_rows, &notice);
        (body, account)
    };
    apply_body(shared, body, account);
}

/// 所选账号只限当前视图可见的账号；视图外的旧账号不会被刷新。
fn selected_row(shared: &Shared) -> Option<Detail> {
    let mut state = shared.state.borrow_mut();
    let (_, _, account) = view_selection(&mut state);
    let account = account?;
    state
        .panel
        .rows
        .iter()
        .find(|row| row.account.id == account)
        .cloned()
}

fn handle_selchange(shared: &Shared) {
    let index = unsafe { SendMessageW(shared.list, LB_GETCURSEL, 0, 0) };
    if index < 0 {
        return;
    }
    let id = unsafe { SendMessageW(shared.list, LB_GETITEMDATA, index as usize, 0) } as u64;
    {
        let mut state = shared.state.borrow_mut();
        state.selected = Some(id);
    }
    refresh_body(shared);
}

fn handle_refresh(hwnd: HWND, shared: &Shared) {
    // 确认前锁定所选账号快照，确认后派发的仍是这份账号对象。
    let Some(row) = selected_row(shared) else {
        set_local(shared, Some("当前视图没有可刷新的账号。".to_owned()));
        return;
    };
    let Some(prompt) = row.confirmation.clone() else {
        set_local(shared, Some("该账号当前不可刷新。".to_owned()));
        return;
    };
    let Some(action) = interact::refresh_action(&row) else {
        return;
    };
    if !overlay::confirm(hwnd, "刷新账号", &prompt) {
        set_local(shared, Some("已取消刷新。".to_owned()));
        return;
    }
    set_local(shared, None);
    post_request(shared.tray_hwnd, &shared.requests, Request::Action(action));
}

fn handle_same_provider(hwnd: HWND, shared: &Shared) {
    let Some(row) = selected_row(shared) else {
        set_local(shared, Some("请先选择一个账号。".to_owned()));
        return;
    };
    let provider = row.account.provider;
    let count = {
        let state = shared.state.borrow();
        state
            .panel
            .rows
            .iter()
            .filter(|row| row.account.provider == provider)
            .count()
    };
    {
        let mut state = shared.state.borrow_mut();
        state.view = View::Provider(provider);
        state.local_notice = (count <= 1).then(|| "该服务只有这一个账号。".to_owned());
    }
    sync(hwnd, shared);
}

fn handle_overview(hwnd: HWND, shared: &Shared) {
    {
        let mut state = shared.state.borrow_mut();
        state.view = View::All;
        state.local_notice = None;
    }
    sync(hwnd, shared);
}

fn handle_switch(shared: &Shared) {
    let Some(row) = selected_row(shared) else {
        set_local(shared, Some("请先选择一个账号。".to_owned()));
        return;
    };
    let language = shared.state.borrow().panel.language;
    if !row.account.enabled {
        set_local(
            shared,
            Some(localized(
                language,
                "账号未启用，不能切换查看账号。",
                "Disabled account cannot be selected as the view account.",
            )),
        );
        return;
    }
    set_local(shared, None);
    post_request(
        shared.tray_hwnd,
        &shared.requests,
        Request::Action(crate::Action::SelectViewAccount(row.account)),
    );
}

fn set_local(shared: &Shared, notice: Option<String>) {
    {
        let mut state = shared.state.borrow_mut();
        state.local_notice = notice;
    }
    refresh_body(shared);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(shared) = shared_strong(hwnd) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    use crate::settings_window::style::*;
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        UI::{
            Controls::DRAWITEMSTRUCT,
            WindowsAndMessaging::{
                WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_ERASEBKGND, WM_PAINT,
            },
        },
    };
    match msg {
        WM_ERASEBKGND => 1,
        WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => colors(wparam as HDC, SURFACE, 0x3b2520),
        WM_DRAWITEM if lparam != 0 => {
            let item = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
            if item.CtlID == ID_LIST as u32 {
                use windows_sys::Win32::UI::Controls::ODS_SELECTED;
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let r = item.rcItem;
                let on = item.itemState & ODS_SELECTED != 0;
                fill(item.hDC, r, SURFACE);
                if on {
                    rounded(item.hDC, r, scale(14, dpi), 0xf9dfde);
                }
                if let Ok(state) = shared.state.try_borrow()
                    && let Some(label) = state.listed_labels.get(item.itemID as usize)
                {
                    caption(
                        item.hDC,
                        RECT {
                            left: r.left + scale(12, dpi),
                            ..r
                        },
                        label,
                        scale(14, dpi),
                        500,
                        if on { 0xda5668 } else { 0x3b2520 },
                    );
                }
                if item.itemState & windows_sys::Win32::UI::Controls::ODS_FOCUS != 0 {
                    unsafe {
                        windows_sys::Win32::Graphics::Gdi::DrawFocusRect(item.hDC, &r);
                    }
                }
                return 1;
            }
            action(
                item,
                shared.font,
                unsafe { GetDpiForWindow(hwnd) },
                BG,
                item.CtlID == ID_REFRESH as u32,
            );
            1
        }
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            let dpi = GetDpiForWindow(hwnd);
            let px = |n| scale(n, dpi);
            let c = layout(r.right, r.bottom, dpi);
            fill(dc, r, BG);
            let en = shared
                .state
                .try_borrow()
                .ok()
                .is_some_and(|s| s.panel.language.is_en());
            caption(
                dc,
                RECT {
                    left: px(24),
                    top: px(10),
                    right: r.right,
                    bottom: px(52),
                },
                if en {
                    "Account details"
                } else {
                    "账号明细"
                },
                px(21),
                600,
                0x3b2520,
            );
            for b in [c.list, c.body] {
                rounded(
                    dc,
                    RECT {
                        left: b.left - px(12),
                        top: b.top - px(12),
                        right: b.right + px(12),
                        bottom: b.bottom + px(12),
                    },
                    px(20),
                    SURFACE,
                );
            }
            EndPaint(hwnd, &ps);
            0
        },
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            match (id, code) {
                (ID_LIST, LBN_SELCHANGE) => handle_selchange(&shared),
                (ID_REFRESH, BN_CLICKED) => handle_refresh(hwnd, &shared),
                (ID_SAME_PROVIDER, BN_CLICKED) => handle_same_provider(hwnd, &shared),
                (ID_SWITCH, BN_CLICKED) => handle_switch(&shared),
                (ID_OVERVIEW, BN_CLICKED) => handle_overview(hwnd, &shared),
                (ID_CLOSE, BN_CLICKED) => unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                },
                _ => {}
            }
            0
        }
        // 关闭只是隐藏，退出时由托盘销毁，摘要窗与悬停不受影响。
        WM_CLOSE => {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            0
        }
        WM_DESTROY => {
            let font = shared.font;
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
            release_shared(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_places_list_body_and_buttons_inside_client() {
        for dpi in [96, 120, 144, 168] {
            let client_w = scale(WIDTH_DIP, dpi);
            let client_h = scale(HEIGHT_DIP, dpi);
            let controls = layout(client_w, client_h, dpi);
            let client = Rect::new(0, 0, client_w, client_h);
            for rect in [
                controls.list,
                controls.body,
                controls.refresh,
                controls.same_provider,
                controls.switch,
                controls.overview,
                controls.close,
            ] {
                assert!(client.contains(rect), "dpi {dpi}: {rect:?}");
                assert!(!rect.is_empty(), "dpi {dpi}: {rect:?}");
            }
            // 列表在正文上方，正文在按钮上方，按钮等高。
            assert!(controls.list.bottom < controls.body.top);
            assert!(controls.body.bottom < controls.refresh.top);
            assert_eq!(controls.refresh.top, controls.close.top);
            assert_eq!(controls.refresh.height(), scale(BUTTON_HEIGHT_DIP, dpi));
            // 按钮互不重叠且关闭按钮靠右。
            assert!(controls.refresh.right <= controls.same_provider.left);
            assert!(controls.same_provider.right <= controls.switch.left);
            assert!(controls.switch.right <= controls.overview.left);
            assert!(controls.overview.right <= controls.close.left);
            assert_eq!(controls.close.right, client_w - scale(PAD_DIP, dpi));
        }
    }

    #[test]
    fn layout_stays_usable_in_tiny_window() {
        let controls = layout(80, 60, 96);
        assert!(controls.list.height() >= 1);
        assert!(controls.body.height() >= 1);
        assert!(controls.refresh.width() > 0);
    }

    #[test]
    fn center_in_places_window_inside_screen() {
        let work = Rect::new(0, 0, 1920, 1032);
        let (x, y) = center_in(work, (520, 420));
        assert_eq!(x, (1920 - 520) / 2);
        assert_eq!(y, (1032 - 420) / 2);
        // 尺寸大于屏幕时贴左上角，不移出可见区域。
        let (x, y) = center_in(work, (4000, 3000));
        assert_eq!((x, y), (work.left, work.top));
    }

    #[test]
    fn control_styles_use_listbox_notification_and_multiline_body() {
        // 列表必须启用 LBS_NOTIFY，否则点选不产生 LBN_SELCHANGE。
        let list = listbox_style();
        assert_ne!(list & (LBS_NOTIFY as u32), 0);
        assert_ne!(list & WS_VSCROLL, 0);
        assert_ne!(list & WS_TABSTOP, 0);
        // 正文多行只读可滚动，扩展样式不混入普通样式。
        let body = body_style();
        assert_ne!(body & (ES_MULTILINE as u32), 0);
        assert_ne!(body & (ES_READONLY as u32), 0);
        assert_ne!(body & WS_TABSTOP, 0);
        assert_ne!(body & (ES_AUTOVSCROLL as u32), 0);

        assert_ne!(body & WS_VSCROLL, 0);
        // 按钮可聚焦，点击产生 BN_CLICKED。
        let button = button_style();
        assert_ne!(button & WS_TABSTOP, 0);
        assert_ne!(button & (BS_OWNERDRAW as u32), 0);
        assert_ne!(BN_CLICKED, LBN_SELCHANGE);
    }
}
