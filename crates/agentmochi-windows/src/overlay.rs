//! 任务栏摘要覆盖窗：贴靠主屏任务栏工作区边缘的无焦点置顶工具窗。
//!
//! 布局、边判定、全屏判定、细条长度、文本宽度估计、命中测试、悬停提示尺寸和配色
//! 都是纯函数，可离线测试；Win32 部分只读取系统状态、定位、绘制并立即释放 GDI 对象。
//! 窗口过程通过 `Rc` 共享状态，绘制前克隆快照，不在持有 `RefCell` 借用时调用
//! 任何 Win32 接口，避免重入销毁或二次借用。
//!
//! 交互只读内存快照：悬停显示非激活提示，移出即消失；悬停期间冻结窗口位置与目标，
//! 面板刷新不会让卡片在光标下位移。左键打开明细窗，右键弹出原生菜单，所有请求都
//! 投递回托盘消息循环，不在窗口过程里借用后台服务。

use crate::{
    Panel,
    interact::{self, RefreshPlan, Request, Target, View},
    menu,
    tray::post_request,
    wide,
};
use agentmochi_core::{
    model::Provider,
    summary::{GUIDE_MARK, QUIET_DOT_MARK, Summary, SummaryMode, Tone, URGENT_MARK, provider_mark},
};
use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        Arc, BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush,
        DEFAULT_CHARSET, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, DeleteObject, DrawTextW, Ellipse, EndPaint, FW_BOLD, FW_SEMIBOLD, FillRect,
        GetMonitorInfoW, GetStockObject, HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFO, MonitorFromPoint, NULL_BRUSH, PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject,
        SetBkMode, SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, FindWindowW, GWLP_USERDATA, GetClassNameW, GetClientRect,
            GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HMENU, HWND_TOPMOST, IDYES,
            IsZoomed, KillTimer, LWA_COLORKEY, MA_NOACTIVATE, MB_DEFBUTTON2, MB_ICONQUESTION,
            MB_SETFOREGROUND, MB_YESNO, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
            MessageBoxW, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetForegroundWindow, SetLayeredWindowAttributes,
            SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND,
            WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_PAINT,
            WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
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
/// 点阵小环：视觉直径约 16 DIP，命中区 24 DIP，便于鼠标定位。
const DOT_RING_DIP: i32 = 16;
const DOT_HIT_DIP: i32 = 24;
const QUIET_DOT_DIP: i32 = 14;
const QUIET_HIT_DIP: i32 = 24;
/// 轮播切换短暂淡入；定时器只在该短暂过渡期间运行。
const FADE_TIMER_ID: usize = 1;
const FADE_STEP_MS: u32 = 30;
const FADE_DURATION_MS: u64 = 160;

// 悬停提示尺寸，同样以 96 DPI 逻辑像素给出。
const TIP_PAD_DIP: i32 = 8;
const TIP_LINE_DIP: i32 = 18;
const TIP_MIN_WIDTH_DIP: i32 = 72;
const TIP_MAX_WIDTH_DIP: i32 = 320;
const TIP_GAP_DIP: i32 = 2;
const TIP_RADIUS_DIP: i32 = 6;

// 摘要窗右键菜单命令编号。
const ID_REFRESH: u32 = 101;
const ID_PIN: u32 = 102;
const ID_SLOTS_TWO: u32 = 103;
const ID_SLOTS_THREE: u32 = 104;
const ID_URGENT: u32 = 105;
const ID_HIDE: u32 = 106;
const ID_OVERVIEW: u32 = 107;
const ID_EXIT: u32 = 108;
const ID_SETTINGS: u32 = 109;
const ID_MODE_BASE: u32 = 200;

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

pub(crate) fn normalize_dpi(dpi: u32) -> u32 {
    if dpi == 0 { 96 } else { dpi.clamp(72, 480) }
}

