//! 任务栏摘要覆盖窗：贴靠主屏任务栏工作区边缘的无焦点置顶工具窗。
//!
//! 布局、边判定、全屏判定、细条长度、文本宽度估计和配色都是纯函数，可离线测试；
//! Win32 部分只读取系统状态、定位、绘制并立即释放 GDI 对象。
//! 窗口过程通过 `Rc` 共享状态，绘制前克隆快照，不在持有 `RefCell` 借用时调用
//! 任何 Win32 接口，避免重入销毁或二次借用。

use crate::wide;
use agentmochi_core::summary::{Summary, Tone};
use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET,
        DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject,
        DrawTextW, EndPaint, FW_BOLD, FW_SEMIBOLD, FillRect, GetMonitorInfoW, HDC, HFONT,
        InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, PAINTSTRUCT,
        PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GWLP_USERDATA,
            GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
            IsZoomed, LWA_COLORKEY, MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW,
            SetWindowPos, ShowWindow, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_MOUSEACTIVATE,
            WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiTaskbarSummary";
const WINDOW_TITLE: &str = "AgentMochi Summary";
const FONT_FACE: &str = "Segoe UI";

// 尺寸以 96 DPI 的逻辑像素给出，布局时按实际 DPI 缩放。
const CARD_HEIGHT_DIP: i32 = 30;
const CELL_WIDTH_DIP: i32 = 78;
const FOLDED_WIDTH_DIP: i32 = 34;
const MARGIN_DIP: i32 = 4;
const GAP_DIP: i32 = 4;
const PAD_DIP: i32 = 5;
const MARK_SIZE_DIP: i32 = 20;
const BAR_HEIGHT_DIP: i32 = 3;
const CARD_RADIUS_DIP: i32 = 8;
const BADGE_RADIUS_DIP: i32 = 6;
const TEXT_FONT_DIP: i32 = 12;
const MARK_FONT_DIP: i32 = 10;

// GDI 使用 0x00BBGGRR。
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// 圆角外与卡片间隙的透明色键，不用于任何卡片颜色。
const KEY_COLOR: u32 = rgb(255, 0, 255);
const CARD_BG: u32 = rgb(31, 33, 48);
const CARD_BORDER: u32 = rgb(58, 63, 90);
const TEXT_BRIGHT: u32 = rgb(242, 244, 255);
const TEXT_MUTED: u32 = rgb(169, 175, 200);
const TEXT_RED: u32 = rgb(255, 138, 138);
const BAR_TRACK: u32 = rgb(44, 48, 70);
const FOLDED_BG: u32 = rgb(44, 48, 70);
const FOLDED_TEXT: u32 = rgb(200, 205, 224);
const BADGE_TEXT: u32 = rgb(18, 20, 28);

/// 服务标记的固定身份色，只由标记本身决定，不随风险变化。
const MARK_PALETTE: [u32; 6] = [
    rgb(250, 204, 168),
    rgb(168, 220, 250),
    rgb(190, 236, 190),
    rgb(240, 214, 140),
    rgb(214, 196, 250),
    rgb(250, 180, 200),
];

/// 任务栏所在边，决定摘要沿哪条工作区边缘排布。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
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

/// 单格卡片及其内部区域，均为物理像素屏幕坐标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBox {
    pub card: Rect,
    pub mark: Rect,
    pub text: Rect,
    pub bar: Option<Rect>,
}

/// 整窗布局；`window` 之外的所有矩形都在 `window` 内。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub window: Rect,
    pub cells: Vec<CellBox>,
    pub folded: Option<Rect>,
}

fn normalize_dpi(dpi: u32) -> u32 {
    if dpi == 0 { 96 } else { dpi.clamp(72, 480) }
}

fn scale(value: i32, dpi: u32) -> i32 {
    let dpi = normalize_dpi(dpi) as i64;
    ((value as i64 * dpi + 48) / 96) as i32
}

/// 估算 12 DIP 字号下的文本宽度；宁可略宽也不截断中文和告急符号。
fn char_width_dip(ch: char) -> i32 {
    match ch {
        ' ' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' => 6,
        '%' => 14,
        // ASCII 基础 8 DIP 再留 4 DIP 余量，覆盖 ¥ 等符号和粗体字宽。
        ch if ch.is_ascii() => 12,
        // 中文回退字体较宽，基础 13 DIP 再留 12 DIP 余量，避免“个告急”被截断。
        _ => 25,
    }
}

pub fn estimate_text_width_dip(text: &str) -> i32 {
    text.chars().map(char_width_dip).sum()
}

