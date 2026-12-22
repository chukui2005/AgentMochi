//! 精灵透明分层窗口（按服务绑定、按事件播放）。
//!
//! 使用 `UpdateLayeredWindow` 逐像素预乘 Alpha；窗口无边框、无任务栏按钮、不抢焦点。
//! 仅在预警时播放一次，结束隐藏并释放位图。
use crate::{
    UiEvent,
    character::{CharacterState, FrameSet, alert_frames},
    interact::{Request, View},
    overlay::{create_font, normalize_dpi, primary_monitor, scale},
    tray::post_request,
    wide,
};
use agentmochi_core::{alerts::MUTE_ONE_HOUR_SECONDS, settings::localized};
use std::{
    cell::RefCell,
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, HDC, SetBkMode,
        SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, KillTimer,
            MA_NOACTIVATE, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassExW, SW_HIDE,
            SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetForegroundWindow, SetTimer,
            SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, ULW_ALPHA, UpdateLayeredWindow,
            WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NULL, WM_RBUTTONUP, WM_TIMER,
            WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_POPUP,
        },
    },
};

const CLASS_NAME: &str = "AgentMochiCharacter";
const WINDOW_TITLE: &str = "AgentMochi Character";
const TIMER_ID: usize = 1;

const WIDTH_DIP: i32 = 230;
const HEIGHT_DIP: i32 = 226;
const CHAR_SIZE_DIP: i32 = 168;
const LABEL_HEIGHT_DIP: i32 = 30;
const MARGIN_DIP: i32 = 8;
const TEXT_FONT_DIP: i32 = 13;

const ID_IGNORE: u32 = 201;
const ID_MUTE: u32 = 202;
const ID_SETTINGS: u32 = 203;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackAction {
    Repaint(usize),
    HideAndRelease,
}

const STEP_MS: usize = 25;
const STEPS: usize = 5000 / STEP_MS;

