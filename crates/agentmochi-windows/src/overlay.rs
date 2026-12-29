//! 任务栏原生用量环、悬停提示与屏幕几何。

use crate::{
    Panel,
    interact::{self, Request},
    tray::post_request,
    wide,
};
use std::cell::{OnceCell, RefCell};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DT_END_ELLIPSIS,
        DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, FW_SEMIBOLD,
        FillRect, GetMonitorInfoW, HDC, HFONT, HMONITOR, MONITOR_DEFAULTTONULL,
        MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow, SelectObject,
        SetBkMode, SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GWLP_USERDATA,
            GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
            IDYES, IsZoomed, MA_NOACTIVATE, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND,
            MB_YESNO, MessageBoxW, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow,
            WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
            WM_MOUSEMOVE, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiTaskbarSummary";
const WINDOW_TITLE: &str = "AgentMochi Summary";
const FONT_FACE: &str = "Segoe UI";
const TIP_CLASS_NAME: &str = "AgentMochiSummaryTip";
const TIP_WINDOW_TITLE: &str = "AgentMochi Summary Tip";
/// `WM_MOUSELEAVE` 与 `TrackMouseEvent` 同属输入模块，这里直接用消息常量值。
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

mod tooltip;
use tooltip::Tooltip;
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

/// 物理像素矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub(crate) fn contains_point(self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    pub fn contains(self, other: Rect) -> bool {
        other.left >= self.left
            && other.top >= self.top
            && other.right <= self.right
            && other.bottom <= self.bottom
    }

    fn offset(self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.left - dx,
            self.top - dy,
            self.right - dx,
            self.bottom - dy,
        )
    }
}
pub(crate) fn normalize_dpi(dpi: u32) -> u32 {
    if dpi == 0 { 96 } else { dpi.clamp(72, 480) }
}

pub(crate) fn scale(value: i32, dpi: u32) -> i32 {
    let dpi = normalize_dpi(dpi) as i64;
    ((value as i64 * dpi + 48) / 96) as i32
}
pub fn taskbar_thickness(taskbar: Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Bottom | Edge::Top => taskbar.height(),
        Edge::Left | Edge::Right => taskbar.width(),
    }
}
/// 由任务栏矩形与主屏矩形判定任务栏所在边；不相交或铺满整屏时返回 `None`。
pub fn detect_edge(taskbar: Rect, monitor: Rect) -> Option<Edge> {
    if taskbar.is_empty() || monitor.is_empty() {
        return None;
    }
    if taskbar.right <= monitor.left
        || taskbar.left >= monitor.right
        || taskbar.bottom <= monitor.top
        || taskbar.top >= monitor.bottom
    {
        return None;
    }
    if taskbar.left <= monitor.left
        && taskbar.top <= monitor.top
        && taskbar.right >= monitor.right
        && taskbar.bottom >= monitor.bottom
    {
        return None;
    }
    let candidates = [
        (Edge::Bottom, (monitor.bottom - taskbar.top).max(0)),
        (Edge::Top, (taskbar.bottom - monitor.top).max(0)),
        (Edge::Left, (taskbar.right - monitor.left).max(0)),
        (Edge::Right, (monitor.right - taskbar.left).max(0)),
    ];
    candidates
        .into_iter()
        .min_by_key(|(_, distance)| *distance)
        .map(|(edge, _)| edge)
}

/// 纯函数：前台窗口是否盖满所在屏幕；最大化窗口、桌面与任务栏类不算全屏。
pub fn is_fullscreen(foreground: Rect, class_name: &str, maximized: bool, monitor: Rect) -> bool {
    const SHELL_CLASSES: [&str; 4] = [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ];
    if maximized || monitor.is_empty() || foreground.is_empty() {
        return false;
    }
    if SHELL_CLASSES
        .iter()
        .any(|shell| class_name.eq_ignore_ascii_case(shell))
    {
        return false;
    }
    foreground.left <= monitor.left
        && foreground.top <= monitor.top
        && foreground.right >= monitor.right
        && foreground.bottom >= monitor.bottom
}
#[derive(Debug, Clone, Copy)]
pub(crate) struct MonitorInfo {
    pub(crate) monitor: Rect,
    pub(crate) work: Rect,
}
pub(crate) mod discovery;
mod embedded;
pub(crate) fn rect_from(rect: RECT) -> Rect {
    Rect::new(rect.left, rect.top, rect.right, rect.bottom)
}