fn cell_width_dip(text: &str) -> i32 {
    let needed = PAD_DIP * 3 + MARK_SIZE_DIP + estimate_text_width_dip(text);
    needed.max(CELL_WIDTH_DIP)
}

/// 任务栏展开后的实际厚度：横向任务栏取高度，纵向任务栏取宽度。
///
/// 自动隐藏时任务栏窗口被移出屏幕边缘，但矩形仍保留完整展开尺寸。
pub fn taskbar_thickness(taskbar: Rect, edge: Edge) -> i32 {
    match edge {
        Edge::Bottom | Edge::Top => taskbar.height(),
        Edge::Left | Edge::Right => taskbar.width(),
    }
}

/// 按 DPI、主屏、工作区、任务栏边和展开厚度计算摘要窗与每格的位置。
///
/// 摘要窗贴靠工作区在任务栏一侧的边缘，但始终留在任务栏展开带之外：
/// 自动隐藏时按完整厚度在屏幕边缘预留空间，避免遮挡唤起条和系统按钮。
/// 放不下或没有安全位置时返回 `None`，由调用方退回托盘提示。
pub fn layout(
    summary: &Summary,
    dpi: u32,
    monitor: Rect,
    work: Rect,
    edge: Edge,
    thickness: i32,
) -> Option<Layout> {
    if summary.cells.is_empty() || monitor.is_empty() || work.is_empty() || thickness <= 0 {
        return None;
    }
    let dpi = normalize_dpi(dpi);
    let card_h = scale(CARD_HEIGHT_DIP, dpi);
    let folded_text = format!("+{}", summary.folded);
    let folded = (summary.folded > 0).then(|| {
        let needed = PAD_DIP * 2 + estimate_text_width_dip(&folded_text);
        scale(needed.max(FOLDED_WIDTH_DIP), dpi)
    });
    let widths: Vec<i32> = summary
        .cells
        .iter()
        .map(|cell| scale(cell_width_dip(&cell.text), dpi))
        .collect();
    let margin = scale(MARGIN_DIP, dpi);
    let gap = scale(GAP_DIP, dpi);
    let vertical = edge.is_vertical();

    let items = summary.cells.len() + usize::from(folded.is_some());
    let cross = if vertical {
        widths
            .iter()
            .copied()
            .max()
            .unwrap_or(0)
            .max(folded.unwrap_or(0))
    } else {
        card_h
    };
    let main = if vertical {
        margin * 2
            + card_h * (summary.cells.len() as i32)
            + card_h * i32::from(folded.is_some())
            + gap * (items as i32 - 1)
    } else {
        margin * 2 + widths.iter().sum::<i32>() + folded.unwrap_or(0) + gap * (items as i32 - 1)
    };
    let cross_total = margin * 2 + cross;
    let (win_w, win_h) = if vertical {
        (cross_total, main)
    } else {
        (main, cross_total)
    };
    // 只使用工作区与主屏的交集，任务栏展开带从该交集边缘扣除。
    let left_limit = work.left.max(monitor.left);
    let right_limit = work.right.min(monitor.right);
    let top_limit = work.top.max(monitor.top);
    let bottom_limit = work.bottom.min(monitor.bottom);
    let (x0, y0) = match edge {
        Edge::Bottom => {
            let band = (monitor.bottom - thickness).min(bottom_limit);
            let y = band - win_h;
            if y < top_limit {
                return None;
            }
            (left_limit + (right_limit - left_limit - win_w) / 2, y)
        }
        Edge::Top => {
            let band = (monitor.top + thickness).max(top_limit);
            if band + win_h > bottom_limit {
                return None;
            }
            (left_limit + (right_limit - left_limit - win_w) / 2, band)
        }
        Edge::Left => {
            let band = (monitor.left + thickness).max(left_limit);
            if band + win_w > right_limit {
                return None;
            }
            (band, top_limit + (bottom_limit - top_limit - win_h) / 2)
        }
        Edge::Right => {
            let band = (monitor.right - thickness).min(right_limit);
            let x = band - win_w;
            if x < left_limit {
                return None;
            }
            (x, top_limit + (bottom_limit - top_limit - win_h) / 2)
        }
    };
    let window = Rect::new(x0, y0, x0 + win_w, y0 + win_h);
    if !work.contains(window) || !monitor.contains(window) {
        return None;
    }

    let pad = scale(PAD_DIP, dpi);
    let mark_size = scale(MARK_SIZE_DIP, dpi);
    let bar_h = scale(BAR_HEIGHT_DIP, dpi);
    let text_top = scale(3, dpi);
    let text_bottom = scale(3, dpi);
    let bar_gap = scale(1, dpi);
    let bar_bottom = scale(6, dpi);

    let mut cursor = margin;
    let mut cells = Vec::with_capacity(summary.cells.len());
    for (cell, width) in summary.cells.iter().zip(widths.iter().copied()) {
        let card = if vertical {
            Rect::new(
                x0 + margin,
                y0 + cursor,
                x0 + margin + width,
                y0 + cursor + card_h,
            )
        } else {
            Rect::new(
                x0 + cursor,
                y0 + margin,
                x0 + cursor + width,
                y0 + margin + card_h,
            )
        };
        cursor += if vertical { card_h } else { width } + gap;
        let mark_top = card.top + (card.height() - mark_size) / 2;
        let mark = Rect::new(
            card.left + pad,
            mark_top,
            card.left + pad + mark_size,
            mark_top + mark_size,
        );
        let text_left = mark.right + pad;
        let text_right = card.right - pad;
        let (text, bar) = match cell.percent {
            Some(_) => {
                let bar = Rect::new(
                    text_left,
                    card.bottom - bar_bottom,
                    text_right,
                    card.bottom - bar_bottom + bar_h,
                );
                (
                    Rect::new(
                        text_left,
                        card.top + text_top,
                        text_right,
                        bar.top - bar_gap,
                    ),
                    Some(bar),
                )
            }
            None => (
                Rect::new(
                    text_left,
                    card.top + text_top,
                    text_right,
                    card.bottom - text_bottom,
                ),
                None,
            ),
        };
        cells.push(CellBox {
            card,
            mark,
            text,
            bar,
        });
    }
    let folded = folded.map(|width| {
        if vertical {
            Rect::new(
                x0 + margin,
                y0 + cursor,
                x0 + margin + width,
                y0 + cursor + card_h,
            )
        } else {
            Rect::new(
                x0 + cursor,
                y0 + margin,
                x0 + cursor + width,
                y0 + margin + card_h,
            )
        }
    });
    Some(Layout {
        window,
        cells,
        folded,
    })
}