// Use hand-drawn pose changes for acting. Only translate the sprite during
// entrance and exit so the account label remains stationary.
fn motion(state: CharacterState, step: usize, count: usize) -> (usize, i32, u8) {
    let enter = (step as f32 / 12.0).min(1.0);
    let leave = (step.saturating_sub(180) as f32 / 20.0).min(1.0);
    let pose = match state {
        CharacterState::Wilted if step >= 13 => 1,
        CharacterState::Panic if step >= 6 => 2,
        CharacterState::Sleepy if (75..112).contains(&step) => 1,
        _ => 0,
    };
    // The 30-frame sequence spans all five seconds, including both fades.
    let index = if count == 16 {
        // Hold the first and final drawings through the fades.
        (step.saturating_sub(12) * 16 / 168).min(15)
    } else if count == 3 {
        pose
    } else {
        (step * count / STEPS).min(count.saturating_sub(1))
    };
    let hop = if pose == 2 && step < 18 {
        (std::f32::consts::PI * (step - 6) as f32 / 12.0).sin() * 10.0
    } else {
        0.0
    };
    let dy = 12.0 * (1.0 - enter).powi(2) + leave.powi(2) * 9.0 - hop;
    (
        index,
        dy.round() as i32,
        (255.0 * enter * (1.0 - leave)).round() as u8,
    )
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playback {
    total_frames: usize,
    index: usize,
    pub timer_running: bool,
}

impl Playback {
    pub fn start(total_frames: usize) -> Self {
        Self {
            total_frames: total_frames.max(1),
            index: 0,
            timer_running: true,
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    /// 定时器触发：推进到下一帧；结束时停止定时器并释放资源。
    pub fn tick(&mut self) -> PlaybackAction {
        if !self.timer_running {
            return PlaybackAction::HideAndRelease;
        }
        self.index += 1;
        if self.index >= self.total_frames {
            self.index = self.total_frames - 1;
            self.timer_running = false;
            PlaybackAction::HideAndRelease
        } else {
            PlaybackAction::Repaint(self.index)
        }
    }
}

/// 纯函数：窗口物理尺寸、精灵显示尺寸、标签区与 DPI。
pub(crate) fn window_metrics(dpi: u32) -> (i32, i32, i32, i32, i32) {
    let dpi = normalize_dpi(dpi);
    (
        scale(WIDTH_DIP, dpi),
        scale(HEIGHT_DIP, dpi),
        scale(CHAR_SIZE_DIP, dpi),
        scale(LABEL_HEIGHT_DIP, dpi),
        scale(MARGIN_DIP, dpi),
    )
}

/// 纯函数：把 预乘 BGRA 帧合成到透明画布，并绘制底部圆角标签底板。
fn compose_frame(
    dy_offset: i32,
    set: &FrameSet,
    frame_index: usize,
    width: i32,
    height: i32,
    dpi: u32,
) -> Vec<u8> {
    let width = width.max(1) as usize;
    let height = height.max(1) as usize;
    let mut out = vec![0u8; width * height * 4];
    let dpi = normalize_dpi(dpi);
    let (_, _, char_size, label_h, margin) = window_metrics(dpi);
    // 底部圆角标签底板。
    let label_left = margin;
    let label_right = width as i32 - margin;
    let label_top = height as i32 - margin - label_h;
    let label_bottom = height as i32 - margin;
    let radius = scale(8, dpi);
    for y in label_top.max(0)..label_bottom.min(height as i32) {
        for x in label_left.max(0)..label_right.min(width as i32) {
            if in_rounded_rect(
                x,
                y,
                label_left,
                label_top,
                label_right,
                label_bottom,
                radius,
            ) {
                let offset = ((y as usize) * width + x as usize) * 4;
                out[offset] = 20;
                out[offset + 1] = 22;
                out[offset + 2] = 28;
                out[offset + 3] = 232;
            }
        }
    }
    if set.frames.is_empty() {
        return out;
    }
    let frame = &set.frames[frame_index.min(set.frames.len() - 1)];
    let src_w = set.width as usize;
    let src_h = set.height as usize;
    if frame.len() != src_w * src_h * 4 {
        return out;
    }
    let dst_size = char_size.max(1);
    // Bilinear interpolation on premultiplied channels keeps transparent edges clean.
    let axis = |n: usize| {
        (0..dst_size)
            .map(|i| {
                let v = ((i as f32 + 0.5) * n as f32 / dst_size as f32 - 0.5)
                    .clamp(0.0, (n - 1) as f32);
                let lo = v as usize;
                (lo, (lo + 1).min(n - 1), (v.fract() * 256.0) as u32)
            })
            .collect::<Vec<_>>()
    };
    let xs = axis(src_w);
    let ys = axis(src_h);
    let dst_left = (width as i32 - dst_size) / 2;
    let dst_top = (label_top - dst_size - scale(6, dpi) + dy_offset).max(0);
    for dy in 0..dst_size {
        for dx in 0..dst_size {
            let (x0, x1, fx) = xs[dx as usize];
            let (y0, y1, fy) = ys[dy as usize];
            let sample = |c: usize| {
                let row = |y: usize| {
                    u32::from(frame[(y * src_w + x0) * 4 + c]) * (256 - fx)
                        + u32::from(frame[(y * src_w + x1) * 4 + c]) * fx
                };
                (row(y0) * (256 - fy) + row(y1) * fy + 32768) >> 16
            };
            let x = dst_left + dx;
            let y = dst_top + dy;
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let d = ((y as usize) * width + x as usize) * 4;
            let sa = sample(3);
            if sa == 0 {
                continue;
            }
            let da = out[d + 3] as u32;
            let inv = 255 - sa;
            let out_a = sa + (da * inv + 127) / 255;
            for channel in 0..3 {
                let sc = sample(channel);
                let dc = out[d + channel] as u32;
                let blended = sc + (dc * inv + 127) / 255;
                out[d + channel] = blended.min(out_a).min(255) as u8;
            }
            out[d + 3] = out_a.min(255) as u8;
        }
    }
    out
}

fn in_rounded_rect(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
) -> bool {
    if x < left || x >= right || y < top || y >= bottom {
        return false;
    }
    let r = radius.max(0);
    if r == 0 {
        return true;
    }
    let cx = if x < left + r {
        left + r
    } else if x >= right - r {
        right - r - 1
    } else {
        x
    };
    let cy = if y < top + r {
        top + r
    } else if y >= bottom - r {
        bottom - r - 1
    } else {
        y
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

pub(crate) fn present_orb(hwnd: HWND, side: i32, pixels: &[u8]) -> bool {
    if !(1..=512).contains(&side) || pixels.len() != 4 * (side * side) as usize {
        return false;
    }
    let Some(mut s) = Surface::create(side, side) else {
        return false;
    };
    s.pixels_mut(pixels.len()).copy_from_slice(pixels);
    let size = windows_sys::Win32::Foundation::SIZE { cx: side, cy: side };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            null_mut(),
            null(),
            &size,
            s.hdc,
            &POINT { x: 0, y: 0 },
            0,
            &blend,
            ULW_ALPHA,
        ) != 0
    }
}
struct Surface {
    hdc: HDC,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
}

impl Surface {
    fn create(width: i32, height: i32) -> Option<Self> {
        unsafe {
            let screen = CreateCompatibleDC(null_mut());
            if screen.is_null() {
                return None;
            }
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = width;
            bmi.bmiHeader.biHeight = -height;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut c_void = null_mut();
            let bitmap = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(screen);
                return None;
            }
            let old = windows_sys::Win32::Graphics::Gdi::SelectObject(screen, bitmap);
            Some(Self {
                hdc: screen,
                bitmap,
                old,
                bits: bits.cast(),
            })
        }
    }

    fn pixels_mut(&mut self, len: usize) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                windows_sys::Win32::Graphics::Gdi::SelectObject(self.hdc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.hdc.is_null() {
                DeleteDC(self.hdc);
            }
        }
    }
}

struct CharState {
    playback: Option<Playback>,
    event: Option<UiEvent>,
    frames: Option<FrameSet>,
    surface: Option<Surface>,
    started: std::time::Instant,
}

struct Shared {
    state: RefCell<CharState>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    dpi: u32,
}

pub struct CharacterWindow {
    hwnd: HWND,
    shared: Rc<Shared>,
}

impl CharacterWindow {
    pub fn create(tray_hwnd: HWND, requests: Rc<RefCell<Vec<Request>>>) -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let class_name = wide(CLASS_NAME);
        let title = wide(WINDOW_TITLE);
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
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        let dpi = normalize_dpi(unsafe { GetDpiForSystem() });
        let shared = Rc::new(Shared {
            state: RefCell::new(CharState {
                playback: None,
                event: None,
                frames: None,
                surface: None,
                started: std::time::Instant::now(),
            }),
            tray_hwnd,
            requests,
            dpi,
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

    /// 播放一次提醒事件；完成后完全隐藏并释放资源（新版 5.5 不保留静帧）。
    pub fn play(&self, event: UiEvent) {
        if !crate::event_shows_character(event.kind) {
            return;
        }
        let state = CharacterState::from_event(event.kind);
        let Some(frames) = alert_frames(event.provider, state) else {
            return;
        };
        let mut st = self.shared.state.borrow_mut();
        st.event = Some(event);
        st.frames = Some(frames);
        st.playback = Some(Playback::start(STEPS));
        st.started = std::time::Instant::now();

        drop(st);
        self.ensure_placed();
        self.render_current();
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | 0x0001 | 0x0002, // NOSIZE | NOMOVE
            );
            if SetTimer(self.hwnd, TIMER_ID, STEP_MS as u32, None) == 0 {
                self.hide();
            }
        }
    }

    pub fn hide(&self) {
        unsafe { KillTimer(self.hwnd, TIMER_ID) };
        {
            let mut st = self.shared.state.borrow_mut();
            st.playback = None;
            st.event = None;
            st.frames = None;
            st.surface = None;
        }
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    pub fn destroy(&self) {
        unsafe { DestroyWindow(self.hwnd) };
    }

    fn ensure_placed(&self) {
        let (width, height, _, _, margin) = window_metrics(self.shared.dpi);
        let margin = margin + scale(12, self.shared.dpi);
        let (x, y) = primary_monitor()
            .map(|info| {
                (
                    (info.work.right - width - margin).max(info.work.left),
                    (info.work.bottom - height - margin).max(info.work.top),
                )
            })
            .unwrap_or((margin, margin));
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    fn render_current(&self) {
        let (event, frame_index, width, height, dpi) = {
            let st = self.shared.state.borrow();
            let Some(event) = st.event.clone() else {
                return;
            };
            let Some(playback) = &st.playback else {
                return;
            };
            let (width, height, _, _, _) = window_metrics(dpi_of(&st, self.shared.dpi));
            (
                event,
                playback.index(),
                width,
                height,
                dpi_of(&st, self.shared.dpi),
            )
        };
        let (composed, alpha) = {
            let st = self.shared.state.borrow();
            let Some(frames) = &st.frames else {
                return;
            };
            let (index, dy, alpha) = motion(
                CharacterState::from_event(event.kind),
                frame_index,
                frames.frames.len(),
            );
            (
                compose_frame(
                    scale(dy.abs(), dpi) * dy.signum(),
                    frames,
                    index,
                    width,
                    height,
                    dpi,
                ),
                alpha,
            )
        };
        let mut st = self.shared.state.borrow_mut();
        if st.surface.is_none() {
            st.surface = Surface::create(width, height);
        }
        let Some(surface) = st.surface.as_mut() else {
            return;
        };
        let len = composed.len();
        surface.pixels_mut(len).copy_from_slice(&composed);
        let hdc = surface.hdc;
        drop(st);
        self.draw_label_text(
            hdc,
            width,
            height,
            dpi,
            event
                .title
                .strip_prefix("AgentMochi · ")
                .unwrap_or(&event.title),
        );
        let size = windows_sys::Win32::Foundation::SIZE {
            cx: width,
            cy: height,
        };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                null(),
                &size,
                hdc,
                &src,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    /// 在标签底板上绘制账号/服务标签文字（GDI → 像素叠加，保持分层透明）。
    fn draw_label_text(&self, hdc: HDC, width: i32, height: i32, dpi: u32, title: &str) {
        let (_, _, _, label_h, margin) = window_metrics(dpi);
        let label_top = height - margin - label_h;
        let label_w = width - margin * 2;
        let Some(mut temp) = Surface::create(label_w.max(1), label_h.max(1)) else {
            return;
        };
        let temp_len = (label_w.max(1) * label_h.max(1) * 4) as usize;
        temp.pixels_mut(temp_len).fill(0);
        let font = unsafe { create_font(scale(TEXT_FONT_DIP, dpi), 600) };
        let mut text = wide(title);
        let mut rect = RECT {
            left: scale(6, dpi),
            top: 0,
            right: label_w - scale(6, dpi),
            bottom: label_h,
        };
        unsafe {
            if !font.is_null() {
                let old_font = windows_sys::Win32::Graphics::Gdi::SelectObject(temp.hdc, font);
                SetBkMode(temp.hdc, TRANSPARENT as i32);
                SetTextColor(temp.hdc, 0x00FF_FFF0);
                DrawTextW(
                    temp.hdc,
                    text.as_mut_ptr(),
                    text.len().saturating_sub(1) as i32,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
                windows_sys::Win32::Graphics::Gdi::SelectObject(temp.hdc, old_font);
                DeleteObject(font);
            } else {
                return;
            }
        }
        unsafe {
            windows_sys::Win32::Graphics::Gdi::GdiFlush();
        }
        let src = temp.pixels_mut(temp_len);
        // 读取主表面像素指针。
        let main_ptr = {
            let st = self.shared.state.borrow();
            st.surface.as_ref().map(|s| s.bits)
        };
        let Some(main_ptr) = main_ptr else {
            return;
        };
        if main_ptr.is_null() {
            return;
        }
        let main =
            unsafe { std::slice::from_raw_parts_mut(main_ptr, (width * height * 4) as usize) };
        for ly in 0..label_h.min(height) {
            for lx in 0..label_w.min(width) {
                let s = ((ly * label_w + lx) * 4) as usize;
                let lum = u32::from(src[s]) + u32::from(src[s + 1]) + u32::from(src[s + 2]);
                if lum < 90 {
                    continue;
                }
                let x = margin + lx;
                let y = label_top + ly;
                if x < 0 || y < 0 || x >= width || y >= height {
                    continue;
                }
                let d = ((y * width + x) * 4) as usize;
                main[d] = 238;
                main[d + 1] = 242;
                main[d + 2] = 255;
                main[d + 3] = 255;
            }
        }
        let _ = hdc;
    }
}

fn dpi_of(state: &CharState, fallback: u32) -> u32 {
    let _ = state;
    normalize_dpi(fallback)
}

fn handle_timer(window: &CharacterWindow) {
    let (action, previous) = {
        let mut st = window.shared.state.borrow_mut();
        let target =
            (st.started.elapsed().as_millis() / STEP_MS as u128).min(STEPS as u128) as usize;
        let previous = st.playback.as_ref().map_or(0, Playback::index);
        (
            st.playback.as_mut().map(|p| {
                p.index = target.saturating_sub(1);
                p.tick()
            }),
            previous,
        )
    };
    match action {
        Some(PlaybackAction::Repaint(i)) => {
            if crate::desktop_dnd() || crate::desktop_fullscreen() {
                window.hide();
                return;
            }
            let unchanged = {
                let st = window.shared.state.borrow();
                st.frames
                    .as_ref()
                    .zip(st.event.as_ref())
                    .is_some_and(|(frames, event)| {
                        let state = CharacterState::from_event(event.kind);
                        motion(state, i, frames.frames.len())
                            == motion(state, previous, frames.frames.len())
                    })
            };
            if !unchanged {
                window.render_current();
            }
        }
        Some(PlaybackAction::HideAndRelease) | None => {
            window.hide();
        }
    }
}

fn handle_left_up(window: &CharacterWindow) {
    let event = window.shared.state.borrow().event.clone();
    if let Some(event) = event {
        post_request(
            window.shared.tray_hwnd,
            &window.shared.requests,
            Request::Open(View::Account(event.account_id)),
        );
    }
}

unsafe fn append_menu(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
) {
    let label = wide(label);
    unsafe {
        AppendMenuW(menu, MF_STRING, id as usize, label.as_ptr());
    }
}

fn handle_right_click(window: &CharacterWindow) {
    let (language, event) = {
        let st = window.shared.state.borrow();
        let Some(event) = st.event.clone() else {
            return;
        };
        (event.language, event)
    };
    let hmenu = unsafe { CreatePopupMenu() };
    if hmenu.is_null() {
        return;
    }
    let labels = [
        (ID_IGNORE, localized(language, "忽略本次", "Dismiss")),
        (
            ID_MUTE,
            localized(language, "静音一小时", "Mute for 1 hour"),
        ),
    ];
    unsafe {
        for (id, label) in &labels {
            append_menu(hmenu, *id, label);
        }
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        append_menu(
            hmenu,
            ID_SETTINGS,
            &localized(language, "精灵与皮肤设置…", "Sprite / skin settings…"),
        );
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        SetForegroundWindow(window.shared.tray_hwnd);
        let command = TrackPopupMenuEx(
            hmenu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
            point.x,
            point.y,
            window.shared.tray_hwnd,
            null(),
        ) as u32;
        PostMessageW(window.shared.tray_hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);
        match command {
            ID_IGNORE => {
                window.hide();
            }
            ID_MUTE => {
                post_request(
                    window.shared.tray_hwnd,
                    &window.shared.requests,
                    Request::Action(crate::Action::MuteAlerts {
                        provider: event.provider,
                        account_id: event.account_id,
                        seconds: MUTE_ONE_HOUR_SECONDS,
                    }),
                );
                window.hide();
            }
            ID_SETTINGS => {
                post_request(
                    window.shared.tray_hwnd,
                    &window.shared.requests,
                    Request::OpenSettings,
                );
            }
            _ => {}
        }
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
    // 通过临时窗口句柄调用方法：仅克隆 Rc，不额外分配状态。
    let window = CharacterWindow {
        hwnd,
        shared: Rc::clone(&shared),
    };
    match msg {
        WM_TIMER => {
            handle_timer(&window);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,

        WM_LBUTTONUP => {
            handle_left_up(&window);
            0
        }
        WM_RBUTTONUP => {
            handle_right_click(&window);
            0
        }
        WM_CLOSE => 0,
        WM_DESTROY => unsafe {
            KillTimer(hwnd, TIMER_ID);
            let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared;
            if !raw.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Rc::from_raw(raw));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::load_character;

    #[test]
    fn alert_timeline_uses_distinct_poses_and_fades() {
        for (state, pose) in [
            (CharacterState::Sleepy, 0),
            (CharacterState::Wilted, 1),
            (CharacterState::Panic, 2),
        ] {
            assert_eq!(motion(state, 0, 3).2, 0);
            assert_eq!(motion(state, 21, 3), (pose, 0, 255));
            assert!(motion(state, STEPS - 1, 3).2 < 25);
            for step in 0..STEPS {
                for n in [1, 3, 6] {
                    assert!(motion(state, step, n).0 < n);
                }
            }
        }
    }

    #[test]
    #[ignore = "interactive Windows desktop with preview art beside the test executable"]
    fn desktop_alert_smoke() {
        use agentmochi_core::{alerts::EventKind, model::Provider, settings::Language};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let window = CharacterWindow::create(null_mut(), Rc::new(RefCell::new(vec![]))).unwrap();
        let mut event = UiEvent {
            account_id: 1,
            provider: Provider::Deepseek,
            kind: EventKind::Recovered,
            title: "AgentMochi · DeepSeek · Demo".into(),
            body: String::new(),
            language: Language::ZhCn,
        };
        window.play(event.clone());
        assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        for kind in [EventKind::Sleepy, EventKind::Wilted, EventKind::Panic] {
            event.kind = kind;
            let start = std::time::Instant::now();
            window.play(event.clone());
            assert_ne!(unsafe { IsWindowVisible(window.hwnd) }, 0);
            // The user can switch apps while this 15-second test runs.
            // Only activation of the alert window is a focus regression.
            assert_ne!(window.hwnd, unsafe { GetForegroundWindow() });
            assert_ne!(
                unsafe { GetWindowLongPtrW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE,
                0
            );
            let work = primary_monitor().unwrap().work;
            let mut rect = RECT::default();
            unsafe { GetWindowRect(window.hwnd, &mut rect) };
            assert!(
                rect.right <= work.right
                    && rect.bottom <= work.bottom
                    && work.right - rect.right < 100
                    && work.bottom - rect.bottom < 100
            );
            assert_eq!(
                window.shared.state.borrow().frames.as_ref().unwrap().width,
                240
            );
            assert_eq!(
                window
                    .shared
                    .state
                    .borrow()
                    .frames
                    .as_ref()
                    .unwrap()
                    .frames
                    .len(),
                30
            );
            let mut msg = MSG::default();
            while unsafe { IsWindowVisible(window.hwnd) } != 0 {
                assert_ne!(window.hwnd, unsafe { GetForegroundWindow() });
                assert!(start.elapsed().as_millis() < 5500);
                while unsafe { PeekMessageW(&mut msg, window.hwnd, 0, 0, PM_REMOVE) } != 0 {
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            assert!((4900..5500).contains(&start.elapsed().as_millis()));
            eprintln!("{kind:?} elapsed {:?}", start.elapsed());
            let st = window.shared.state.borrow();
            assert!(st.surface.is_none() && st.playback.is_none() && st.frames.is_none());
            drop(st);
        }
        window.destroy();
    }
    #[test]
    fn playback_runs_five_seconds_then_stops_timer_and_hides() {
        let mut playback = Playback::start(STEPS);
        assert!(playback.timer_running);
        for expected in 1..STEPS {
            assert_eq!(playback.tick(), PlaybackAction::Repaint(expected));
            assert!(playback.timer_running);
        }
        assert_eq!(playback.tick(), PlaybackAction::HideAndRelease);
        assert!(!playback.timer_running);
        // 重复 tick 不会复活定时器或重绘。
        assert_eq!(playback.tick(), PlaybackAction::HideAndRelease);
        assert_eq!(STEP_MS * STEPS, 5000);
        for state in [
            CharacterState::Sleepy,
            CharacterState::Wilted,
            CharacterState::Panic,
        ] {
            let mut sequence: Vec<_> = (0..STEPS).map(|i| motion(state, i, 30).0).collect();
            sequence.dedup();
            assert_eq!(sequence, (0..30).collect::<Vec<_>>());
        }
    }

    #[test]
    fn finished_animation_never_leaves_a_static_frame_or_repaints() {
        let mut playback = Playback::start(1);
        assert_eq!(playback.tick(), PlaybackAction::HideAndRelease);
        assert!(!playback.timer_running);
        assert_eq!(playback.index(), 0);
        // 结束后再次收到定时器消息也不会重绘/复活。
        assert_eq!(playback.tick(), PlaybackAction::HideAndRelease);
        assert!(!playback.timer_running);
    }

    #[test]
    fn composition_places_transparent_character_and_label_bar() {
        let set = load_character(
            agentmochi_core::model::Provider::Deepseek,
            CharacterState::Sleepy,
        );
        let (width, height, _, _, _) = window_metrics(96);
        let pixels = compose_frame(0, &set, 0, width, height, 96);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        // 四角透明，精灵区域有不透明像素，标签底板有半透明暗色。
        let corner = 0usize;
        assert_eq!(pixels[corner + 3], 0);
        let has_character = pixels.as_chunks::<4>().0.iter().any(|p| p[3] == 255);
        assert!(has_character);
        let has_label = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] >= 200 && p[3] < 255);
        assert!(has_label);
        // 所有通道均满足预乘 Alpha 不变量。
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
    }
}