pub(crate) fn scale(value: i32, dpi: u32) -> i32 {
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
#[cfg(test)]
pub fn layout(
    summary: &Summary,
    dpi: u32,
    monitor: Rect,
    work: Rect,
    edge: Edge,
    thickness: i32,
) -> Option<Layout> {
    layout_for_mode(
        summary,
        SummaryMode::Smart,
        dpi,
        monitor,
        work,
        edge,
        thickness,
    )
}

/// 按显示模式计算布局：安静圆点、点阵小环与普通卡片使用不同命中区，
/// 但都贴靠任务栏工作区边缘并留在安全可见范围内。
pub fn layout_for_mode(
    summary: &Summary,
    mode: SummaryMode,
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
    if mode == SummaryMode::Ball {
        // Stay on the work-area side of the taskbar, never on Explorer controls.
        let mut work = work;
        match edge {
            Edge::Bottom => work.bottom = work.bottom.min(monitor.bottom - thickness),
            Edge::Top => work.top = work.top.max(monitor.top + thickness),
            Edge::Left => work.left = work.left.max(monitor.left + thickness),
            Edge::Right => work.right = work.right.min(monitor.right - thickness),
        }
        let size = scale(36, dpi);
        let gap = scale(8, dpi);
        let x = if edge == Edge::Left {
            work.left + gap
        } else {
            work.right - size - gap
        };
        let y = if edge == Edge::Top {
            work.top + gap
        } else {
            work.bottom - size - gap
        };
        let card = Rect::new(x, y, x + size, y + size);
        if !work.contains(card) || !monitor.contains(card) || summary.cells.len() != 1 {
            return None;
        }
        return Some(Layout {
            window: card,
            cells: vec![CellBox {
                card,
                mark: card,
                text: card,
                bar: None,
            }],
            folded: None,
        });
    }
    let quiet_dot = mode == SummaryMode::Quiet
        && summary.cells.len() == 1
        && summary.cells[0].mark == QUIET_DOT_MARK;
    let dot_matrix = mode == SummaryMode::DotMatrix;
    let (card_h, widths, folded_width) = if quiet_dot {
        let hit = scale(QUIET_HIT_DIP, dpi);
        (hit, vec![hit], None)
    } else if dot_matrix {
        let hit = scale(DOT_HIT_DIP, dpi);
        (hit, vec![hit; summary.cells.len()], None)
    } else {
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
        (scale(CARD_HEIGHT_DIP, dpi), widths, folded)
    };
    let folded = folded_width;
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
        if quiet_dot || dot_matrix {
            let visual = scale(
                if quiet_dot {
                    QUIET_DOT_DIP
                } else {
                    DOT_RING_DIP
                },
                dpi,
            );
            let left = card.left + (card.width() - visual) / 2;
            let top = card.top + (card.height() - visual) / 2;
            let visual_rect = Rect::new(left, top, left + visual, top + visual);
            cells.push(CellBox {
                card,
                mark: visual_rect,
                text: card,
                bar: None,
            });
            continue;
        }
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

/// 客户端坐标命中的摘要元素。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// 第几个摘要格。
    Cell(usize),
    /// `+N` 折叠入口。
    Folded,
    /// 卡片之间的空隙或圆角透明区。
    None,
}

/// 纯函数：按布局做命中测试，坐标是窗口客户端坐标，布局矩形是屏幕坐标。
pub fn hit_test(layout: &Layout, x: i32, y: i32) -> Hit {
    let screen_x = layout.window.left + x;
    let screen_y = layout.window.top + y;
    let point = Rect::new(screen_x, screen_y, screen_x + 1, screen_y + 1);
    for (index, cell) in layout.cells.iter().enumerate() {
        if cell.card.contains(point) {
            return Hit::Cell(index);
        }
    }
    match layout.folded {
        Some(folded) if folded.contains(point) => Hit::Folded,
        _ => Hit::None,
    }
}

/// 纯函数：悬停提示的像素尺寸，随 DPI 缩放并限制最大宽度。
pub fn tooltip_layout(lines: &[String], dpi: u32) -> (i32, i32) {
    let widest = lines
        .iter()
        .map(|line| estimate_text_width_dip(line))
        .max()
        .unwrap_or(0);
    let width_dip = (widest + TIP_PAD_DIP * 2).clamp(TIP_MIN_WIDTH_DIP, TIP_MAX_WIDTH_DIP);
    let height_dip = TIP_PAD_DIP * 2 + TIP_LINE_DIP * lines.len() as i32;
    (scale(width_dip, dpi), scale(height_dip, dpi))
}

/// 纯函数：悬停提示优先贴在卡片上方，放不下时改到下方，并夹在屏幕可见范围内。
pub fn tooltip_position(anchor: Rect, size: (i32, i32), screen: Rect) -> Rect {
    let (width, height) = size;
    let gap = scale(TIP_GAP_DIP, 96);
    let max_left = (screen.right - width).max(screen.left);
    let left = (anchor.left + (anchor.width() - width) / 2).clamp(screen.left, max_left);
    let above = anchor.top - height - gap;
    let top = if above >= screen.top {
        above
    } else {
        (anchor.bottom + gap)
            .max(screen.top)
            .min((screen.bottom - height).max(screen.top))
    };
    Rect::new(left, top, left + width, top + height)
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

/// 轮播淡入进度：0 为起始、1 为完全显示；非法或零时长立即完成。
pub fn fade_progress(elapsed_ms: u64, duration_ms: u64) -> f32 {
    if duration_ms == 0 {
        return 1.0;
    }
    (elapsed_ms.min(duration_ms) as f32 / duration_ms as f32).clamp(0.0, 1.0)
}

/// 在两个 0x00BBGGRR 颜色之间按进度线性混合。
pub fn blend_color(from: u32, to: u32, progress: f32) -> u32 {
    let progress = progress.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = (from >> shift) & 0xFF;
        let b = (to >> shift) & 0xFF;
        let value = (a as f32 + (b as f32 - a as f32) * progress).round() as u32;
        value.min(0xFF) << shift
    };
    mix(0) | mix(8) | mix(16)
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
pub(crate) struct MonitorInfo {
    pub(crate) monitor: Rect,
    pub(crate) work: Rect,
}

enum Placement {
    /// 布局与所在屏幕矩形。
    Show(Layout, Rect),
    Hide,
    Unavailable,
}

fn place(summary: &Summary, mode: SummaryMode, dpi: u32) -> Placement {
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
    if mode == SummaryMode::Ball
        && (thickness < scale(16, dpi)
            || !monitor.monitor.contains(taskbar)
            || unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(FindWindowW(
                    wide("AgentMochiDashboard").as_ptr(),
                    null(),
                )) != 0
            }
            || !unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(FindWindowW(
                    wide("Shell_TrayWnd").as_ptr(),
                    null(),
                )) != 0
            })
    {
        return Placement::Hide;
    }
    match layout_for_mode(
        summary,
        mode,
        dpi,
        monitor.monitor,
        monitor.work,
        edge,
        thickness,
    ) {
        Some(layout) => Placement::Show(layout, monitor.monitor),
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

pub(crate) fn primary_monitor() -> Option<MonitorInfo> {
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

/// 供提醒抑制使用：前台窗口是否盖满主屏（排除最大化与 Shell 窗口）。
pub(crate) fn desktop_fullscreen() -> bool {
    primary_monitor()
        .map(|info| fullscreen_foreground(info.monitor))
        .unwrap_or(false)
}

#[derive(Clone)]
struct State {
    summary: Summary,
    layout: Option<Layout>,
    dpi: u32,
    shown: bool,
    panel: Panel,
    mode: SummaryMode,
    /// 光标在窗口内；悬停期间冻结位置与目标，避免卡片在光标下位移。
    inside: bool,
    hover: Option<Target>,
    /// 摘要窗所在屏幕矩形，用于把悬停提示夹在可见范围内。
    screen: Rect,
    /// 轮播淡出和淡入各自的起点，未变化的告急格保持可见。
    fade_start: Option<Instant>,
    fade_other: Summary,
    fading_out: bool,
    /// 置顶格拖动状态：记录按下位置与服务，移出阈值后才算拖动。
    drag: Option<DragState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DragState {
    start_x: i32,
    start_y: i32,
    provider: Provider,
    moved: bool,
}

struct Shared {
    state: RefCell<State>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    tooltip: Option<Rc<Tooltip>>,
}

/// 覆盖窗；由托盘运行时持有并在退出时销毁。
pub struct Overlay {
    hwnd: HWND,
    shared: Rc<Shared>,
}

impl Overlay {
    /// 创建隐藏的覆盖窗；创建或透明设置失败时返回 `None`，托盘仍可独立工作并提示。
    pub fn create(tray_hwnd: HWND, requests: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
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
                // 不加 WS_EX_TRANSPARENT：摘要格要接收左键和右键；颜色键仍让间隙穿透。
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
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
                panel: Panel::default(),
                mode: SummaryMode::Smart,
                inside: false,
                hover: None,
                screen: Rect::default(),
                fade_start: None,
                fade_other: Summary::default(),
                fading_out: false,
                drag: None,
            }),
            tray_hwnd,
            requests,
            tooltip: Tooltip::create(),
        });
        let overlay = Rc::new(Self { hwnd, shared });
        unsafe {
            // 窗口自己持有一份强引用：菜单、确认框重入期间即使托盘销毁覆盖窗，
            // 窗口过程访问的共享状态也不会提前释放。
            let raw = Rc::into_raw(Rc::clone(&overlay.shared));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        }
        Some(overlay)
    }

    /// 按最新摘要与系统状态刷新；返回是否需要托盘提示（定位或设置窗口失败）。
    pub fn refresh(&self, summary: &Summary, panel: &Panel) -> bool {
        let dpi = self.dpi();
        let mode = panel.preferences.mode;
        let placement = place(summary, mode, dpi);
        let previous_mode = self.shared.state.borrow().mode;
        let mode_changed = previous_mode != mode;
        // 悬停期间冻结整份快照与位置：不换格也不换账号，避免与原布局和提示错位。
        // 隐藏、全屏或找不到安全位置优先，仍按常规路径清空悬停并隐藏。
        if matches!(placement, Placement::Show(..)) && self.frozen() && !mode_changed {
            return false;
        }
        let hint = matches!(placement, Placement::Unavailable);
        let (repaint, reposition, visibility_changed, start_fade, stop_fade, mode_changed) = {
            let mut state = self.shared.state.borrow_mut();
            let visible = matches!(placement, Placement::Show(..));
            let new_layout = match &placement {
                Placement::Show(layout, _) => Some(layout.clone()),
                _ => None,
            };
            let mode_changed = state.mode != mode;
            // 摘要格内容或位置变化才重排重绘；面板里的倒计时等读数只更新内存。
            let repaint = state.summary != *summary;
            let reposition = state.layout != new_layout;
            let visibility_changed = state.shown != visible;
            let cells_changed = state.summary.cells != summary.cells;
            // Keep the old layout and hit targets until the old page has faded.
            // A timer requests a second refresh at the swap point.
            if visible
                && state.shown
                && !mode_changed
                && mode == SummaryMode::Carousel
                && cells_changed
            {
                if !state.fading_out {
                    if unsafe { SetTimer(self.hwnd, FADE_TIMER_ID, FADE_STEP_MS, None) } != 0 {
                        state.fade_other = summary.clone();
                        state.fading_out = true;
                        state.fade_start = Some(Instant::now());
                        return false;
                    }
                } else if state.fade_start.is_some() {
                    return false;
                }
            }
            if state.fading_out {
                state.fading_out = false;
                state.fade_start = None;
            }
            if repaint || reposition || visibility_changed || mode_changed {
                if cells_changed && mode == SummaryMode::Carousel {
                    state.fade_other = state.summary.clone();
                }
                state.summary = summary.clone();
                state.layout = new_layout;
                state.shown = visible;
                state.dpi = dpi;
                state.mode = mode;
                if let Placement::Show(_, screen) = &placement {
                    state.screen = *screen;
                }
                if mode_changed {
                    state.inside = false;
                    state.hover = None;
                }
            }
            let start_fade = visible
                && mode == SummaryMode::Carousel
                && cells_changed
                && !summary.cells.is_empty();
            if start_fade {
                state.fade_start = Some(Instant::now());
            } else if mode != SummaryMode::Carousel || !visible {
                state.fade_start = None;
            }
            let stop_fade = !start_fade
                && (state.fade_start.is_none() || mode != SummaryMode::Carousel || !visible);
            if state.panel != *panel {
                state.panel = panel.clone();
            }
            (
                repaint,
                reposition,
                visibility_changed,
                start_fade,
                stop_fade,
                mode_changed,
            )
        };
        if mode_changed {
            self.hide_tooltip();
        }
        if mode_changed && (previous_mode == SummaryMode::Ball || mode == SummaryMode::Ball) {
            // Switching from colour-key transparency to per-pixel alpha requires resetting WS_EX_LAYERED.
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    GWL_EXSTYLE, GetWindowLongW, SetWindowLongW,
                };
                let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED as i32));
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, style);
                if mode != SummaryMode::Ball {
                    SetLayeredWindowAttributes(self.hwnd, KEY_COLOR, 255, LWA_COLORKEY);
                }
            }
        }
        if start_fade {
            unsafe {
                if SetTimer(self.hwnd, FADE_TIMER_ID, FADE_STEP_MS, None) == 0 {
                    self.shared.state.borrow_mut().fade_start = None;
                }
            }
        } else if stop_fade {
            unsafe {
                KillTimer(self.hwnd, FADE_TIMER_ID);
            }
        }
        match placement {
            Placement::Show(layout, _) => {
                if reposition || visibility_changed {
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
                }
                if mode == SummaryMode::Ball
                    && (reposition || repaint || visibility_changed || mode_changed)
                {
                    let side = layout.window.width();
                    if !crate::icon::orb(summary.cells.first(), side as u32).is_ok_and(|pixels| {
                        crate::character_window::present_orb(self.hwnd, side, &pixels)
                    }) {
                        self.hide();
                        return true;
                    }
                }
                if visibility_changed {
                    unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                }
                if mode != SummaryMode::Ball && (repaint || reposition) {
                    unsafe { InvalidateRect(self.hwnd, null(), 0) };
                }
                false
            }
            Placement::Hide | Placement::Unavailable => {
                self.hide_tooltip();
                if visibility_changed {
                    self.hide();
                }
                hint
            }
        }
    }

    fn frozen(&self) -> bool {
        let state = self.shared.state.borrow();
        state.inside && state.shown
    }

    fn hide_tooltip(&self) {
        if let Some(tooltip) = &self.shared.tooltip {
            tooltip.hide();
        }
    }

    fn hide(&self) {
        let (was_inside, mode, was_dragging) = {
            let state = self.shared.state.borrow();
            (state.inside, state.mode, state.drag.is_some())
        };
        if was_dragging {
            unsafe {
                ReleaseCapture();
            }
        }
        if was_inside && mode == SummaryMode::Carousel {
            post_request(
                self.shared.tray_hwnd,
                &self.shared.requests,
                Request::Action(crate::Action::CarouselPause(false)),
            );
        }
        {
            let mut state = self.shared.state.borrow_mut();
            state.shown = false;
            state.layout = None;
            state.inside = false;
            state.hover = None;
            state.fade_start = None;
            state.fading_out = false;
            state.drag = None;
        }
        unsafe {
            KillTimer(self.hwnd, FADE_TIMER_ID);
        }
        self.hide_tooltip();
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// 先清除 userdata 再销毁窗口，随后由调用方释放本结构。
    pub fn destroy(&self) {
        unsafe {
            KillTimer(self.hwnd, FADE_TIMER_ID);
        }
        // WM_DESTROY 里释放窗口持有的强引用并清空 userdata。
        unsafe { DestroyWindow(self.hwnd) };
        if let Some(tooltip) = &self.shared.tooltip {
            tooltip.destroy();
        }
    }

    fn dpi(&self) -> u32 {
        normalize_dpi(unsafe { GetDpiForWindow(self.hwnd) })
    }
}