/// 细条填充长度：0% 不画，极小正值至少 1 像素，超过 100% 截断。
pub fn bar_fill_width(track: i32, percent: u8) -> i32 {
    if track <= 0 || percent == 0 {
        return 0;
    }
    let percent = percent.min(100) as i64;
    let width = (track as i64 * percent + 50) / 100;
    width.clamp(1, track as i64) as i32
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

/// 纯函数：前台窗口是否盖满主屏；最大化窗口、桌面与任务栏类不算全屏。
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

/// 无账号或摘要被关闭时不显示摘要窗。
pub(crate) fn summary_visible(summary: &Summary) -> bool {
    summary.visible && !summary.cells.is_empty()
}

/// 风险色：只用于数字、告急符号和细条。
pub fn tone_color(tone: Tone) -> u32 {
    match tone {
        Tone::Green => rgb(70, 212, 138),
        Tone::Yellow => rgb(242, 193, 78),
        Tone::Red => rgb(255, 107, 107),
        Tone::Gray => rgb(138, 144, 166),
    }
}

/// 标记身份色：同一标记总是同一颜色，与风险无关。
pub fn mark_color(mark: &str) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for unit in mark.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16_777_619);
    }
    MARK_PALETTE[(hash as usize) % MARK_PALETTE.len()]
}

fn text_color(tone: Tone) -> u32 {
    match tone {
        Tone::Green => TEXT_BRIGHT,
        Tone::Yellow => tone_color(Tone::Yellow),
        Tone::Red => TEXT_RED,
        Tone::Gray => TEXT_MUTED,
    }
}

#[derive(Debug, Clone, Copy)]
struct MonitorInfo {
    monitor: Rect,
    work: Rect,
}

enum Placement {
    Show(Layout),
    Hide,
    Unavailable,
}

fn place(summary: &Summary, dpi: u32) -> Placement {
    if !summary_visible(summary) {
        return Placement::Hide;
    }
    let Some(monitor) = primary_monitor() else {
        return Placement::Unavailable;
    };
    if fullscreen_foreground(monitor.monitor) {
        return Placement::Hide;
    }
    let Some(taskbar) = taskbar_rect() else {
        return Placement::Unavailable;
    };
    let Some(edge) = detect_edge(taskbar, monitor.monitor) else {
        return Placement::Unavailable;
    };
    let thickness = taskbar_thickness(taskbar, edge);
    match layout(summary, dpi, monitor.monitor, monitor.work, edge, thickness) {
        Some(layout) => Placement::Show(layout),
        None => Placement::Unavailable,
    }
}