fn to_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

pub(crate) fn primary_monitor() -> Option<MonitorInfo> {
    unsafe {
        monitor_info(MonitorFromPoint(
            POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        ))
    }
}

fn monitor_info(monitor: HMONITOR) -> Option<MonitorInfo> {
    unsafe {
        if monitor.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        Some(MonitorInfo {
            monitor: rect_from(info.rcMonitor),
            work: rect_from(info.rcWork),
        })
    }
}

/// Keep a popup above the *expanded* taskbar even when auto-hide makes
/// rcWork equal to rcMonitor. Sample only at creation, never on every paint.
pub(crate) fn popup_work_area() -> Option<Rect> {
    let m = primary_monitor()?;
    Some(available_for_popup(m, taskbar_rect()))
}

fn available_for_popup(m: MonitorInfo, taskbar: Option<Rect>) -> Rect {
    let MonitorInfo { monitor, mut work } = m;
    let Some(bar) = taskbar.filter(|r| !r.is_empty()) else {
        return work;
    };
    let edge = detect_edge(bar, monitor).or_else(|| {
        // Some shells leave no reveal strip when fully hidden. Only accept
        // an adjacent edge spanning this monitor, never an unrelated display.
        if bar.left == monitor.left && bar.right == monitor.right {
            if bar.top == monitor.bottom {
                return Some(Edge::Bottom);
            }
            if bar.bottom == monitor.top {
                return Some(Edge::Top);
            }
        }
        if bar.top == monitor.top && bar.bottom == monitor.bottom {
            if bar.left == monitor.right {
                return Some(Edge::Right);
            }
            if bar.right == monitor.left {
                return Some(Edge::Left);
            }
        }
        None
    });
    let Some(edge) = edge else { return work };
    let thickness = taskbar_thickness(bar, edge);
    // Use an intersection. Normal taskbars and other app bars already
    // excluded by Windows must not incur the same inset twice.
    match edge {
        Edge::Bottom => work.bottom = work.bottom.min(monitor.bottom.saturating_sub(thickness)),
        Edge::Top => work.top = work.top.max(monitor.top.saturating_add(thickness)),
        Edge::Left => work.left = work.left.max(monitor.left.saturating_add(thickness)),
        Edge::Right => work.right = work.right.min(monitor.right.saturating_sub(thickness)),
    }
    if work.is_empty() { m.work } else { work }
}

fn taskbar_rect() -> Option<Rect> {
    let class = wide("Shell_TrayWnd");
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), null());
        if hwnd.is_null() {
            return None;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        let rect = rect_from(rect);
        if rect.is_empty() { None } else { Some(rect) }
    }
}

/// Respect a full-screen presentation even when it is on an extended display.
pub(crate) fn desktop_fullscreen() -> bool {
    fullscreen_foreground(None)
}

fn fullscreen_foreground(screen: Option<Rect>) -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        // 最大化窗口在任务栏自动隐藏时会盖满整屏，但不是全屏应用。
        if IsZoomed(hwnd) != 0 {
            return false;
        }
        let Some(screen) = screen.or_else(|| {
            monitor_info(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL)).map(|info| info.monitor)
        }) else {
            return false;
        };
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return false;
        }
        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
        let class = if len > 0 {
            String::from_utf16_lossy(&class_buf[..len as usize])
        } else {
            String::new()
        };
        is_fullscreen(rect_from(rect), &class, false, screen)
    }
}

#[derive(Default)]
struct State {
    inside: bool,
    x: i32,
    tip_dismissed: bool,
}
struct Shared {
    state: RefCell<State>,
    presented: RefCell<Option<crate::ring::strip::Frame>>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    tooltip: OnceCell<Option<Rc<Tooltip>>>,
}

impl Shared {
    fn hit(&self, x: i32) -> Option<crate::ring::strip::Hit> {
        self.presented.borrow().as_ref()?.hit(x)
    }