/// 悬停提示窗：无激活、点击穿透的置顶分层窗，只绘制内存快照。
struct Tooltip {
    hwnd: HWND,
    state: Rc<RefCell<TipState>>,
}

#[derive(Clone, Default)]
struct TipState {
    lines: Vec<String>,
    dpi: u32,
    anchor: Option<Rect>,
    visible: bool,
}

impl Tooltip {
    fn create() -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let class_name = wide(TIP_CLASS_NAME);
        let window_name = wide(TIP_WINDOW_TITLE);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tip_wnd_proc),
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
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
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
        if unsafe { SetLayeredWindowAttributes(hwnd, KEY_COLOR, 255, LWA_COLORKEY) } == 0 {
            unsafe { DestroyWindow(hwnd) };
            return None;
        }
        let state = Rc::new(RefCell::new(TipState::default()));
        let tooltip = Rc::new(Self { hwnd, state });
        unsafe {
            // 同覆盖窗：提示窗自己持有一份强引用，WM_DESTROY 时释放。
            let raw = Rc::into_raw(Rc::clone(&tooltip.state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
        }
        Some(tooltip)
    }

    /// 同一目标与同一内容不重复定位，避免提示在光标旁抖动。
    fn show(&self, anchor: Rect, lines: Vec<String>, dpi: u32, screen: Rect) {
        if lines.is_empty() {
            self.hide();
            return;
        }
        let (rect, changed) = {
            let mut state = self.state.borrow_mut();
            if state.visible
                && state.anchor == Some(anchor)
                && state.lines == lines
                && state.dpi == dpi
            {
                return;
            }
            let rect = tooltip_position(anchor, tooltip_layout(&lines, dpi), screen);
            let changed = state.lines != lines || state.dpi != dpi;
            state.lines = lines;
            state.dpi = dpi;
            state.anchor = Some(anchor);
            state.visible = true;
            (rect, changed)
        };
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            if changed {
                InvalidateRect(self.hwnd, null(), 0);
            }
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    fn hide(&self) {
        let was_visible = {
            let mut state = self.state.borrow_mut();
            let was_visible = state.visible;
            state.visible = false;
            state.anchor = None;
            was_visible
        };
        if was_visible {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    fn destroy(&self) {
        unsafe { DestroyWindow(self.hwnd) };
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

fn tip_strong(hwnd: HWND) -> Option<Rc<RefCell<TipState>>> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TipState> };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

fn release_tip(hwnd: HWND) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TipState> };
    if ptr.is_null() {
        return;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Rc::from_raw(ptr));
    }
}

unsafe extern "system" fn tip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(state) = tip_strong(hwnd) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    match msg {
        WM_PAINT => {
            // 先克隆快照再绘制，不在 Win32 调用期间持有借用。
            let snapshot = state.borrow().clone();
            unsafe { paint_tip(hwnd, &snapshot) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_CLOSE => 0,
        WM_DESTROY => {
            release_tip(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn paint_tip(hwnd: HWND, state: &TipState) {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_null() {
        return;
    }
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut client) };
    let rect = Rect::new(0, 0, client.right, client.bottom);
    let dpi = normalize_dpi(state.dpi);
    let pad = scale(TIP_PAD_DIP, dpi);
    let line_height = scale(TIP_LINE_DIP, dpi);
    let radius = scale(TIP_RADIUS_DIP, dpi);
    unsafe {
        fill_solid(hdc, rect, KEY_COLOR);
        fill_round(hdc, rect, radius, CARD_BG, CARD_BORDER);
        let font = create_font(scale(TEXT_FONT_DIP, dpi), 400);
        if !font.is_null() {
            for (index, line) in state.lines.iter().enumerate() {
                let top = rect.top + pad + line_height * index as i32;
                let line_rect =
                    Rect::new(rect.left + pad, top, rect.right - pad, top + line_height);
                let color = if index == 0 { TEXT_BRIGHT } else { TEXT_MUTED };
                draw_text(
                    hdc,
                    font,
                    line_rect,
                    line,
                    color,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            DeleteObject(font);
        }
        EndPaint(hwnd, &ps);
    }
}

fn point_from(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

/// 客户端坐标命中的摘要元素；只按格标记识别，不记住行号。
fn target_at(state: &State, layout: &Layout, x: i32, y: i32) -> Target {
    match hit_test(layout, x, y) {
        Hit::Cell(index) => state
            .summary
            .cells
            .get(index)
            .map(|cell| Target::Cell(cell.mark.clone()))
            .unwrap_or(Target::None),
        Hit::Folded => Target::Folded,
        Hit::None => Target::None,
    }
}

fn pinned_provider_at(state: &State, layout: &Layout, x: i32, y: i32) -> Option<Provider> {
    let Hit::Cell(index) = hit_test(layout, x, y) else {
        return None;
    };
    let mark = state.summary.cells.get(index)?.mark.as_str();
    let provider = state
        .panel
        .rows
        .iter()
        .find(|row| provider_mark(row.account.provider) == mark)
        .map(|row| row.account.provider)?;
    state
        .panel
        .preferences
        .pins
        .contains(&provider)
        .then_some(provider)
}

/// 悬停提示的锚点：布局矩形本身就是屏幕坐标。
fn anchor_rect(state: &State, target: &Target) -> Rect {
    let Some(layout) = state.layout.as_ref() else {
        return Rect::default();
    };
    match target {
        Target::Cell(mark) => state
            .summary
            .cells
            .iter()
            .position(|cell| cell.mark == *mark)
            .and_then(|index| layout.cells.get(index))
            .map(|cell| cell.card)
            .unwrap_or_default(),
        Target::Folded => layout.folded.unwrap_or_default(),
        Target::None => Rect::default(),
    }
}

unsafe fn handle_mouse_move(hwnd: HWND, shared: &Shared, lparam: LPARAM) {
    // 要求离开通知，悬停提示在光标移出后消失。
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut track) };
    let (x, y) = point_from(lparam);
    let (target, anchor, panel, summary, dpi, screen) = {
        let state = shared.state.borrow();
        let target = state
            .layout
            .as_ref()
            .map(|layout| target_at(&state, layout, x, y))
            .unwrap_or(Target::None);
        let anchor = anchor_rect(&state, &target);
        (
            target,
            anchor,
            state.panel.clone(),
            state.summary.clone(),
            state.dpi,
            state.screen,
        )
    };
    let (was_inside, mode) = {
        let mut state = shared.state.borrow_mut();
        let was_inside = state.inside;
        state.inside = true;
        if state.fading_out {
            state.fading_out = false;
            state.fade_start = None;
            unsafe {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        state.hover = (target != Target::None).then(|| target.clone());
        (was_inside, state.mode)
    };
    if !was_inside && mode == SummaryMode::Carousel {
        post_request(
            shared.tray_hwnd,
            &shared.requests,
            Request::Action(crate::Action::CarouselPause(true)),
        );
    }
    let Some(tooltip) = shared.tooltip.as_ref() else {
        return;
    };
    if target == Target::None {
        tooltip.hide();
        return;
    }
    let rows = interact::target_rows(&panel, &summary, &target);
    let title = interact::target_title(&panel, &summary, &target);
    let lines = interact::tooltip_lines(&panel, &title, &rows);
    tooltip.show(anchor, lines, dpi, screen);
}

/// 光标离开摘要窗：提示消失，并让托盘按最新摘要重新定位（悬停期间位置是冻结的）。
fn clear_hover(shared: &Shared) {
    let mode = {
        let mut state = shared.state.borrow_mut();
        state.inside = false;
        state.hover = None;
        state.mode
    };
    if let Some(tooltip) = shared.tooltip.as_ref() {
        tooltip.hide();
    }
    if mode == SummaryMode::Carousel {
        post_request(
            shared.tray_hwnd,
            &shared.requests,
            Request::Action(crate::Action::CarouselPause(false)),
        );
    }
    post_request(shared.tray_hwnd, &shared.requests, Request::Relayout);
}

unsafe fn handle_left_click(shared: &Shared, lparam: LPARAM) {
    let (x, y) = point_from(lparam);
    let request = {
        let state = shared.state.borrow();
        let Some(layout) = state.layout.as_ref() else {
            return;
        };
        let target = target_at(&state, layout, x, y);
        interact::target_view(&state.panel, &state.summary, &target).map(Request::Open)
    };
    if let Some(request) = request {
        post_request(shared.tray_hwnd, &shared.requests, request);
    }
}

unsafe fn handle_left_down(hwnd: HWND, shared: &Shared, lparam: LPARAM) {
    let (x, y) = point_from(lparam);
    let mut state = shared.state.borrow_mut();
    let Some(layout) = state.layout.as_ref() else {
        return;
    };
    if let Some(provider) = pinned_provider_at(&state, layout, x, y) {
        state.drag = Some(DragState {
            start_x: x,
            start_y: y,
            provider,
            moved: false,
        });
        unsafe {
            SetCapture(hwnd);
        }
    }
}

unsafe fn handle_left_up(shared: &Shared, lparam: LPARAM) {
    let (x, y) = point_from(lparam);
    let (drag, target_provider, pins) = {
        let mut state = shared.state.borrow_mut();
        let drag = state.drag.take();
        let target_provider = drag.and_then(|drag| {
            if drag.moved {
                state
                    .layout
                    .as_ref()
                    .and_then(|layout| pinned_provider_at(&state, layout, x, y))
            } else {
                None
            }
        });
        (drag, target_provider, state.panel.preferences.pins.clone())
    };
    if drag.is_some() {
        unsafe {
            ReleaseCapture();
        }
    }
    if let Some(drag) = drag
        && drag.moved
    {
        if let Some(target) = target_provider
            && target != drag.provider
            && let Some(order) =
                agentmochi_core::summary::reorder_pins(&pins, drag.provider, target)
        {
            post_request(
                shared.tray_hwnd,
                &shared.requests,
                Request::Action(crate::Action::ReorderPins(order)),
            );
        }
        return;
    }
    unsafe { handle_left_click(shared, lparam) };
}

unsafe fn append_menu(menu: HMENU, flags: u32, id: u32, label: &str) {
    let label = wide(&menu::escape_menu_label(label));
    unsafe {
        AppendMenuW(menu, flags, id as usize, label.as_ptr());
    }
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

/// 刷新入口按菜单打开时锁定的计划执行：确认后才派发面板里的原始账号，
/// 并打开该账号明细，让刷新结果与 notice 直接可见。
fn confirm_refresh(hwnd: HWND, plan: RefreshPlan) -> Vec<Request> {
    match plan {
        RefreshPlan::None => Vec::new(),
        RefreshPlan::Single(row) => {
            let Some(prompt) = row.confirmation.clone() else {
                return Vec::new();
            };
            if !confirm(hwnd, "刷新账号", &prompt) {
                return Vec::new();
            }
            let Some(action) = interact::refresh_action(&row) else {
                return Vec::new();
            };
            vec![
                Request::Action(action),
                Request::Open(View::Account(row.account.id)),
            ]
        }
        RefreshPlan::Group(view, _) => vec![Request::Open(view)],
    }
}

fn single_request(request: Option<Request>) -> Vec<Request> {
    request.into_iter().collect()
}

unsafe fn handle_right_click(hwnd: HWND, shared: &Shared, lparam: LPARAM) {
    // 命中用 WM_RBUTTONUP 的客户区坐标，屏幕位置再加窗口原点，不依赖光标位置。
    let (x, y) = point_from(lparam);
    // 菜单打开时锁定目标、面板快照与刷新计划，之后面板更新也不会刷错账号。
    let (target, panel, summary, menu_x, menu_y) = {
        let state = shared.state.borrow();
        let Some(layout) = state.layout.as_ref() else {
            return;
        };
        let target = target_at(&state, layout, x, y);
        (
            target,
            state.panel.clone(),
            state.summary.clone(),
            layout.window.left + x,
            layout.window.top + y,
        )
    };
    let model = menu::context(&target, &panel, &summary);
    let plan = interact::refresh_plan(&panel, &summary, &target);
    let hmenu = unsafe { CreatePopupMenu() };
    if hmenu.is_null() {
        return;
    }
    let checked = |on: bool| {
        if on {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        }
    };
    unsafe {
        if let Some(label) = &model.refresh_label {
            append_menu(hmenu, MF_STRING, ID_REFRESH, label);
        }
        if let Some(label) = &model.pin_label {
            let mut flags = checked(model.pin_checked);
            if !model.pin_enabled {
                flags |= MF_GRAYED;
            }
            append_menu(hmenu, flags, ID_PIN, label);
        }
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        let mode_menu = CreatePopupMenu();
        if !mode_menu.is_null() {
            for (index, mode) in SummaryMode::ALL.into_iter().enumerate() {
                append_menu(
                    mode_menu,
                    checked(model.mode == mode),
                    ID_MODE_BASE + index as u32,
                    menu::mode_label(panel.language, mode),
                );
            }
            let title = wide(model.mode_title);
            AppendMenuW(
                hmenu,
                MF_POPUP | MF_STRING,
                mode_menu as usize,
                title.as_ptr(),
            );
        }
        append_menu(
            hmenu,
            checked(model.slots == 2),
            ID_SLOTS_TWO,
            menu::SLOTS_TWO_LABEL,
        );
        append_menu(
            hmenu,
            checked(model.slots == 3),
            ID_SLOTS_THREE,
            menu::SLOTS_THREE_LABEL,
        );
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        append_menu(
            hmenu,
            checked(model.urgent_first),
            ID_URGENT,
            menu::URGENT_FIRST_LABEL,
        );
        append_menu(hmenu, MF_STRING, ID_HIDE, model.hide);
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        append_menu(hmenu, MF_STRING, ID_OVERVIEW, model.overview);
        append_menu(hmenu, MF_STRING, ID_SETTINGS, model.settings);
        append_menu(hmenu, MF_STRING, ID_EXIT, model.exit);
        SetForegroundWindow(hwnd);
    }
    let command = unsafe {
        TrackPopupMenuEx(
            hmenu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
            menu_x,
            menu_y,
            hwnd,
            null(),
        )
    } as u32;
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);
    }
    let requests = match command {
        ID_REFRESH => confirm_refresh(hwnd, plan),
        ID_PIN => single_request(model.request(menu::ContextCommand::Pin)),
        ID_SLOTS_TWO => single_request(model.request(menu::ContextCommand::Slots(2))),
        ID_SLOTS_THREE => single_request(model.request(menu::ContextCommand::Slots(3))),
        ID_URGENT => {
            single_request(model.request(menu::ContextCommand::Urgent(!model.urgent_first)))
        }
        ID_HIDE => single_request(model.request(menu::ContextCommand::Hide)),
        ID_OVERVIEW => single_request(model.request(menu::ContextCommand::Overview)),
        ID_SETTINGS => single_request(model.request(menu::ContextCommand::Settings)),
        ID_EXIT => single_request(model.request(menu::ContextCommand::Exit)),
        command
            if (ID_MODE_BASE..ID_MODE_BASE + SummaryMode::ALL.len() as u32).contains(&command) =>
        {
            let mode = SummaryMode::ALL[(command - ID_MODE_BASE) as usize];
            single_request(model.request(menu::ContextCommand::Mode(mode)))
        }
        _ => Vec::new(),
    };
    for request in requests {
        post_request(shared.tray_hwnd, &shared.requests, request);
    }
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
        WM_PAINT => {
            // 先克隆快照再绘制，不在 Win32 调用期间持有借用。
            let snapshot = shared.state.borrow().clone();
            unsafe { paint(hwnd, &snapshot) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let (x, y) = point_from(lparam);
            let dragging = {
                let mut state = shared.state.borrow_mut();
                let threshold = scale(4, state.dpi);
                if let Some(drag) = state.drag.as_mut() {
                    if (x - drag.start_x).abs() > threshold || (y - drag.start_y).abs() > threshold
                    {
                        drag.moved = true;
                    }
                    true
                } else {
                    false
                }
            };
            if !dragging {
                unsafe { handle_mouse_move(hwnd, &shared, lparam) };
            }
            0
        }
        WM_MOUSELEAVE_MSG => {
            clear_hover(&shared);
            0
        }
        WM_LBUTTONUP | WM_RBUTTONUP if shared.state.borrow().mode == SummaryMode::Ball => {
            unsafe {
                PostMessageW(
                    shared.tray_hwnd,
                    crate::tray::CALLBACK_MESSAGE,
                    1,
                    msg as isize,
                );
            }
            0
        }
        WM_LBUTTONDOWN if shared.state.borrow().mode == SummaryMode::Ball => 0,
        WM_LBUTTONDOWN => {
            unsafe { handle_left_down(hwnd, &shared, lparam) };
            0
        }
        WM_LBUTTONUP => {
            unsafe { handle_left_up(&shared, lparam) };
            0
        }
        WM_RBUTTONUP => {
            unsafe { handle_right_click(hwnd, &shared, lparam) };
            0
        }
        WM_TIMER if wparam == FADE_TIMER_ID => {
            let done = {
                let mut state = shared.state.borrow_mut();
                let done = state
                    .fade_start
                    .map(|start| start.elapsed().as_millis() as u64 >= FADE_DURATION_MS)
                    .unwrap_or(true);
                if done {
                    state.fade_start = None;
                }
                done
            };
            if done {
                unsafe {
                    KillTimer(hwnd, FADE_TIMER_ID);
                }
                if shared.state.borrow().fading_out {
                    post_request(shared.tray_hwnd, &shared.requests, Request::Relayout);
                }
            }
            unsafe {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        // 忽略关闭请求，避免摘要窗被外部关闭后永久消失。
        WM_CLOSE => 0,
        WM_DESTROY => {
            release_shared(hwnd);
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
    if state.mode == SummaryMode::Ball {
        unsafe { EndPaint(hwnd, &ps) };
        return;
    }
    let origin = layout.window;
    let client = Rect::new(0, 0, origin.width(), origin.height());
    let dpi = state.dpi;
    let radius = scale(CARD_RADIUS_DIP, dpi);
    let badge_radius = scale(BADGE_RADIUS_DIP, dpi);
    let progress = state
        .fade_start
        .map(|start| fade_progress(start.elapsed().as_millis() as u64, FADE_DURATION_MS))
        .unwrap_or(1.0);
    let progress = if state.fading_out && !state.inside {
        1.0 - progress
    } else {
        progress
    };
    let mix = |target: u32| blend_color(CARD_BG, target, progress);
    unsafe {
        fill_solid(hdc, client, KEY_COLOR);
        let text_font = create_font(scale(TEXT_FONT_DIP, dpi), FW_SEMIBOLD);
        let mark_font = create_font(scale(MARK_FONT_DIP, dpi), FW_BOLD);
        for (i, (cell, cell_box)) in state
            .summary
            .cells
            .iter()
            .zip(layout.cells.iter())
            .enumerate()
        {
            let unchanged = state.fade_other.cells.get(i) == Some(cell);
            let mix = |target: u32| {
                if unchanged {
                    target
                } else {
                    blend_color(CARD_BG, target, progress)
                }
            };
            let card = cell_box.card.offset(origin.left, origin.top);
            if state.mode == SummaryMode::Quiet && cell.mark == QUIET_DOT_MARK {
                let dot = cell_box.mark.offset(origin.left, origin.top);
                let color = mix(tone_color(cell.tone));
                fill_round(hdc, dot, dot.width().max(1), color, color);
                continue;
            }
            if state.mode == SummaryMode::DotMatrix {
                let ring = cell_box.mark.offset(origin.left, origin.top);
                if cell.mark == URGENT_MARK {
                    fill_round(
                        hdc,
                        card,
                        card.width(),
                        tone_color(cell.tone),
                        tone_color(cell.tone),
                    );
                    if !mark_font.is_null() {
                        let count = cell.text.split_whitespace().next().unwrap_or("!");
                        draw_text(
                            hdc,
                            mark_font,
                            card,
                            count,
                            BADGE_TEXT,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    continue;
                }
                draw_ring(
                    hdc,
                    ring,
                    cell.percent,
                    mix(BAR_TRACK),
                    mix(tone_color(cell.tone)),
                    dpi,
                );
                // A balance has no denominator. Show its state without inventing a percentage.
                if (cell.percent.is_none() && cell.tone != Tone::Gray) || cell.percent == Some(0) {
                    let d = scale(6, dpi);
                    let x = ring.left + (ring.width() - d) / 2;
                    let y = ring.top + (ring.height() - d) / 2;
                    let color = tone_color(cell.tone);
                    fill_round(hdc, Rect::new(x, y, x + d, y + d), d, color, color);
                }
                continue;
            }
            fill_round(hdc, card, radius, CARD_BG, mix(CARD_BORDER));
            let mark = cell_box.mark.offset(origin.left, origin.top);
            let guide = cell.mark == GUIDE_MARK;
            let badge = if guide {
                mix(FOLDED_BG)
            } else {
                mix(mark_color(&cell.mark))
            };
            fill_round(hdc, mark, badge_radius, badge, badge);
            if !mark_font.is_null() {
                let mark_text = if guide { "?" } else { cell.mark.as_str() };
                draw_text(
                    hdc,
                    mark_font,
                    mark,
                    mark_text,
                    mix(if guide { FOLDED_TEXT } else { BADGE_TEXT }),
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
                    mix(text_color(cell.tone)),
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            if let (Some(bar), Some(percent)) = (cell_box.bar, cell.percent) {
                let bar = bar.offset(origin.left, origin.top);
                fill_solid(hdc, bar, mix(BAR_TRACK));
                let fill = bar_fill_width(bar.width(), percent);
                if fill > 0 {
                    let filled = Rect::new(bar.left, bar.top, bar.left + fill, bar.bottom);
                    fill_solid(hdc, filled, mix(tone_color(cell.tone)));
                }
            }
        }
        if let Some(folded) = layout.folded {
            let rect = folded.offset(origin.left, origin.top);
            fill_round(hdc, rect, radius, mix(FOLDED_BG), mix(CARD_BORDER));
            if !text_font.is_null() {
                draw_text(
                    hdc,
                    text_font,
                    rect,
                    &format!("+{}", state.summary.folded),
                    mix(FOLDED_TEXT),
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

/// 点阵小环：未知值只画灰色轨道，有分母时才按比例画彩色弧；
/// 0% 仅画轨道，由调用方加风险色圆心。
unsafe fn draw_ring(hdc: HDC, rect: Rect, percent: Option<u8>, track: u32, active: u32, dpi: u32) {
    if rect.is_empty() {
        return;
    }
    let width = scale(2, dpi).max(1);
    unsafe {
        let brush = GetStockObject(NULL_BRUSH);
        let track_pen = CreatePen(PS_SOLID, width, track);
        if !track_pen.is_null() {
            let old_pen = SelectObject(hdc, track_pen);
            let old_brush = SelectObject(hdc, brush);
            Ellipse(hdc, rect.left, rect.top, rect.right, rect.bottom);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);
            DeleteObject(track_pen);
        }
        let Some(percent) = percent.filter(|p| *p > 0) else {
            return;
        };
        let active_pen = CreatePen(PS_SOLID, width, active);
        if active_pen.is_null() {
            return;
        }
        let old_pen = SelectObject(hdc, active_pen);
        let old_brush = SelectObject(hdc, brush);
        let percent = percent.min(100);
        if percent >= 100 {
            Ellipse(hdc, rect.left, rect.top, rect.right, rect.bottom);
        } else {
            let cx = (rect.left + rect.right) / 2;
            let cy = (rect.top + rect.bottom) / 2;
            // Arc uses radial rays. Large radii keep 1% and 99% distinct from 0%.
            let rx = 1024.0;
            let ry = 1024.0;
            let angle = (90.0 - 360.0 * f64::from(percent) / 100.0).to_radians();
            let end_x = (cx as f64 + rx * angle.cos()).round() as i32;
            let end_y = (cy as f64 - ry * angle.sin()).round() as i32;
            Arc(
                hdc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                // GDI traverses counterclockwise. Reverse endpoints for clockwise fill.
                end_x,
                end_y,
                cx,
                rect.top,
            );
        }
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(active_pen);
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
    fn quota_orb_respects_work_area_and_scaled_hit_targets() {
        let s = summary(vec![cell("DS", "45%", Some(45), Tone::Green)], 0);
        for dpi in [96, 120, 144, 192] {
            for edge in [Edge::Bottom, Edge::Left, Edge::Right, Edge::Top] {
                let l = layout_for_mode(
                    &s,
                    SummaryMode::Ball,
                    dpi,
                    monitor(),
                    monitor(),
                    edge,
                    TASKBAR,
                )
                .unwrap();
                assert_eq!(l.window.width(), scale(36, dpi));
                assert_eq!(hit_test(&l, 10, 10), Hit::Cell(0));
                assert!(monitor().contains(l.window));
                if edge == Edge::Bottom {
                    assert!(l.window.bottom <= monitor().bottom - TASKBAR)
                }
            }
        }
        assert!(
            layout_for_mode(
                &s,
                SummaryMode::Ball,
                96,
                monitor(),
                Rect::new(0, 0, 10, 10),
                Edge::Bottom,
                TASKBAR
            )
            .is_none()
        );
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

    #[test]
    fn hit_test_maps_client_point_to_cell_or_folded() {
        let s = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("!", "2 个告急", None, Tone::Red),
            ],
            1,
        );
        let layout = layout_on(&s, 96, Edge::Bottom).unwrap();
        let origin = layout.window;
        let first = layout.cells[0].card;
        let second = layout.cells[1].card;
        let folded = layout.folded.unwrap();
        // 客户端坐标 = 屏幕坐标 - 窗口原点。
        assert_eq!(
            hit_test(
                &layout,
                first.left - origin.left + 4,
                first.top - origin.top + 4
            ),
            Hit::Cell(0)
        );
        assert_eq!(
            hit_test(
                &layout,
                second.right - origin.left - 1,
                second.top - origin.top + 1
            ),
            Hit::Cell(1)
        );
        assert_eq!(
            hit_test(
                &layout,
                folded.left - origin.left + 2,
                folded.top - origin.top + 2
            ),
            Hit::Folded
        );
        // 卡片之间的空隙不命中，点击不打开空窗。
        let gap_x = second.left - origin.left - 1;
        assert_eq!(
            hit_test(&layout, gap_x, first.top - origin.top + 4),
            Hit::None
        );
        assert_eq!(hit_test(&layout, -1, -1), Hit::None);
        assert_eq!(
            hit_test(&layout, origin.width(), origin.height()),
            Hit::None
        );
    }

    #[test]
    fn tooltip_size_scales_with_dpi_and_stays_near_card() {
        let lines: Vec<String> = vec![
            "DS · 45%".to_owned(),
            "DS 个人 · ID 1".to_owned(),
            "  窗口 45% · 重置 2 小时".to_owned(),
        ];
        let (width, height) = tooltip_layout(&lines, 96);
        assert!((TIP_MIN_WIDTH_DIP..=TIP_MAX_WIDTH_DIP).contains(&width));
        assert_eq!(height, TIP_PAD_DIP * 2 + TIP_LINE_DIP * 3);
        let (wide_w, wide_h) = tooltip_layout(&lines, 144);
        assert_eq!(wide_w, scale(width, 144));
        assert_eq!(wide_h, scale(height, 144));
        // 超长行不会把提示撑出屏幕宽度上限。
        let long = vec!["很长".repeat(80)];
        assert_eq!(tooltip_layout(&long, 96).0, TIP_MAX_WIDTH_DIP);
        // 空行列表仍有最小尺寸，不会出现负宽高。
        let (empty_w, empty_h) = tooltip_layout(&[], 96);
        assert_eq!(empty_w, TIP_MIN_WIDTH_DIP);
        assert_eq!(empty_h, TIP_PAD_DIP * 2);

        let screen = monitor();
        let anchor = Rect::new(900, 1000, 978, 1030);
        let size = (200, 60);
        let placed = tooltip_position(anchor, size, screen);
        // 优先贴在卡片上方并水平居中。
        assert_eq!(placed.bottom, anchor.top - scale(TIP_GAP_DIP, 96));
        assert_eq!(placed.width(), 200);
        assert_eq!(placed.left, anchor.left + (anchor.width() - 200) / 2);
        assert!(screen.contains(placed));
        // 上方放不下时改到下方。
        let top_anchor = Rect::new(900, 2, 978, 32);
        let below = tooltip_position(top_anchor, size, screen);
        assert_eq!(below.top, top_anchor.bottom + scale(TIP_GAP_DIP, 96));
        // 贴近左右边缘时夹在屏幕内。
        let edge = Rect::new(1900, 1000, 1978, 1030);
        let clamped = tooltip_position(edge, size, screen);
        assert!(screen.contains(clamped));
        assert_eq!(clamped.right, screen.right);
    }

    #[test]
    fn quiet_dot_and_dot_matrix_layouts_are_scaled_and_clickable() {
        let quiet_summary = summary(vec![cell(QUIET_DOT_MARK, "", None, Tone::Gray)], 0);
        for dpi in [96, 120, 144, 168] {
            let quiet = layout_for_mode(
                &quiet_summary,
                SummaryMode::Quiet,
                dpi,
                monitor(),
                work(),
                Edge::Bottom,
                TASKBAR,
            )
            .unwrap();
            assert_eq!(
                quiet.window.width(),
                scale(QUIET_HIT_DIP + MARGIN_DIP * 2, dpi)
            );
            assert_eq!(
                quiet.window.height(),
                scale(QUIET_HIT_DIP + MARGIN_DIP * 2, dpi)
            );
            assert_eq!(quiet.cells.len(), 1);
            assert_eq!(quiet.cells[0].mark.width(), scale(QUIET_DOT_DIP, dpi));
            assert!(quiet.cells[0].card.contains(quiet.cells[0].mark));
            let origin = quiet.window;
            assert_eq!(
                hit_test(
                    &quiet,
                    quiet.cells[0].card.left - origin.left + 1,
                    quiet.cells[0].card.top - origin.top + 1
                ),
                Hit::Cell(0)
            );
        }

        let dots = summary(
            vec![
                cell("DS", "45%", Some(45), Tone::Green),
                cell("KM", "12%", Some(12), Tone::Yellow),
                cell("CX", "未知", None, Tone::Gray),
                cell("GL", "40%?", Some(40), Tone::Gray),
            ],
            0,
        );
        for dpi in [96, 120, 144, 168] {
            let layout = layout_for_mode(
                &dots,
                SummaryMode::DotMatrix,
                dpi,
                monitor(),
                work(),
                Edge::Bottom,
                TASKBAR,
            )
            .unwrap();
            assert_eq!(layout.cells.len(), 4);
            assert!(layout.folded.is_none());
            for cell_box in &layout.cells {
                assert_eq!(cell_box.card.width(), scale(DOT_HIT_DIP, dpi));
                assert_eq!(cell_box.card.height(), scale(DOT_HIT_DIP, dpi));
                assert_eq!(cell_box.mark.width(), scale(DOT_RING_DIP, dpi));
                assert!(cell_box.card.contains(cell_box.mark));
                assert!(cell_box.bar.is_none());
            }
            let origin = layout.window;
            let second = layout.cells[1].card;
            assert_eq!(
                hit_test(
                    &layout,
                    second.left - origin.left + second.width() / 2,
                    second.top - origin.top + second.height() / 2
                ),
                Hit::Cell(1)
            );
        }
        // 点阵纵向任务栏也可用。
        let vertical = layout_for_mode(
            &dots,
            SummaryMode::DotMatrix,
            96,
            monitor(),
            work(),
            Edge::Left,
            TASKBAR,
        )
        .unwrap();
        assert!(vertical.cells[0].card.top < vertical.cells[1].card.top);
        assert_eq!(vertical.cells[0].card.left, vertical.cells[1].card.left);
    }

    #[test]
    fn ring_ink_tracks_remaining_percentage() {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateBitmap, CreateCompatibleDC, DeleteDC, GetPixel,
        };
        // A monochrome memory bitmap lets us test the actual GDI arc direction.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let bitmap = CreateBitmap(48, 48, 1, 1, std::ptr::null());
            assert!(!dc.is_null() && !bitmap.is_null());
            let previous = SelectObject(dc, bitmap);
            let mut counts = Vec::new();
            for percent in [0, 1, 25, 50, 75, 99, 100] {
                let rect = Rect::new(4, 4, 44, 44);
                fill_solid(dc, Rect::new(0, 0, 48, 48), 0);
                draw_ring(dc, rect, Some(percent), 0, 0xffffff, 96);
                let mut count = 0;
                for x in 0..48 {
                    for y in 0..48 {
                        if GetPixel(dc, x, y) == 0xffffff {
                            count += 1;
                        }
                    }
                }
                counts.push(count);
            }
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            assert_eq!(counts[0], 0);
            assert!(
                counts[1] < counts[2]
                    && counts[2] < counts[3]
                    && counts[3] < counts[4]
                    && counts[4] < counts[5]
                    && counts[6] > counts[4],
                "{counts:?}"
            );
        }
    }

    #[test]
    fn carousel_fade_progress_and_blend_stay_in_range() {
        assert_eq!(fade_progress(0, 160), 0.0);
        assert_eq!(fade_progress(80, 160), 0.5);
        assert_eq!(fade_progress(200, 160), 1.0);
        assert_eq!(fade_progress(100, 0), 1.0);
        let from = rgb(31, 33, 48);
        let to = rgb(70, 212, 138);
        assert_eq!(blend_color(from, to, 0.0), from);
        assert_eq!(blend_color(from, to, 1.0), to);
        let mid = blend_color(from, to, 0.5);
        assert_ne!(mid, from);
        assert_ne!(mid, to);
        assert_eq!(blend_color(from, to, -1.0), from);
        assert_eq!(blend_color(from, to, 2.0), to);
    }
}
