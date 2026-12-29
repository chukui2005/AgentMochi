//! Shared non-activating alert window for sprites and text.
//! 使用逐像素预乘 Alpha，无边框、无任务栏按钮、不抢焦点。结束后隐藏并释放位图。
mod notice;
use crate::{
    UiEvent, alert_position,
    character::{CharacterState, FrameSet, HdStream, animation},
    interact::{Preview, Request, SpriteCue, SpriteSource, View},
    overlay::{create_font, normalize_dpi, scale},
    tray::post_request,
    wide,
};
use agentmochi_core::{
    alerts::MUTE_ONE_HOUR_SECONDS,
    model::Provider,
    scheduler::{Clock, SystemClock},
    settings::{AlertPosition, AlertSettings, Language, localized},
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, GdiFlush, HDC,
        SetBkMode, SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST,
            IsWindowVisible, KillTimer, MA_NOACTIVATE, MF_SEPARATOR, MF_STRING, PostMessageW,
            RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
            SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
            TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
            ULW_ALPHA, UpdateLayeredWindow, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEACTIVATE,
            WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
pub(crate) const DURATION_MS: usize = 5000;
const STEPS: usize = DURATION_MS / STEP_MS;

// Sequences already contain their own motion. Only animate the legacy pose set.
fn motion(state: CharacterState, step: usize, count: usize) -> (usize, i32) {
    if count != 3 {
        return ((step * count / STEPS).min(count.saturating_sub(1)), 0);
    }
    let pose = match state {
        CharacterState::Wilted if step >= 13 => 1,
        CharacterState::Panic if step >= 6 => 2,
        CharacterState::Sleepy if (75..112).contains(&step) => 1,
        _ => 0,
    };
    let hop = if pose == 2 && step < 18 {
        (std::f32::consts::PI * (step - 6) as f32 / 12.0).sin() * 10.0
    } else {
        0.0
    };
    (pose, -(hop.round() as i32))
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

    // WM_TIMER can be delayed, coalesced, or already queued when another
    // alert replaces this one. Only the elapsed time determines the frame.
    fn advance_to(&mut self, target: usize) -> PlaybackAction {
        if !self.timer_running || target >= self.total_frames {
            self.index = self.total_frames - 1;
            self.timer_running = false;
            PlaybackAction::HideAndRelease
        } else {
            self.index = self.index.max(target);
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
#[cfg(test)]
fn compose_frame(
    dy_offset: i32,
    set: &FrameSet,
    frame_index: usize,
    width: i32,
    height: i32,
    dpi: u32,
) -> Vec<u8> {
    let mut out = vec![0u8; (width.max(1) * height.max(1) * 4) as usize];
    compose_into(&mut out, dy_offset, set, frame_index, width, height, dpi);
    out
}

fn compose_into(
    out: &mut [u8],
    dy_offset: i32,
    set: &FrameSet,
    frame_index: usize,
    width: i32,
    height: i32,
    dpi: u32,
) {
    let width = width.max(1) as usize;
    let height = height.max(1) as usize;
    out.fill(0);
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
        return;
    }
    let frame = &set.frames[frame_index.min(set.frames.len() - 1)];
    let src_w = set.width as usize;
    let src_h = set.height as usize;
    if src_w == 0 || src_h == 0 || frame.len() != src_w * src_h * 4 {
        return;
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

pub(crate) fn present_indicator(
    hwnd: HWND,
    origin: Option<POINT>,
    width: i32,
    height: i32,
    pixels: &[u8],
) -> bool {
    if !(1..=crate::ring::strip::MAX_WIDTH).contains(&width)
        || !(1..=512).contains(&height)
        || pixels.len() != 4 * (width * height) as usize
    {
        return false;
    }
    let Some(mut s) = Surface::create(width, height) else {
        return false;
    };
    s.pixels_mut(pixels.len()).copy_from_slice(pixels);
    present_surface_at(hwnd, &s, width, height, origin)
}

/// Draw into a top-down DIB and finish its premultiplied BGRA before publishing.
/// The scratch DC and bitmap live only for this update.
pub(crate) fn present_gdi(
    hwnd: HWND,
    width: i32,
    height: i32,
    draw: impl FnOnce(HDC),
    finish: impl FnOnce(&mut [u8]),
) -> bool {
    if width <= 0 || height <= 0 {
        return false;
    }
    let Some(len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    let Some(mut s) = Surface::create(width, height) else {
        return false;
    };
    draw(s.hdc);
    // Finish batched GDI writes on this thread before accessing the DIB directly.
    if unsafe { GdiFlush() } == 0 {
        return false;
    }
    finish(s.pixels_mut(len as usize));
    present_surface(hwnd, &s, width, height)
}

fn present_surface(hwnd: HWND, s: &Surface, width: i32, height: i32) -> bool {
    present_surface_at(hwnd, s, width, height, None)
}

fn present_surface_at(
    hwnd: HWND,
    s: &Surface,
    width: i32,
    height: i32,
    origin: Option<POINT>,
) -> bool {
    let size = windows_sys::Win32::Foundation::SIZE {
        cx: width,
        cy: height,
    };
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
            origin.as_ref().map_or(null(), std::ptr::from_ref),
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
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(screen);
                return None;
            }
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

enum Visual {
    Sprite {
        state: CharacterState,
        title: String,
    },
    Text(notice::Card),
}

impl Visual {
    fn enabled(&self, settings: &AlertSettings) -> bool {
        match self {
            Self::Text(_) => settings.toast_enabled,
            Self::Sprite { .. } => settings.character_enabled,
        }
    }

    fn interval(&self) -> u32 {
        match self {
            Self::Text(_) => 200,
            Self::Sprite { .. } => STEP_MS as u32,
        }
    }

    fn size_dip(&self) -> (i32, i32) {
        match self {
            Self::Text(_) => notice::size(96),
            Self::Sprite { .. } => (WIDTH_DIP, HEIGHT_DIP),
        }
    }
}

struct Presentation {
    visual: Visual,
    alert: Option<UiEvent>,
    position: AlertPosition,
}

impl Presentation {
    fn expired(&self, elapsed_ms: u128) -> bool {
        elapsed_ms >= DURATION_MS as u128
            || self
                .alert
                .as_ref()
                .is_some_and(|e| e.quota_expired_at(SystemClock.now_unix()))
    }
}

// An inactive Win32 test desktop reports QUNS_BUSY even when it has no
// foreground window. Exercise real rendering there with deterministic signals.
#[cfg(test)]
thread_local! {
    static TEST_SUPPRESSION: Cell<Option<bool>> = const { Cell::new(None) };
}

pub(crate) fn blocked() -> bool {
    #[cfg(test)]
    if let Some(value) = TEST_SUPPRESSION.get() {
        return value;
    }
    crate::desktop_dnd() || crate::desktop_fullscreen()
}

struct CharState {
    playback: Option<Playback>,
    event: Option<Rc<Presentation>>,
    frames: Option<FrameSet>,
    stream: Option<HdStream>,
    surface: Option<SpriteSurface>,
    started: Instant,
}

impl CharState {
    fn idle() -> Self {
        Self {
            playback: None,
            event: None,
            frames: None,
            stream: None,
            surface: None,
            started: Instant::now(),
        }
    }

    fn is_current(&self, event: &Rc<Presentation>) -> bool {
        self.event
            .as_ref()
            .is_some_and(|shown| Rc::ptr_eq(shown, event))
    }

    fn current_alert(&self) -> Option<&UiEvent> {
        self.event.as_ref()?.alert.as_ref()
    }

    fn alert_for(&self, provider: Provider, account_id: u64) -> Option<&UiEvent> {
        self.current_alert()
            .filter(|e| (e.provider, e.account_id) == (provider, account_id))
    }

    fn can_play(&self, next: &UiEvent) -> bool {
        crate::event_shows_character(next.kind)
            && self
                .current_alert()
                .is_none_or(|old| next.priority() >= old.priority())
    }
}

struct Shared {
    state: RefCell<CharState>,
    tray_hwnd: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    dpi: Cell<u32>,
    suppressed: Cell<Option<Instant>>,
    placing: Cell<bool>,
    closed: Cell<bool>,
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
        let dpi = normalize_dpi(unsafe { GetDpiForWindow(hwnd) });
        let shared = Rc::new(Shared {
            state: RefCell::new(CharState::idle()),
            tray_hwnd,
            requests,
            dpi: Cell::new(dpi),
            suppressed: Cell::new(None),
            placing: Cell::new(false),
            closed: Cell::new(false),
        });
        let window = Rc::new(Self {
            hwnd,
            shared: Rc::clone(&shared),
        });
        unsafe {
            let raw = Rc::into_raw(shared);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                DestroyWindow(hwnd);
                return None;
            }
        }
        Some(window)
    }

    pub(crate) fn playing(&self) -> bool {
        self.shared.state.borrow().event.is_some() && unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    /// Manual previews never block actual delivery or open an account.
    pub(crate) fn active_alert(&self) -> bool {
        self.shared.state.borrow().current_alert().is_some()
    }

    fn record_if_blocked(&self) -> bool {
        if !blocked() {
            return false;
        }
        self.shared.suppressed.set(Some(Instant::now()));
        true
    }

    /// The tray can observe a short full-screen interval between frame ticks.
    pub(crate) fn dismiss_if_blocked(&self) -> bool {
        if !self.record_if_blocked() {
            return false;
        }
        self.hide();
        true
    }

    pub(crate) fn last_suppression(&self) -> Option<Instant> {
        self.shared.suppressed.get()
    }

    /// A new status supersedes even a text card when sprites are disabled.
    /// Exact repeats keep the original expiry and never enter the waiting queue.
    pub(crate) fn reconcile_event(&self, next: &UiEvent) -> bool {
        let st = self.shared.state.borrow();
        let Some(old) = st.alert_for(next.provider, next.account_id) else {
            return false;
        };
        if old.same_trigger(next) {
            return true;
        }
        drop(st);
        self.hide();
        false
    }

    pub(crate) fn reconcile(
        &self,
        settings: &AlertSettings,
        quiet: bool,
        enabled: impl FnOnce(&UiEvent) -> bool,
    ) {
        self.expire();
        let Some(shown) = self.shared.state.borrow().event.clone() else {
            return;
        };
        if let Some(alert) = shown.alert.as_ref()
            && (quiet || !shown.visual.enabled(settings) || !enabled(alert))
        {
            self.hide();
        }
    }

    /// The router already reconciled same-account replacements and duplicates.
    pub(crate) fn play(&self, mut event: UiEvent, position: AlertPosition) -> bool {
        if !self.shared.state.borrow().can_play(&event) {
            return false;
        }

        self.show_sprite(
            SpriteCue {
                source: SpriteSource::Service(event.provider),
                kind: event.kind,
                title: std::mem::take(&mut event.title),
            },
            Some(event),
            position,
        )
    }

    pub(crate) fn preview(&self, sample: Preview) -> bool {
        self.expire();
        if !sample.position.valid() || self.active_alert() {
            return false;
        }
        if let Some(cue) = sample.skin {
            self.show_sprite(cue, None, sample.position)
        } else {
            self.show_text(None, sample.language, 0, sample.position)
        }
    }

    pub(crate) fn notify(&self, event: UiEvent, more: usize, position: AlertPosition) -> bool {
        let language = event.language;
        self.show_text(Some(event), language, more, position)
    }

    fn show_text(
        &self,
        alert: Option<UiEvent>,
        language: Language,
        more: usize,
        position: AlertPosition,
    ) -> bool {
        let event = Presentation {
            visual: Visual::Text(notice::Card { language, more }),
            alert,
            position,
        };
        self.publish(event, CharState::idle())
    }

    // A posted alert may arrive before the low-priority expiry timer.
    fn expire(&self) {
        let st = self.shared.state.borrow();
        if st
            .event
            .as_ref()
            .is_some_and(|event| event.expired(st.started.elapsed().as_millis()))
        {
            drop(st);
            self.hide();
        }
    }

    pub(crate) fn dismiss_account(&self, provider: Provider, account_id: u64) {
        if self
            .shared
            .state
            .borrow()
            .alert_for(provider, account_id)
            .is_some()
        {
            self.hide();
        }
    }

    fn show_sprite(&self, cue: SpriteCue, alert: Option<UiEvent>, position: AlertPosition) -> bool {
        if self.shared.closed.get() {
            return false;
        }
        let state = CharacterState::from_event(cue.kind);
        let Some((stream, frames)) = animation(cue.source, state) else {
            return false;
        };
        self.publish(
            Presentation {
                visual: Visual::Sprite {
                    state,
                    title: cue.title,
                },
                alert,
                position,
            },
            CharState {
                stream,
                frames: Some(frames),
                playback: Some(Playback::start(STEPS)),
                ..CharState::idle()
            },
        )
    }

    fn publish(&self, event: Presentation, mut state: CharState) -> bool {
        if event.expired(0) {
            return false;
        }
        if self.shared.closed.get() || self.record_if_blocked() {
            self.hide();
            return false;
        }
        // Never resize a visible, stale surface across screens.
        if self.playing() {
            self.hide();
        }
        let interval = event.visual.interval();
        let event = Rc::new(event);
        state.event = Some(Rc::clone(&event));
        *self.shared.state.borrow_mut() = state;
        // Loading a pack and drawing the first frame can span a change of
        // foreground window. Never expose a previous frame on a failed draw.
        let ready = self.ensure_placed(&event)
            && self.render_current()
            && !self.record_if_blocked()
            && !event.expired(0);
        if !self.shared.state.borrow().is_current(&event) {
            return false;
        }
        if !ready {
            self.hide();
            return false;
        }
        self.shared.state.borrow_mut().started = Instant::now();
        unsafe {
            if SetTimer(self.hwnd, TIMER_ID, interval, None) == 0 {
                self.hide();
                return false;
            }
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
        }
        if !self.shared.state.borrow().is_current(&event) {
            return false;
        }
        if !self.playing() {
            self.hide();
            return false;
        }
        true
    }

    fn release(&self) {
        unsafe { KillTimer(self.hwnd, TIMER_ID) };
        *self.shared.state.borrow_mut() = CharState::idle();
    }

    pub fn hide(&self) {
        if !self.shared.closed.get() {
            self.release();
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub fn destroy(&self) {
        if !self.shared.closed.get() {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }

    fn ensure_placed(&self, event: &Presentation) -> bool {
        let Some(work) = alert_position::work_area(event.position) else {
            return false;
        };
        // WM_DPICHANGED can arrive synchronously during SetWindowPos. First
        // move into the target monitor, then repeat once at its effective DPI.
        self.shared.placing.set(true);
        let mut ok = false;
        for _ in 0..2 {
            let monitor_dpi = normalize_dpi(unsafe { GetDpiForWindow(self.hwnd) });
            let Some((r, dpi)) = alert_position::placement(
                work,
                event.position,
                event.visual.size_dip(),
                monitor_dpi,
            ) else {
                break;
            };
            if unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    r.left,
                    r.top,
                    r.width(),
                    r.height(),
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
            } == 0
            {
                break;
            }
            if normalize_dpi(unsafe { GetDpiForWindow(self.hwnd) }) == monitor_dpi {
                if self.shared.dpi.replace(dpi) != dpi {
                    self.shared.state.borrow_mut().surface = None;
                }
                ok = true;
                break;
            }
        }
        self.shared.placing.set(false);
        ok
    }

    fn render_current(&self) -> bool {
        let dpi = self.shared.dpi.get();
        let (event, canvas) = {
            let mut st = self.shared.state.borrow_mut();
            let Some(event) = st.event.clone() else {
                return false;
            };
            let (state, title) = match &event.visual {
                Visual::Text(card) => {
                    drop(st);
                    return card.present(self.hwnd, event.alert.as_ref(), dpi);
                }
                Visual::Sprite { state, title } => (*state, title),
            };
            let Some(mut canvas) = st
                .surface
                .take()
                .or_else(|| SpriteSurface::create(dpi, title))
            else {
                return false;
            };
            let (Some(playback), Some(frames)) = (&st.playback, &st.frames) else {
                return false;
            };
            let (index, dy) = motion(state, playback.index(), frames.frames.len());
            canvas.draw(frames, index, scale(dy.abs(), dpi) * dy.signum());
            (event, canvas)
        };
        // Windows can dispatch another message while presenting. Keep this DIB
        // alive without holding a RefCell borrow over the window call.
        let (width, height, ..) = window_metrics(dpi);
        let ok = present_surface(self.hwnd, &canvas.surface, width, height);
        let mut st = self.shared.state.borrow_mut();
        if !st.is_current(&event) || self.shared.dpi.get() != dpi {
            return true;
        }
        st.surface = Some(canvas);
        ok
    }
}

// One surface and one static text mask per visible alert/DPI. No font, bitmap
// or full-frame scratch allocation is needed on the following 59 frames.
struct SpriteSurface {
    dpi: u32,
    surface: Surface,
    coverage: Vec<u8>,
}

impl SpriteSurface {
    fn create(dpi: u32, title: &str) -> Option<Self> {
        let (width, height, _, label_h, margin) = window_metrics(dpi);
        let label_w = width - margin * 2;
        let mut temp = Surface::create(label_w, label_h)?;
        let temp_len = (label_w * label_h * 4) as usize;
        temp.pixels_mut(temp_len).fill(0);
        let font = unsafe { create_font(scale(TEXT_FONT_DIP, dpi), 600) };
        if font.is_null() {
            return None;
        }
        let mut text = wide(title.strip_prefix("AgentMochi · ").unwrap_or(title));
        let mut rect = RECT {
            left: scale(6, dpi),
            top: 0,
            right: label_w - scale(6, dpi),
            bottom: label_h,
        };
        unsafe {
            let old_font = windows_sys::Win32::Graphics::Gdi::SelectObject(temp.hdc, font);
            SetBkMode(temp.hdc, TRANSPARENT as i32);
            SetTextColor(temp.hdc, 0x00FF_FFFF);
            DrawTextW(
                temp.hdc,
                text.as_mut_ptr(),
                text.len().saturating_sub(1) as i32,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            windows_sys::Win32::Graphics::Gdi::SelectObject(temp.hdc, old_font);
            DeleteObject(font);
            GdiFlush();
        }
        let coverage = temp
            .pixels_mut(temp_len)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| {
                ((u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]) + 1) / 3) as u8
            })
            .collect();
        Some(Self {
            dpi,
            surface: Surface::create(width, height)?,
            coverage,
        })
    }

    fn draw(&mut self, frames: &FrameSet, index: usize, dy: i32) {
        let (width, height, _, label_h, margin) = window_metrics(self.dpi);
        let pixels = self.surface.pixels_mut((width * height * 4) as usize);
        compose_into(pixels, dy, frames, index, width, height, self.dpi);
        let label_top = height - margin - label_h;
        let label_w = width - margin * 2;
        for (ly, row) in self.coverage.chunks_exact(label_w as usize).enumerate() {
            let start = (((label_top + ly as i32) * width + margin) * 4) as usize;
            for (px, &value) in pixels[start..].as_chunks_mut::<4>().0.iter_mut().zip(row) {
                if value > 0 {
                    blend_label(px, u32::from(value));
                }
            }
        }
    }
}

// 将 ClearType 三个通道的覆盖率取平均，在预乘 BGRA 底板上保留字形边缘。
fn blend_label(dst: &mut [u8], coverage: u32) {
    for (channel, ink) in dst.iter_mut().zip([238u32, 242, 255, 255]) {
        *channel = ((ink * coverage + u32::from(*channel) * (255 - coverage) + 127) / 255) as u8;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameAction {
    Hold,
    Paint,
    Hide,
}

impl CharState {
    fn advance(&mut self, elapsed_ms: u128, suppressed: bool) -> FrameAction {
        let Some(event) = &self.event else {
            // KillTimer does not remove an already queued WM_TIMER.
            return FrameAction::Hold;
        };
        if suppressed || event.expired(elapsed_ms) {
            return FrameAction::Hide;
        }
        let Visual::Sprite { state, .. } = event.visual else {
            return FrameAction::Hold;
        };
        let (Some(playback), Some(frames)) = (&mut self.playback, &mut self.frames) else {
            return FrameAction::Hide;
        };
        let previous = playback.index();
        if playback.advance_to((elapsed_ms / STEP_MS as u128) as usize)
            == PlaybackAction::HideAndRelease
        {
            return FrameAction::Hide;
        }
        let changed = if let Some(stream) = &mut self.stream {
            let old = stream.current();
            if !stream.advance(frames, hd_index(elapsed_ms)) {
                return FrameAction::Hide;
            }
            old != stream.current()
        } else {
            let count = frames.frames.len();
            motion(state, playback.index(), count) != motion(state, previous, count)
        };
        if changed {
            FrameAction::Paint
        } else {
            FrameAction::Hold
        }
    }
}

fn handle_timer(window: &CharacterWindow) {
    let suppressed = window.record_if_blocked();
    let action = {
        let mut st = window.shared.state.borrow_mut();
        let elapsed = st.started.elapsed().as_millis();
        st.advance(elapsed, suppressed)
    };
    match action {
        FrameAction::Hide => window.hide(),
        FrameAction::Paint if !window.render_current() => window.hide(),
        FrameAction::Paint => window.expire(),
        FrameAction::Hold => {}
    }
}

fn hd_index(ms: u128) -> usize {
    let duration = DURATION_MS as u128;
    (ms.min(duration - 1) * crate::hd::COUNT as u128 / duration) as usize
}

fn handle_left_up(window: &CharacterWindow) {
    let event = window
        .shared
        .state
        .borrow()
        .event
        .as_ref()
        .and_then(|e| e.alert.clone());
    if let Some(event) = event {
        window.hide();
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
    // TrackPopupMenuEx runs a nested message loop. A newer alert can be
    // painted before the user chooses a command for this one.
    let Some(shown) = window.shared.state.borrow().event.clone() else {
        return;
    };
    let Some(event) = &shown.alert else {
        return;
    };
    let language = event.language;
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
            &localized(language, "偏好设置…", "Settings…"),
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
        if window.shared.closed.get() {
            return;
        }
        match command {
            ID_IGNORE if window.shared.state.borrow().is_current(&shown) => {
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
                window.dismiss_account(event.provider, event.account_id);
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_SETHIGHCONTRAST, SPI_SETWORKAREA, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_SETTINGCHANGE,
        WM_SYSCOLORCHANGE,
    };
    match msg {
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE
            if !shared.placing.get()
                && (msg != WM_SETTINGCHANGE
                    || matches!(wparam as u32, SPI_SETWORKAREA | SPI_SETHIGHCONTRAST)) =>
        {
            let current = shared.state.borrow().event.clone();
            if let Some(event) = current
                && (window.record_if_blocked()
                    || event.expired(shared.state.borrow().started.elapsed().as_millis())
                    || !window.ensure_placed(&event)
                    || !window.render_current())
            {
                window.hide();
            }
            0
        }
        WM_TIMER if wparam == TIMER_ID => {
            handle_timer(&window);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,

        WM_LBUTTONUP | WM_RBUTTONUP
            if shared
                .state
                .borrow()
                .event
                .as_ref()
                .is_some_and(|e| e.alert.is_none()) =>
        {
            window.hide();
            0
        }
        WM_LBUTTONUP => {
            handle_left_up(&window);
            0
        }
        WM_RBUTTONUP => {
            handle_right_click(&window);
            0
        }
        WM_CLOSE => {
            window.hide();
            0
        }
        WM_DESTROY => unsafe {
            shared.closed.set(true);
            window.release();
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
    use agentmochi_core::alerts::EventKind;

    fn presentation(account_id: u64, kind: EventKind) -> Rc<Presentation> {
        with_alert(UiEvent::sample(account_id, kind))
    }

    fn with_alert(event: UiEvent) -> Rc<Presentation> {
        Rc::new(Presentation {
            visual: Visual::Sprite {
                state: CharacterState::from_event(event.kind),
                title: event.title.clone(),
            },
            alert: Some(event),
            position: AlertPosition::default(),
        })
    }

    #[test]
    fn weaker_alerts_cannot_displace_a_more_urgent_account() {
        use EventKind::*;
        let mut st = CharState::idle();
        assert!(!st.can_play(&UiEvent::sample(1, Error)));
        assert!(!st.can_play(&UiEvent::sample(1, Recovered)));
        st.event = Some(presentation(1, Sleepy));
        assert!(st.can_play(&UiEvent::sample(2, Panic)));
        assert!(st.can_play(&UiEvent::sample(2, Wilted)));
        st.event = Some(presentation(1, Wilted));
        assert!(!st.can_play(&UiEvent::sample(2, Sleepy)));
        assert!(!st.can_play(&UiEvent::sample(2, Panic)));
        assert!(st.can_play(&UiEvent::sample(2, Wilted)));
    }

    #[test]
    fn account_recovery_and_old_menu_actions_do_not_dismiss_a_replacement() {
        let mut st = CharState::idle();
        let old = presentation(1, EventKind::Sleepy);
        st.event = Some(old.clone());
        assert!(st.is_current(&old));
        st.event = Some(presentation(2, EventKind::Wilted));
        assert!(!st.is_current(&old));
        assert!(st.alert_for(Provider::Deepseek, 1).is_none());
        assert!(st.alert_for(Provider::Codex, 2).is_none());
        assert!(st.alert_for(Provider::Deepseek, 2).is_some());
        st.event = Some(presentation(1, EventKind::Sleepy));
        assert!(!st.is_current(&old));
    }

    #[test]
    fn elapsed_clock_handles_late_or_stale_timers_and_interrupted_playback() {
        let mut st = CharState::idle();
        assert_eq!(st.advance(5001, false), FrameAction::Hold);
        st.playback = Some(Playback::start(STEPS));
        st.event = Some(presentation(1, EventKind::Sleepy));
        st.frames = Some(FrameSet {
            width: 1,
            height: 1,
            delay_ms: 166,
            frames: vec![vec![0; 4]; 30],
            fallback: false,
        });
        assert_eq!(st.advance(0, false), FrameAction::Hold);
        assert_eq!(st.playback.as_ref().unwrap().index(), 0);
        assert_eq!(st.advance(2400, false), FrameAction::Paint);
        assert_eq!(st.advance(2400, false), FrameAction::Hold);
        assert_eq!(st.advance(4999, false), FrameAction::Paint);
        assert_eq!(st.advance(5000, false), FrameAction::Hide);
        assert_eq!(st.advance(5001, false), FrameAction::Hide);
        st.playback = Some(Playback::start(STEPS));
        assert_eq!(st.advance(20, true), FrameAction::Hide);
    }

    #[test]
    fn label_edges_preserve_glyph_coverage() {
        let mut px = [20, 22, 28, 232];
        blend_label(&mut px, 0);
        assert_eq!(px, [20, 22, 28, 232]);
        blend_label(&mut px, 128);
        assert_eq!(px, [129, 132, 142, 244]);
        blend_label(&mut px, 255);
        assert_eq!(px, [238, 242, 255, 255]);
    }
    #[test]
    fn real_alert_has_priority_over_every_preview_source() {
        let mut st = CharState::idle();
        assert!(st.current_alert().is_none());
        st.event = Some(Rc::new(Presentation {
            visual: Visual::Text(notice::Card {
                language: Language::ZhCn,
                more: 0,
            }),
            alert: None,
            position: AlertPosition::default(),
        }));
        assert!(st.current_alert().is_none());
        st.event = Some(presentation(1, EventKind::Wilted));
        assert!(st.current_alert().is_some());
    }
    #[test]
    fn an_active_quota_warning_expires_at_its_reset_even_before_the_first_second() {
        let mut st = CharState::idle();
        st.event = Some(with_alert(UiEvent {
            reset_at_unix: Some(0),
            ..UiEvent::sample(1, EventKind::Sleepy)
        }));
        assert_eq!(st.advance(200, false), FrameAction::Hide);
    }

    #[test]
    fn sixty_source_frames_follow_elapsed_time() {
        let mut indices: Vec<_> = (0..5000).step_by(25).map(hd_index).collect();
        indices.dedup();
        assert_eq!(indices, (0..60).collect::<Vec<_>>());
        assert_eq!(hd_index(2777), 33);
        assert_eq!(hd_index(4999), 59);
    }
    #[test]
    fn alert_timeline_keeps_sequences_anchored_and_legacy_poses_distinct() {
        for (state, pose) in [
            (CharacterState::Sleepy, 0),
            (CharacterState::Wilted, 1),
            (CharacterState::Panic, 2),
        ] {
            assert_eq!(motion(state, 21, 3), (pose, 0));
            for step in 0..STEPS {
                for n in [1, 6, 16, 30, 60] {
                    assert_eq!(motion(state, step, n), (step * n / STEPS, 0));
                }
                for n in [1, 3, 6] {
                    assert!(motion(state, step, n).0 < n);
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a private Win32 desktop, no account or skin needed"]
    fn desktop_notice_smoke() {
        use windows_sys::Win32::UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::*,
        };
        assert!(std::env::var_os("MOCHI_ISOLATED_DESKTOP").is_some());
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        TEST_SUPPRESSION.set(Some(false));
        let requests = Rc::new(RefCell::new(vec![]));
        let window = CharacterWindow::create(null_mut(), Rc::clone(&requests)).unwrap();
        let sample_preview = |position| Preview {
            position,
            language: Language::ZhCn,
            skin: None,
        };
        let mut position = AlertPosition::default();
        for display in std::iter::once(0).chain(alert_position::displays().iter().map(|d| d.id)) {
            for (x, y) in [(0, 0), (1000, 1000), (500, 500)] {
                position = AlertPosition { display, x, y };
                assert!(window.preview(sample_preview(position)));
                assert!(!window.active_alert());
                assert_ne!(window.hwnd, unsafe { GetForegroundWindow() });
                let dpi = unsafe { GetDpiForWindow(window.hwnd) };
                let mut actual = RECT::default();
                unsafe { GetWindowRect(window.hwnd, &mut actual) };
                let work = alert_position::work_area(position).unwrap();
                assert_eq!(
                    crate::overlay::rect_from(actual),
                    alert_position::placement(work, position, notice::size(96), dpi)
                        .unwrap()
                        .0
                );
                eprintln!("display={display} dpi={dpi} position={x},{y}");
                unsafe { SendMessageW(window.hwnd, WM_LBUTTONUP, 0, 0) };
                assert!(requests.borrow().is_empty());
                assert!(!window.playing());
            }
        }
        let event = UiEvent::sample(8, EventKind::Recovered);
        let settings = agentmochi_core::settings::AlertSettings::default();
        assert!(window.notify(event.clone(), 2, position));
        assert!(!window.preview(sample_preview(position)));
        assert!(window.active_alert());
        assert!(window.shared.state.borrow().playback.is_none());
        unsafe { SendMessageW(window.hwnd, WM_LBUTTONUP, 0, 0) };
        assert_eq!(requests.take(), [Request::Open(View::Account(8))]);
        assert!(!window.playing());
        for (quiet, enabled) in [(true, true), (false, false)] {
            assert!(window.notify(event.clone(), 0, position));
            window.reconcile(&settings, quiet, |_| enabled);
            assert!(!window.playing());
        }
        assert!(window.notify(event.clone(), 0, position));
        window.reconcile(
            &agentmochi_core::settings::AlertSettings {
                toast_enabled: false,
                ..settings
            },
            false,
            |_| true,
        );
        assert!(!window.playing());
        assert!(window.notify(event.clone(), 0, position));
        let start = window.shared.state.borrow().started;
        assert!(window.reconcile_event(&event));
        assert_eq!(window.shared.state.borrow().started, start);
        assert!(!window.reconcile_event(&UiEvent::sample(9, EventKind::Wilted)));
        assert!(window.playing());
        assert!(!window.reconcile_event(&UiEvent::sample(8, EventKind::Wilted)));
        assert!(!window.playing());
        let warning = UiEvent::sample(8, EventKind::Sleepy);
        for next in [
            UiEvent {
                metric_key: "weekly".into(),
                ..warning.clone()
            },
            UiEvent {
                period_key: "next".into(),
                ..warning.clone()
            },
        ] {
            assert!(window.notify(warning.clone(), 0, position));
            assert!(!window.reconcile_event(&next));
            assert!(!window.playing());
        }
        assert!(window.notify(event.clone(), 0, position));
        TEST_SUPPRESSION.set(Some(true));
        handle_timer(&window);
        assert!(!window.playing());
        TEST_SUPPRESSION.set(Some(false));
        assert!(window.last_suppression().is_some());
        assert!(window.notify(event.clone(), 0, position));
        let before_poll = Instant::now();
        TEST_SUPPRESSION.set(Some(true));
        assert!(window.dismiss_if_blocked());
        TEST_SUPPRESSION.set(Some(false));
        assert!(!window.playing());
        assert!(window.last_suppression().unwrap() >= before_poll);
        assert!(!window.notify(
            UiEvent {
                reset_at_unix: Some(0),
                ..event.clone()
            },
            0,
            position
        ));
        assert!(window.notify(event, 0, position));
        let start = window.shared.state.borrow().started;
        let mut msg = MSG::default();
        while window.playing() {
            assert!(start.elapsed().as_millis() < 5600);
            while unsafe { PeekMessageW(&mut msg, window.hwnd, 0, 0, PM_REMOVE) } != 0 {
                unsafe { DispatchMessageW(&msg) };
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        eprintln!("text notice {:?}", start.elapsed());
        assert!(start.elapsed().as_millis() >= DURATION_MS as u128);
        assert!(window.shared.state.borrow().event.is_none());
        assert_eq!(unsafe { KillTimer(window.hwnd, TIMER_ID) }, 0);
        window.destroy();
        TEST_SUPPRESSION.set(None);
    }

    #[test]
    #[ignore = "interactive Windows desktop with preview art beside the test executable"]
    fn desktop_alert_smoke() {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        // Match the tray's DPI context on the isolated test thread.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let window = CharacterWindow::create(null_mut(), Rc::new(RefCell::new(vec![]))).unwrap();
        let event = UiEvent::sample(1, EventKind::Recovered);
        assert!(!window.reconcile_event(&event));
        assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        if std::env::var_os("MOCHI_ISOLATED_DESKTOP").is_some() {
            let was_blocked = blocked();
            eprintln!("OS suppression on inactive desktop: {was_blocked}");
            if was_blocked {
                window.play(
                    UiEvent::sample(1, EventKind::Sleepy),
                    AlertPosition::default(),
                );
                assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
                assert!(window.shared.state.borrow().event.is_none());
            }
            TEST_SUPPRESSION.set(Some(false));
            window.play(
                UiEvent::sample(1, EventKind::Sleepy),
                AlertPosition::default(),
            );
            assert_ne!(unsafe { IsWindowVisible(window.hwnd) }, 0);
            TEST_SUPPRESSION.set(Some(true));
            handle_timer(&window);
            assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
            assert_eq!(unsafe { KillTimer(window.hwnd, TIMER_ID) }, 0);
            assert!(window.shared.state.borrow().surface.is_none());
            TEST_SUPPRESSION.set(Some(false));
        }
        let hd = std::env::var_os("MOCHI_HD_PROOF").is_some();
        let settings = agentmochi_core::settings::Settings::default();
        let mut notices = crate::tray::alerts::Notices::default();
        for kind in [EventKind::Sleepy, EventKind::Wilted, EventKind::Panic] {
            let event = UiEvent::sample(1, kind);
            let start = std::time::Instant::now();
            notices.route(
                &settings,
                vec![(start, crate::AlertChange::Show(event.clone()))],
                start,
                window.last_suppression(),
                |change| match change {
                    crate::AlertChange::Show(e) => window.reconcile_event(e),
                    crate::AlertChange::Clear(..) => panic!(),
                },
                |e| window.play(e, AlertPosition::default()),
            );
            assert!(
                notices.is_empty(),
                "visible sprite also requested a text alert"
            );
            assert!(window.playing());
            let started = window.shared.state.borrow().started;
            assert!(window.reconcile_event(&event));
            if kind == EventKind::Wilted {
                assert!(!window.play(
                    UiEvent::sample(2, EventKind::Sleepy),
                    AlertPosition::default()
                ));
            }
            assert_eq!(window.shared.state.borrow().started, started);
            assert!(!window.preview(Preview {
                position: AlertPosition::default(),
                language: Language::ZhCn,
                skin: Some(SpriteCue {
                    source: SpriteSource::Gemini,
                    kind,
                    title: "Preview".into()
                })
            }));
            assert_ne!(unsafe { IsWindowVisible(window.hwnd) }, 0);
            // The user can switch apps while this 15-second test runs.
            // Only activation of the alert window is a focus regression.
            assert_ne!(window.hwnd, unsafe { GetForegroundWindow() });
            assert_ne!(
                unsafe { GetWindowLongPtrW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE,
                0
            );
            let work = alert_position::work_area(AlertPosition::default()).unwrap();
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
                if hd { 336 } else { 240 }
            );
            eprintln!("initial presentation {:?}", start.elapsed());
            let mut shown = std::collections::BTreeSet::new();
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
                if hd { 1 } else { 30 }
            );
            let mut msg = MSG::default();
            while unsafe { IsWindowVisible(window.hwnd) } != 0 {
                if let Some(s) = &window.shared.state.borrow().stream {
                    shown.insert(s.current());
                }
                assert_ne!(window.hwnd, unsafe { GetForegroundWindow() });
                assert!(start.elapsed().as_millis() < 5500);
                while unsafe { PeekMessageW(&mut msg, window.hwnd, 0, 0, PM_REMOVE) } != 0 {
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            assert!((5000..5200).contains(&started.elapsed().as_millis()));
            assert!(!window.playing());
            assert!(notices.is_empty());
            eprintln!("{kind:?} playback {:?}", started.elapsed());
            assert_eq!(unsafe { KillTimer(window.hwnd, TIMER_ID) }, 0);
            let st = window.shared.state.borrow();
            if hd {
                eprintln!("HD frames {}", shown.len());
                assert_eq!(shown.len(), 60);
                assert!(st.stream.is_none());
            }
            assert!(
                st.surface.is_none()
                    && st.playback.is_none()
                    && st.frames.is_none()
                    && st.event.is_none()
            );
            drop(st);
        }
        if hd {
            assert!(window.preview(Preview {
                position: AlertPosition::default(),
                language: Language::ZhCn,
                skin: Some(SpriteCue {
                    source: SpriteSource::Gemini,
                    kind: EventKind::Panic,
                    title: "Preview".into()
                })
            }));
            unsafe {
                SendMessageW(window.hwnd, WM_LBUTTONUP, 0, 0);
            }
            assert!(window.shared.requests.borrow().is_empty());
            assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        }
        window.play(
            UiEvent::sample(1, EventKind::Sleepy),
            AlertPosition::default(),
        );
        let upgrade = UiEvent::sample(1, EventKind::Wilted);
        assert!(!window.reconcile_event(&upgrade));
        assert!(!window.playing());
        window.play(upgrade, AlertPosition::default());
        assert_eq!(
            window.shared.state.borrow().current_alert().map(|e| e.kind),
            Some(EventKind::Wilted)
        );
        assert!(!window.reconcile_event(&UiEvent::sample(2, EventKind::Recovered)));
        assert_ne!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        assert!(!window.reconcile_event(&UiEvent::sample(1, EventKind::Recovered)));
        assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        assert_eq!(unsafe { KillTimer(window.hwnd, TIMER_ID) }, 0);
        window.play(
            UiEvent::sample(1, EventKind::Sleepy),
            AlertPosition::default(),
        );
        assert_ne!(unsafe { IsWindowVisible(window.hwnd) }, 0);
        window.destroy();
        assert_eq!(unsafe { IsWindow(window.hwnd) }, 0);
        assert!(window.shared.closed.get());
        let st = window.shared.state.borrow();
        assert!(
            st.surface.is_none()
                && st.playback.is_none()
                && st.frames.is_none()
                && st.event.is_none()
                && st.stream.is_none()
        );
    }

    #[test]
    #[ignore = "local HD packs beside executable, isolated APPDATA and MOCHI_PROOF_DIR"]
    fn hd_gallery_proof() {
        use SpriteSource::*;
        use agentmochi_core::model::Provider;
        let root = std::path::PathBuf::from(std::env::var_os("MOCHI_PROOF_DIR").unwrap());
        for (i, source) in [
            Service(Provider::Deepseek),
            Service(Provider::Codex),
            Service(Provider::ClaudeCode),
            Service(Provider::Kimi),
            Service(Provider::Cursor),
            Gemini,
            Doubao,
            Qwen,
        ]
        .into_iter()
        .enumerate()
        {
            for (j, state) in [
                CharacterState::Sleepy,
                CharacterState::Wilted,
                CharacterState::Panic,
            ]
            .into_iter()
            .enumerate()
            {
                let (Some(mut stream), mut frames) = animation(source, state).unwrap() else {
                    panic!("HD pack missing")
                };
                let start = std::time::Instant::now();
                for index in 1..60 {
                    while stream.current() != index {
                        assert!(stream.advance(&mut frames, index));
                        assert!(start.elapsed().as_secs() < 10);
                        std::thread::yield_now();
                    }
                    if index == 31 {
                        for dpi in [96, 120, 144, 192] {
                            let (w, h, _, _, _) = window_metrics(dpi);
                            let pixels = compose_frame(0, &frames, 0, w, h, dpi);
                            assert!(
                                pixels
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .all(|p| p[..3].iter().all(|v| *v <= p[3]))
                            );
                            std::fs::write(
                                root.join(format!("{i}-{j}-{dpi}-{w}-{h}.bgra")),
                                pixels,
                            )
                            .unwrap();
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn playback_runs_five_seconds_then_stops_timer_and_hides() {
        let mut playback = Playback::start(STEPS);
        assert!(playback.timer_running);
        for expected in 1..STEPS {
            assert_eq!(
                playback.advance_to(expected),
                PlaybackAction::Repaint(expected)
            );
            assert!(playback.timer_running);
        }
        assert_eq!(playback.advance_to(STEPS), PlaybackAction::HideAndRelease);
        assert!(!playback.timer_running);
        // 重复 tick 不会复活定时器或重绘。
        assert_eq!(playback.advance_to(0), PlaybackAction::HideAndRelease);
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
        assert_eq!(playback.advance_to(1), PlaybackAction::HideAndRelease);
        assert!(!playback.timer_running);
        assert_eq!(playback.index(), 0);
        // 结束后再次收到定时器消息也不会重绘/复活。
        assert_eq!(playback.advance_to(0), PlaybackAction::HideAndRelease);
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