    fn hover_tip(&self) -> Option<&Tooltip> {
        if self.state.borrow().tip_dismissed || crate::dashboard::is_open(self.tray_hwnd) {
            return None;
        }
        self.tooltip.get_or_init(Tooltip::create).as_deref()
    }

    fn dismiss_tip(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.tip_dismissed = state.inside;
        }
        if let Some(tip) = self.existing_tip() {
            tip.hide();
        }
    }

    fn existing_tip(&self) -> Option<&Tooltip> {
        self.tooltip.get().and_then(Option::as_deref)
    }
}

/// 用量环由托盘运行时持有并在退出时销毁。
pub struct Overlay {
    slot: Option<crate::tray::InstanceLock>,
    shared: Rc<Shared>,
    child: std::cell::Cell<Option<embedded::Mount>>,
    scanner: RefCell<crate::taskbar::Scanner>,
    parked_scan: std::cell::Cell<Option<crate::taskbar::Target>>,
}

impl Overlay {
    /// Reserve the shared slot and register the class for the taskbar child.
    /// The ring needs no top-level summary or tooltip window at startup.
    pub fn create(tray_hwnd: HWND, requests: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        let slot = crate::tray::InstanceLock::summary_slot(WINDOW_TITLE);
        Self::with_slot(tray_hwnd, requests, slot)
    }

    fn with_slot(
        tray_hwnd: HWND,
        requests: Rc<RefCell<Vec<Request>>>,
        slot: Option<crate::tray::InstanceLock>,
    ) -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let class_name = wide(CLASS_NAME);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        // 类已注册时 RegisterClassExW 失败，但不影响创建窗口。
        let _ = unsafe { RegisterClassExW(&class) };
        let shared = Rc::new(Shared {
            state: RefCell::default(),
            presented: RefCell::default(),
            tray_hwnd,
            requests,
            tooltip: OnceCell::new(),
        });
        Some(Rc::new(Self {
            slot,
            shared,
            child: std::cell::Cell::new(None),
            scanner: RefCell::default(),
            parked_scan: Default::default(),
        }))
    }

    pub fn refresh(
        &self,
        panel: &Panel,
        page: usize,
        request_scan: bool,
        reserve: impl FnOnce() -> bool,
    ) {
        // A second instance may use the notification area but must never
        // reserve another child on the same taskbar.
        if self.slot.is_none() {
            return;
        }
        if !panel.summary.visible || !panel.preferences.visible {
            self.reset_child();
            return;
        }
        // Keep any pending cold discovery alive until the taskbar appears.
        if !self.refresh_child(panel, page, request_scan, reserve) && self.reserved() {
            self.hide();
        }
    }
    pub fn hovering(&self) -> bool {
        self.reserved() && self.shared.state.borrow().inside
    }
    pub(crate) fn dismiss_tooltip(&self) {
        self.shared.dismiss_tip();
    }

    pub(crate) fn hide_tooltip(&self) {
        if let Some(tooltip) = self.shared.existing_tip() {
            tooltip.hide();
        }
    }

    pub(crate) fn show_shell_tip(&self, anchor: Rect, panel: &Panel, page: Option<usize>) {
        let point = POINT {
            x: anchor.left + anchor.width() / 2,
            y: anchor.top + anchor.height() / 2,
        };
        let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
        let Some(info) =
            monitor_info(monitor).filter(|m| !anchor.is_empty() && m.monitor.contains(anchor))
        else {
            self.hide_tooltip();
            return;
        };
        let Some(tip) = self.shared.hover_tip() else {
            self.hide_tooltip();
            return;
        };
        let Some(dpi) = tip.dpi_at(monitor, point) else {
            tip.hide();
            return;
        };
        tip.show(
            anchor,
            page.map_or_else(interact::product_tip, |page| {
                interact::ring_tip_at(panel, page)
            }),
            dpi,
            info.monitor,
        );
    }

    pub fn reserved(&self) -> bool {
        self.child.get().is_some()
    }

    pub fn reset_child(&self) {
        if self.reserved() {
            self.hide();
        } else {
            self.cancel_discovery();
        }
    }

    fn hide(&self) {
        self.unmount();
        self.shared.state.replace(State::default());
        self.hide_tooltip();
    }

    pub fn destroy(&self) {
        self.unmount();
        if let Some(tip) = self.shared.existing_tip() {
            tip.destroy();
        }
    }
}
/// 取一份共享状态强引用；窗口过程可能在重入期间被销毁，先增计数再还原指针。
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