fn rect_from(rect: RECT) -> Rect {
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

fn primary_monitor() -> Option<MonitorInfo> {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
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

fn fullscreen_foreground(monitor: Rect) -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        // 最大化窗口在任务栏自动隐藏时会盖满整屏，但不是全屏应用。
        if IsZoomed(hwnd) != 0 {
            return false;
        }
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
        is_fullscreen(rect_from(rect), &class, false, monitor)
    }
}

#[derive(Clone)]
struct State {
    summary: Summary,
    layout: Option<Layout>,
    dpi: u32,
    shown: bool,
}

struct Shared {
    state: RefCell<State>,
}

/// 覆盖窗；由托盘运行时持有并在退出时销毁。
pub struct Overlay {
    hwnd: HWND,
    shared: Rc<Shared>,
}

impl Overlay {
    /// 创建隐藏的覆盖窗；创建或透明设置失败时返回 `None`，托盘仍可独立工作并提示。
    pub fn create() -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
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
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        // 类已注册时 RegisterClassExW 失败，但不影响创建窗口。
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                // WS_EX_TRANSPARENT 配合 layered 让点击穿透摘要，不影响下方软件。
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class_name.as_ptr(),
                window_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        // 透明色键失败时不使用无法无边框融合的窗口，退回托盘提示。
        if unsafe { SetLayeredWindowAttributes(hwnd, KEY_COLOR, 255, LWA_COLORKEY) } == 0 {
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        let shared = Rc::new(Shared {
            state: RefCell::new(State {
                summary: Summary::default(),
                layout: None,
                dpi: 96,
                shown: false,
            }),
        });
        let overlay = Rc::new(Self { hwnd, shared });
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&overlay.shared) as isize);
        }
        Some(overlay)
    }

    /// 按最新摘要与系统状态刷新；返回是否需要托盘提示（定位或设置窗口失败）。
    pub fn refresh(&self, summary: Summary) -> bool {
        let dpi = self.dpi();
        let placement = place(&summary, dpi);
        let hint = matches!(placement, Placement::Unavailable);
        let (changed, visibility_changed) = {
            let mut state = self.shared.state.borrow_mut();
            let visible = matches!(placement, Placement::Show(_));
            let new_layout = match &placement {
                Placement::Show(layout) => Some(layout.clone()),
                _ => None,
            };
            let changed = state.summary != summary || state.layout != new_layout;
            let visibility_changed = state.shown != visible;
            if !changed && !visibility_changed {
                return hint;
            }
            state.summary = summary;
            state.layout = new_layout;
            state.shown = visible;
            state.dpi = dpi;
            (changed, visibility_changed)
        };
        match placement {
            Placement::Show(layout) => {
                let window = layout.window;
                let positioned = unsafe {
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        window.left,
                        window.top,
                        window.width(),
                        window.height(),
                        SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    )
                };
                if positioned == 0 {
                    self.hide();
                    return true;
                }
                if visibility_changed {
                    unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                }
                if changed {
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
                false
            }
            Placement::Hide | Placement::Unavailable => {
                if visibility_changed {
                    self.hide();
                }
                hint
            }
        }
    }

    fn hide(&self) {
        {
            let mut state = self.shared.state.borrow_mut();
            state.shown = false;
            state.layout = None;
        }
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// 先清除 userdata 再销毁窗口，随后由调用方释放本结构。
    pub fn destroy(&self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }

    fn dpi(&self) -> u32 {
        normalize_dpi(unsafe { GetDpiForWindow(self.hwnd) })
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
    let shared = unsafe { &*ptr };
    match msg {
        WM_PAINT => {
            // 先克隆快照再绘制，不在 Win32 调用期间持有借用。
            let snapshot = shared.state.borrow().clone();
            unsafe { paint(hwnd, &snapshot) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // 忽略关闭请求，避免摘要窗被外部关闭后永久消失。
        WM_CLOSE => 0,
        WM_DESTROY => {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn paint(hwnd: HWND, state: &State) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_null() {
        return;
    }
    let Some(layout) = state.layout.as_ref() else {
        unsafe { EndPaint(hwnd, &ps) };
        return;
    };
    let origin = layout.window;
    let client = Rect::new(0, 0, origin.width(), origin.height());
    let dpi = state.dpi;
    let radius = scale(CARD_RADIUS_DIP, dpi);
    let badge_radius = scale(BADGE_RADIUS_DIP, dpi);
    unsafe {
        fill_solid(hdc, client, KEY_COLOR);
        let text_font = create_font(scale(TEXT_FONT_DIP, dpi), FW_SEMIBOLD);
        let mark_font = create_font(scale(MARK_FONT_DIP, dpi), FW_BOLD);
        for (cell, cell_box) in state.summary.cells.iter().zip(layout.cells.iter()) {
            let card = cell_box.card.offset(origin.left, origin.top);
            fill_round(hdc, card, radius, CARD_BG, CARD_BORDER);
            let mark = cell_box.mark.offset(origin.left, origin.top);
            let badge = mark_color(&cell.mark);
            fill_round(hdc, mark, badge_radius, badge, badge);
            if !mark_font.is_null() {
                draw_text(
                    hdc,
                    mark_font,
                    mark,
                    &cell.mark,
                    BADGE_TEXT,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            if !text_font.is_null() {
                let text = cell_box.text.offset(origin.left, origin.top);
                draw_text(
                    hdc,
                    text_font,
                    text,
                    &cell.text,
                    text_color(cell.tone),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            if let (Some(bar), Some(percent)) = (cell_box.bar, cell.percent) {
                let bar = bar.offset(origin.left, origin.top);
                fill_solid(hdc, bar, BAR_TRACK);
                let fill = bar_fill_width(bar.width(), percent);
                if fill > 0 {
                    let filled = Rect::new(bar.left, bar.top, bar.left + fill, bar.bottom);
                    fill_solid(hdc, filled, tone_color(cell.tone));
                }
            }
        }
        if let Some(folded) = layout.folded {
            let rect = folded.offset(origin.left, origin.top);
            fill_round(hdc, rect, radius, FOLDED_BG, CARD_BORDER);
            if !text_font.is_null() {
                draw_text(
                    hdc,
                    text_font,
                    rect,
                    &format!("+{}", state.summary.folded),
                    FOLDED_TEXT,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }
        if !text_font.is_null() {
            DeleteObject(text_font);
        }
        if !mark_font.is_null() {
            DeleteObject(mark_font);
        }
        EndPaint(hwnd, &ps);
    }
}

unsafe fn create_font(height: i32, weight: u32) -> HFONT {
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

unsafe fn fill_round(hdc: HDC, rect: Rect, radius: i32, fill: u32, border: u32) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        if brush.is_null() || pen.is_null() {
            if !brush.is_null() {
                DeleteObject(brush);
            }
            if !pen.is_null() {
                DeleteObject(pen);
            }
            return;
        }
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(brush);
        DeleteObject(pen);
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
    use agentmochi_core::summary::{Cell as SummaryCell, Summary, Tone};

    fn cell(mark: &str, text: &str, percent: Option<u8>, tone: Tone) -> SummaryCell {
        SummaryCell {
            mark: mark.to_string(),
            text: text.to_string(),
            percent,
            tone,
        }
    }

    fn summary(cells: Vec<SummaryCell>, folded: usize) -> Summary {
        Summary {
            cells,
            folded,
            visible: true,
        }
    }

    fn monitor() -> Rect {
        Rect::new(0, 0, 1920, 1080)
    }

    fn work() -> Rect {
        Rect::new(0, 0, 1920, 1032)
    }

    const TASKBAR: i32 = 48;

    fn layout_on(summary: &Summary, dpi: u32, edge: Edge) -> Option<Layout> {
        layout(summary, dpi, monitor(), work(), edge, TASKBAR)
    }

    #[test]
    fn layout_hugs_bottom_work_area_edge_and_orders_cells() {
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "3 个告急", None, Tone::Red),
            ],
            1,
        );
        let layout = layout_on(&s, 96, Edge::Bottom).unwrap();
        assert_eq!(layout.window.bottom, work().bottom);
        assert!(work().contains(layout.window));
        assert_eq!(layout.window.height(), 38);
        assert_eq!(layout.cells.len(), 2);
        assert!(layout.cells[0].card.left < layout.cells[1].card.left);
        let folded = layout.folded.expect("+1 折叠入口");
        assert!(folded.left > layout.cells[1].card.right);
        assert_eq!(folded.width(), FOLDED_WIDTH_DIP);
        assert!(layout.window.contains(folded));
        // 横向居中。
        let left_margin = layout.window.left - work().left;
        let right_margin = work().right - layout.window.right;
        assert!((left_margin - right_margin).abs() <= 1);
    }

    #[test]
    fn layout_top_edge_hugs_top() {
        let s = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        let layout = layout_on(&s, 96, Edge::Top).unwrap();
        // 上边任务栏的展开带从屏幕顶边起算，摘要贴在其下方。
        assert_eq!(layout.window.top, TASKBAR);
        assert!(layout.folded.is_none());
        assert!(work().contains(layout.window));
    }

    #[test]
    fn layout_scales_with_dpi_and_stays_clickable() {
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "12%", Some(12), Tone::Yellow),
                cell("OR", "告急", None, Tone::Red),
            ],
            2,
        );
        for dpi in [96, 120, 144, 168] {
            for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
                let layout = layout_on(&s, dpi, edge).unwrap();
                assert!(work().contains(layout.window), "dpi {dpi} edge {edge:?}");
                assert_eq!(layout.cells.len(), 3);
                assert_eq!(layout.cells[0].card.width(), scale(CELL_WIDTH_DIP, dpi));
                assert_eq!(layout.cells[0].card.height(), scale(CARD_HEIGHT_DIP, dpi));
                assert_eq!(layout.cells[0].mark.width(), scale(MARK_SIZE_DIP, dpi));
                for cell in &layout.cells {
                    assert!(cell.card.contains(cell.mark));
                    assert!(cell.card.contains(cell.text));
                    if let Some(bar) = cell.bar {
                        assert!(cell.card.contains(bar));
                        assert!(bar.top >= cell.text.bottom);
                    }
                }
                assert!(layout.window.contains(layout.folded.unwrap()));
            }
        }
    }

    #[test]
    fn layout_only_draws_bar_when_percent_known() {
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "未知", None, Tone::Gray),
            ],
            0,
        );
        let layout = layout_on(&s, 96, Edge::Bottom).unwrap();
        assert!(layout.cells[0].bar.is_some());
        assert!(layout.cells[1].bar.is_none());
    }

    #[test]
    fn layout_stacks_vertically_on_left_and_right_edges() {
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "12%", Some(12), Tone::Yellow),
            ],
            1,
        );
        let left = layout_on(&s, 96, Edge::Left).unwrap();
        assert_eq!(left.window.left, TASKBAR);
        assert!(left.cells[0].card.top < left.cells[1].card.top);
        assert_eq!(left.cells[0].card.left, left.cells[1].card.left);
        assert!(left.folded.unwrap().top > left.cells[1].card.bottom);

        let right = layout_on(&s, 96, Edge::Right).unwrap();
        assert_eq!(right.window.right, monitor().right - TASKBAR);
        assert!(right.cells[0].card.top < right.cells[1].card.top);
    }

    #[test]
    fn layout_rejects_missing_cells_and_small_work_area() {
        let empty = summary(vec![], 2);
        assert!(layout_on(&empty, 96, Edge::Bottom).is_none());

        let s = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        assert!(
            layout(
                &s,
                96,
                monitor(),
                Rect::new(0, 0, 40, 20),
                Edge::Bottom,
                TASKBAR
            )
            .is_none()
        );
        assert!(layout(&s, 96, monitor(), Rect::default(), Edge::Bottom, TASKBAR).is_none());
        // 任务栏厚度为零或工作区为空时没有安全位置。
        assert!(layout(&s, 96, monitor(), work(), Edge::Bottom, 0).is_none());
        assert!(
            layout(
                &s,
                96,
                Rect::default(),
                Rect::default(),
                Edge::Bottom,
                TASKBAR
            )
            .is_none()
        );
        // 三格在窄工作区放不下时不强行重叠。
        let three = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "12%", Some(12), Tone::Yellow),
                cell("OR", "告急", None, Tone::Red),
            ],
            0,
        );
        assert!(
            layout(
                &three,
                144,
                Rect::new(0, 0, 200, 200),
                Rect::new(0, 0, 200, 200),
                Edge::Bottom,
                TASKBAR
            )
            .is_none()
        );
    }

    #[test]
    fn merged_urgent_text_and_tiny_percent_fit_without_truncation() {
        for text in [
            "3 个告急",
            "12 个告急",
            "!<1%",
            "!12%",
            "¥4.20",
            "100%",
            "未知",
        ] {
            let needed = estimate_text_width_dip(text);
            let s = summary(vec![cell("DS", text, Some(1), Tone::Red)], 0);
            let layout = layout_on(&s, 96, Edge::Bottom).unwrap();
            let box_ = &layout.cells[0];
            assert!(
                box_.text.width() >= needed,
                "{text}: text {} < needed {needed}",
                box_.text.width()
            );
            // 文本区域与标记、细条互不重叠。
            assert!(box_.text.left >= box_.mark.right);
            assert!(box_.text.right <= box_.card.right);
            assert!(box_.bar.unwrap().left == box_.text.left);
        }
        // 合并告急文案比普通百分比更宽，卡片随之加宽。
        let wide = summary(vec![cell("!", "3 个告急", None, Tone::Red)], 0);
        let narrow = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        let wide = layout_on(&wide, 96, Edge::Bottom).unwrap();
        let narrow = layout_on(&narrow, 96, Edge::Bottom).unwrap();
        assert!(wide.cells[0].card.width() > narrow.cells[0].card.width());
        assert!(wide.cells[0].card.width() > CELL_WIDTH_DIP);

        // 合并告急格在 96 和 144 DPI 下都留足文字区，不截断“3 个告急”。
        let merged = summary(vec![cell("!", "3 个告急", None, Tone::Red)], 0);
        for dpi in [96, 120, 144, 168] {
            let layout = layout_on(&merged, dpi, Edge::Bottom).unwrap();
            let text = layout.cells[0].text.width();
            assert!(text >= scale(62, dpi), "dpi {dpi}: text {text}");
        }
        let auth_failed = summary(vec![cell("OR", "授权失效", None, Tone::Gray)], 0);
        let layout = layout_on(&auth_failed, 96, Edge::Bottom).unwrap();
        assert!(layout.cells[0].text.width() >= estimate_text_width_dip("授权失效"));
    }

    #[test]
    fn folded_chip_fits_its_text() {
        for folded in [1usize, 2, 8] {
            let s = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], folded);
            let layout = layout_on(&s, 96, Edge::Bottom).unwrap();
            let chip = layout.folded.unwrap();
            let needed = estimate_text_width_dip(&format!("+{folded}"));
            assert!(chip.width() >= needed);
        }
    }

    #[test]
    fn bar_fill_handles_zero_tiny_and_full_percentages() {
        assert_eq!(bar_fill_width(68, 0), 0);
        assert_eq!(bar_fill_width(0, 50), 0);
        assert_eq!(bar_fill_width(68, 1), 1);
        assert_eq!(bar_fill_width(68, 50), 34);
        assert_eq!(bar_fill_width(68, 100), 68);
        assert_eq!(bar_fill_width(68, 200), 68);
    }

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
    fn auto_hide_bottom_taskbar_reserves_expanded_band_on_primary_edge() {
        // 实机数据：自动隐藏时工作区等于整屏，任务栏矩形保留完整展开厚度。
        let screen = Rect::new(0, 0, 1707, 960);
        let taskbar = Rect::new(0, 959, 1707, 1007);
        let edge = detect_edge(taskbar, screen).unwrap();
        assert_eq!(edge, Edge::Bottom);
        let thickness = taskbar_thickness(taskbar, edge);
        assert_eq!(thickness, 48);
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("!", "3 个告急", None, Tone::Red),
            ],
            1,
        );
        let placed = layout(&s, 96, screen, screen, edge, thickness).unwrap();
        // 贴在任务栏展开带之上，不遮挡唤起条与系统按钮。
        assert_eq!(placed.window.bottom, screen.bottom - thickness);
        assert_eq!(placed.window.top, 960 - 48 - 38);
        assert!(screen.contains(placed.window));
        assert!(placed.window.bottom <= 912);
        // 居中于主屏可见区域。
        let left_margin = placed.window.left - screen.left;
        let right_margin = screen.right - placed.window.right;
        assert!((left_margin - right_margin).abs() <= 1);
        // 144 DPI 下同样留在展开带之外。
        let scaled = layout(&s, 144, screen, screen, edge, thickness).unwrap();
        assert!(scaled.window.bottom <= 912);
        assert!(screen.contains(scaled.window));
    }

    #[test]
    fn auto_hide_top_left_right_taskbars_reserve_band_and_stay_inside_screen() {
        let screen = Rect::new(0, 0, 1707, 960);
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "12%", Some(12), Tone::Yellow),
            ],
            1,
        );
        // 上边：任务栏滑出屏幕上沿。
        let top_bar = Rect::new(0, -47, 1707, 1);
        let edge = detect_edge(top_bar, screen).unwrap();
        assert_eq!(edge, Edge::Top);
        let thickness = taskbar_thickness(top_bar, edge);
        assert_eq!(thickness, 48);
        let placed = layout(&s, 96, screen, screen, edge, thickness).unwrap();
        assert_eq!(placed.window.top, 48);
        assert!(screen.contains(placed.window));

        // 左边。
        let left_bar = Rect::new(-47, 0, 1, 960);
        let edge = detect_edge(left_bar, screen).unwrap();
        assert_eq!(edge, Edge::Left);
        let thickness = taskbar_thickness(left_bar, edge);
        assert_eq!(thickness, 48);
        let placed = layout(&s, 96, screen, screen, edge, thickness).unwrap();
        assert_eq!(placed.window.left, 48);
        assert!(screen.contains(placed.window));

        // 右边。
        let right_bar = Rect::new(1706, 0, 1754, 960);
        let edge = detect_edge(right_bar, screen).unwrap();
        assert_eq!(edge, Edge::Right);
        let thickness = taskbar_thickness(right_bar, edge);
        assert_eq!(thickness, 48);
        let placed = layout(&s, 96, screen, screen, edge, thickness).unwrap();
        assert_eq!(placed.window.right, screen.right - 48);
        assert!(screen.contains(placed.window));

        // 固定任务栏：摘要贴工作区在任务栏一侧的边缘。
        let docked = Rect::new(0, 1032, 1920, 1080);
        let thickness = taskbar_thickness(docked, Edge::Bottom);
        assert_eq!(thickness, 48);
        let placed = layout(&s, 96, monitor(), work(), Edge::Bottom, thickness).unwrap();
        assert_eq!(placed.window.bottom, work().bottom);
        assert!(work().contains(placed.window));
    }

    #[test]
    fn collapsed_taskbar_without_thickness_falls_back_to_tray() {
        let screen = Rect::new(0, 0, 1707, 960);
        let s = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        let collapsed = Rect::new(0, 960, 1707, 960);
        assert_eq!(taskbar_thickness(collapsed, Edge::Bottom), 0);
        assert!(layout(&s, 96, screen, screen, Edge::Bottom, 0).is_none());
        // 工作区被压缩到放不下摘要时不强行显示。
        assert!(layout(&s, 96, screen, Rect::new(0, 0, 1707, 30), Edge::Bottom, 48).is_none());
    }

    #[test]
    fn summary_without_cells_or_hidden_is_not_shown() {
        let mut hidden = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        hidden.visible = false;
        assert!(!summary_visible(&hidden));
        assert!(!summary_visible(&summary(vec![], 1)));
        assert!(summary_visible(&summary(
            vec![cell("DS", "45%", Some(45), Tone::Green)],
            0
        )));
    }

    #[test]
    fn mark_color_is_fixed_per_mark_and_independent_of_risk() {
        let tone_cells: Vec<SummaryCell> = [Tone::Green, Tone::Yellow, Tone::Red, Tone::Gray]
            .into_iter()
            .map(|tone| cell("DS", "45%", Some(45), tone))
            .collect();
        let colors: Vec<u32> = tone_cells
            .iter()
            .map(|cell| mark_color(&cell.mark))
            .collect();
        assert!(colors.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(mark_color("DS"), mark_color("DS"));
        assert_ne!(mark_color("DS"), CARD_BG);
        assert_ne!(mark_color("DS"), KEY_COLOR);
        // 风险色与身份色分开：同一风险色不决定身份色。
        for color in MARK_PALETTE {
            assert_ne!(color, CARD_BG);
            assert_ne!(color, KEY_COLOR);
            assert_ne!(color, tone_color(Tone::Red));
        }
        assert_eq!(
            MARK_PALETTE
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            MARK_PALETTE.len()
        );
    }

    #[test]
    fn tone_colors_are_distinct_and_visible_on_dark_card() {
        let colors = [
            tone_color(Tone::Green),
            tone_color(Tone::Yellow),
            tone_color(Tone::Red),
            tone_color(Tone::Gray),
        ];
        for (index, color) in colors.iter().enumerate() {
            assert_ne!(*color, CARD_BG);
            assert_ne!(*color, KEY_COLOR);
            for other in colors.iter().skip(index + 1) {
                assert_ne!(color, other);
            }
        }
        assert_ne!(text_color(Tone::Green), CARD_BG);
        assert_ne!(text_color(Tone::Gray), CARD_BG);
        assert_ne!(text_color(Tone::Red), CARD_BG);
        assert_ne!(text_color(Tone::Yellow), CARD_BG);
    }
}