/// 释放窗口持有的强引用并清空 userdata，重复调用无副作用。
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
// Also refresh a stationary pointer's tooltip when the service or reading changes.
fn show_ring_tooltip(
    shared: &Shared,
    hwnd: HWND,
    panel: &Panel,
    dpi: u32,
    screen: Rect,
    bar: Rect,
    hit: crate::ring::strip::Hit,
) {
    let Some(anchor) = embedded::bounds(hwnd).filter(|r| screen.contains(*r)) else {
        if let Some(tooltip) = shared.existing_tip() {
            tooltip.hide();
        }
        return;
    };
    let Some(tooltip) = shared.hover_tip() else {
        return;
    };
    // Anchor above the full taskbar band, not the smaller 24 DIP icon.
    let anchor = Rect::new(
        anchor.left + hit.left,
        bar.top,
        anchor.left + hit.right,
        bar.bottom,
    );
    tooltip.show(anchor, interact::ring_tip_at(panel, hit.index), dpi, screen);
}

fn handle_mouse_move(hwnd: HWND, shared: &Shared, x: i32) {
    let (inside, previous) = {
        let mut state = shared.state.borrow_mut();
        (state.inside, std::mem::replace(&mut state.x, x))
    };
    if inside {
        if shared.hit(previous) != shared.hit(x) {
            shared.state.borrow_mut().tip_dismissed = false;
            post_request(shared.tray_hwnd, &shared.requests, Request::Relayout);
        }
        return;
    }
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    if unsafe { TrackMouseEvent(&mut track) } != 0 {
        shared.state.borrow_mut().inside = true;
        post_request(shared.tray_hwnd, &shared.requests, Request::Relayout);
    }
}
fn clear_hover(shared: &Shared) {
    if !shared.state.borrow().inside {
        return;
    }
    shared.state.replace(State::default());
    if let Some(tip) = shared.existing_tip() {
        tip.hide();
    }
    post_request(shared.tray_hwnd, &shared.requests, Request::Relayout);
}
/// 原生确认框：默认按钮为“否”，取消或关闭不派发任何操作。
pub(crate) fn confirm(hwnd: HWND, title: &str, text: &str) -> bool {
    let title = wide(title);
    let text = wide(text);
    let result = unsafe {
        MessageBoxW(
            hwnd,
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND,
        )
    };
    result == IDYES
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
    match msg {
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            handle_mouse_move(hwnd, &shared, lparam as i16 as i32);
            0
        }
        WM_MOUSELEAVE_MSG => {
            clear_hover(&shared);
            0
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let hit = shared.hit(lparam as i16 as i32);
            if shared.presented.borrow().is_some() && hit.is_none() {
                return 0;
            }
            shared.dismiss_tip();
            if msg == WM_LBUTTONUP
                && let Some(id) = hit.and_then(|h| h.account)
            {
                post_request(shared.tray_hwnd, &shared.requests, Request::Dashboard(id));
                return 0;
            }
            unsafe {
                PostMessageW(
                    shared.tray_hwnd,
                    crate::tray::INDICATOR_CLICK,
                    1,
                    msg as isize,
                );
            }
            0
        }
        WM_LBUTTONDOWN => 0,
        // 忽略关闭请求，避免摘要窗被外部关闭后永久消失。
        WM_CLOSE => 0,
        WM_DESTROY => {
            release_shared(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub(crate) unsafe fn create_font(height: i32, weight: u32) -> HFONT {
    let face = wide(FONT_FACE);
    unsafe {
        CreateFontW(
            -height.max(1),
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

unsafe fn fill_solid(hdc: HDC, rect: Rect, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        if brush.is_null() {
            return;
        }
        let rect = to_rect(rect);
        FillRect(hdc, &rect, brush);
        DeleteObject(brush);
    }
}
unsafe fn draw_text(hdc: HDC, font: HFONT, rect: Rect, text: &str, color: u32, format: u32) {
    unsafe {
        let old_font = SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut rect = to_rect(rect);
        DrawTextW(hdc, units.as_ptr(), units.len() as i32, &mut rect, format);
        SelectObject(hdc, old_font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detect_edge_matches_taskbar_side() {
        let monitor = Rect::new(0, 0, 1920, 1080);
        assert_eq!(
            detect_edge(Rect::new(0, 1032, 1920, 1080), monitor),
            Some(Edge::Bottom)
        );
        assert_eq!(
            detect_edge(Rect::new(0, 0, 1920, 48), monitor),
            Some(Edge::Top)
        );
        assert_eq!(
            detect_edge(Rect::new(0, 0, 62, 1080), monitor),
            Some(Edge::Left)
        );
        assert_eq!(
            detect_edge(Rect::new(1858, 0, 1920, 1080), monitor),
            Some(Edge::Right)
        );
        // 不相交或铺满整屏时视为不可用。
        assert_eq!(detect_edge(Rect::new(2000, 0, 2100, 100), monitor), None);
        assert_eq!(detect_edge(monitor, monitor), None);
        assert_eq!(detect_edge(Rect::default(), monitor), None);
    }

    #[test]
    fn fullscreen_detection_ignores_maximized_and_shell_windows() {
        let monitor = Rect::new(0, 0, 1920, 1080);
        let secondary = Rect::new(-1920, -300, 0, 780);
        assert!(is_fullscreen(secondary, "Slides", false, secondary));
        assert!(!is_fullscreen(secondary, "Slides", false, monitor));
        assert!(is_fullscreen(
            Rect::new(0, 0, 1920, 1080),
            "Chrome_WidgetWin_1",
            false,
            monitor
        ));
        assert!(is_fullscreen(
            Rect::new(-100, -100, 2000, 1200),
            "UnityWndClass",
            false,
            monitor
        ));
        // 最大化窗口在自动隐藏任务栏时也盖满整屏，但不算全屏。
        assert!(!is_fullscreen(
            Rect::new(0, 0, 1920, 1080),
            "Chrome_WidgetWin_1",
            true,
            monitor
        ));
        assert!(!is_fullscreen(
            Rect::new(0, 0, 1920, 1080),
            "Progman",
            false,
            monitor
        ));
        assert!(!is_fullscreen(
            Rect::new(0, 0, 1920, 1080),
            "WorkerW",
            false,
            monitor
        ));
        assert!(!is_fullscreen(
            Rect::new(0, 0, 1920, 1032),
            "Chrome_WidgetWin_1",
            false,
            monitor
        ));
        assert!(!is_fullscreen(Rect::default(), "Notepad", false, monitor));
    }

    #[test]
    fn popup_clears_the_whole_auto_hide_band_at_every_position() {
        let monitor = Rect::new(0, 0, 2560, 1440);
        let expected = Rect::new(0, 0, 2560, 1368);
        for top in [1368, 1392, 1438, 1440] {
            let bar = Rect::new(0, top, 2560, top + 72);
            for work in [monitor, expected] {
                let area = available_for_popup(MonitorInfo { monitor, work }, Some(bar));
                assert_eq!(area, expected);
                assert_eq!(area.bottom - 8, 1360);
            }
        }
        let work = Rect::new(7, 6, 2520, 1320);
        for bar in [
            None,
            Some(Rect::default()),
            Some(monitor),
            Some(Rect::new(0, 1368, 2560, 1440)),
            Some(Rect::new(2560, 1368, 5120, 1440)),
        ] {
            assert_eq!(
                available_for_popup(MonitorInfo { monitor, work }, bar),
                work
            );
        }
    }

    #[test]
    fn popup_respects_other_taskbar_edges_and_monitor_offsets() {
        let monitor = Rect::new(-100, 50, 1820, 1130);
        let m = MonitorInfo {
            monitor,
            work: monitor,
        };
        for (bar, expected) in [
            (
                Rect::new(-100, 3, 1820, 51),
                Rect::new(-100, 98, 1820, 1130),
            ),
            (
                Rect::new(-148, 50, -100, 1130),
                Rect::new(-52, 50, 1820, 1130),
            ),
            (
                Rect::new(1818, 50, 1866, 1130),
                Rect::new(-100, 50, 1772, 1130),
            ),
        ] {
            assert_eq!(available_for_popup(m, Some(bar)), expected);
        }
    }
}
