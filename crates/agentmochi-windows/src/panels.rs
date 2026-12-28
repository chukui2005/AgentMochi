//! Shared tool-window lifetime and input. Never hold a UI borrow across modal calls.
use crate::{glass, interact::Request, overlay, tray::post_request, wide};
use agentmochi_ui::{egui::*, surface::Surface};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
mod nav;
pub use nav::{Symbol, account_nav, nav, picker, service_picker};
mod theme;
pub use theme::*;

pub trait Content: Sized + 'static {
    type Action;
    fn dismiss_filter(&mut self) -> bool {
        false
    }
    fn allow_close(&mut self) -> bool {
        true
    }
    fn closing(&mut self) {}
    const CLASS: &'static str;
    fn title(&self) -> String;
    fn draw(&mut self, ui: &mut Ui) -> Option<Self::Action>;
    fn dispatch(window: &Window<Self>, action: Self::Action);
}
pub struct Window<T: Content> {
    pub hwnd: HWND,
    pub tray_hwnd: HWND,
    pub requests: Rc<RefCell<Vec<Request>>>,
    pub state: RefCell<T>,

    scale: Cell<f32>,
    surface: RefCell<Option<Surface>>,
    title: RefCell<String>,
}
const WIDTH: f32 = 824.;
const HEIGHT: f32 = 574.;
impl<T: Content> Window<T> {
    pub fn build(
        tray_hwnd: HWND,
        requests: Rc<RefCell<Vec<Request>>>,
        state: T,
    ) -> Option<Rc<Self>> {
        let work = overlay::popup_work_area()?;
        let class = wide(T::CLASS);
        unsafe {
            let instance = GetModuleHandleW(null());
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc::<T>),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            });
            let scale = GetDpiForSystem() as f32 / 96.;
            let w = ((WIDTH * scale) as i32).min(work.width() - 16);
            let h = (((HEIGHT + 36.) * scale) as i32).min(work.height() - 16);
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                null(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                work.left + (work.width() - w) / 2,
                work.top + (work.height() - h) / 2,
                w,
                h,
                null_mut(), // Independent of the hidden tray owner for Alt+Tab.
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            // Borrow the static brand icon, never the changing quota icon.
            // The tray owns it until both independent windows have been destroyed.
            if !tray_hwnd.is_null() {
                let brand = GetClassLongPtrW(tray_hwnd, GCLP_HICON);
                if brand != 0 {
                    SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, brand as isize);
                    SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, brand as isize);
                }
            }
            let window = Rc::new(Self {
                hwnd,
                tray_hwnd,
                requests,
                state: RefCell::new(state),

                scale: Cell::new(scale),
                surface: RefCell::default(),
                title: RefCell::default(),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(window.clone()) as isize);
            Some(window)
        }
    }
    pub fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }
    pub fn open(&self) {
        self.redraw();
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            // StartupInfo can override the first ShowWindow in a hidden launch.
            if !self.visible() {
                ShowWindow(self.hwnd, SW_SHOW);
            }
            SetForegroundWindow(self.hwnd);
        }
    }
    pub(super) fn discard_surface(&self) {
        // Discard the old pixels, pending popups, and egui's edit history.
        self.surface.replace(None);
    }
    pub fn redraw(&self) {
        let title = self.state.borrow().title();
        if *self.title.borrow() != title {
            self.title.replace(title.clone());
            unsafe {
                SetWindowTextW(self.hwnd, wide(&title).as_ptr());
            }
        }
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }
    pub fn send(&self, request: Request) {
        post_request(self.tray_hwnd, &self.requests, request)
    }
    pub fn destroy(&self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
    pub fn screen(&self, p: Pos2) -> (i32, i32) {
        let mut pt = POINT {
            x: (p.x * self.scale.get()) as i32,
            y: (p.y * self.scale.get()) as i32,
        };
        unsafe {
            ClientToScreen(self.hwnd, &mut pt);
        }
        (pt.x, pt.y)
    }
    fn paint(&self) {
        let hwnd = self.hwnd;
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            let (w, h) = (r.right, r.bottom);
            KillTimer(hwnd, 1);
            if w <= 0 || h <= 0 || !self.visible() {
                EndPaint(hwnd, &ps);
                return;
            }
            let scale = (GetDpiForWindow(hwnd) as f32 / 96.)
                .min(w as f32 / WIDTH)
                .min(h as f32 / HEIGHT);
            self.scale.set(scale);
            let hc = glass::contrast();
            let mut action = None;
            let (delay, copy) = {
                let mut slot = self.surface.borrow_mut();
                let surface = slot.get_or_insert_with(Surface::default);
                let out = surface.frame(w as usize, h as usize, scale, |ui| {
                    background(ui);
                    if let Some(a) = self.state.borrow_mut().draw(ui) {
                        action = Some(a)
                    }
                });
                if hc {
                    glass::high_contrast(surface.pixels.as_flattened_mut())
                }
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                SetDIBitsToDevice(
                    dc,
                    0,
                    0,
                    w as u32,
                    h as u32,
                    0,
                    0,
                    0,
                    h as u32,
                    surface.pixels.as_ptr().cast(),
                    &bmi,
                    DIB_RGB_COLORS,
                );
                out
            };
            EndPaint(hwnd, &ps);
            if delay.as_millis() < u32::MAX as u128 {
                SetTimer(hwnd, 1, (delay.as_millis() as u32).max(16), None);
            }
            if let Some(text) = copy {
                clipboard(hwnd, Some(text));
            }
            if self.state.borrow().title() != *self.title.borrow() {
                self.redraw();
            }
            if let Some(a) = action {
                T::dispatch(self, a);
                self.redraw();
            }
        }
    }
}
fn clipboard(hwnd: HWND, write: Option<String>) -> Option<String> {
    const UNICODE: u32 = 13;
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let mut result = None;
        if let Some(text) = write {
            let data = wide(&text);
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
            if !mem.is_null() {
                let p = GlobalLock(mem).cast::<u16>();
                if !p.is_null() {
                    p.copy_from_nonoverlapping(data.as_ptr(), data.len());
                    GlobalUnlock(mem);
                }
                if p.is_null() || EmptyClipboard() == 0 || SetClipboardData(UNICODE, mem).is_null()
                {
                    GlobalFree(mem);
                }
            }
        } else {
            let mem = GetClipboardData(UNICODE);
            if !mem.is_null() {
                let p = GlobalLock(mem).cast::<u16>();
                if !p.is_null() {
                    let s = std::slice::from_raw_parts(p, (GlobalSize(mem) / 2).min(4096));
                    result = Some(String::from_utf16_lossy(
                        &s[..s.iter().position(|v| *v == 0).unwrap_or(s.len())],
                    ));
                    GlobalUnlock(mem);
                }
            }
        }
        CloseClipboard();
        result
    }
}
fn key(w: usize) -> Option<Key> {
    Some(match w {
        8 => Key::Backspace,
        9 => Key::Tab,
        13 => Key::Enter,
        32 => Key::Space,
        33 => Key::PageUp,
        34 => Key::PageDown,
        35 => Key::End,
        36 => Key::Home,
        37 => Key::ArrowLeft,
        38 => Key::ArrowUp,
        39 => Key::ArrowRight,
        40 => Key::ArrowDown,
        46 => Key::Delete,
        65 => Key::A,
        67 => Key::C,
        70 => Key::F,
        86 => Key::V,
        88 => Key::X,
        89 => Key::Y,
        90 => Key::Z,
        _ => return None,
    })
}
unsafe extern "system" fn proc<T: Content>(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window<T>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        Rc::increment_strong_count(ptr);
        let win = Rc::from_raw(ptr);
        let ctrl = GetKeyState(17) < 0;
        let modifiers = Modifiers {
            ctrl,
            command: ctrl,
            shift: GetKeyState(16) < 0,
            alt: GetKeyState(18) < 0,
            ..Default::default()
        };
        let mut events = vec![];
        match msg {
            WM_PAINT => {
                win.paint();
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_CLOSE | WM_KEYDOWN if msg == WM_CLOSE || wp == 27 => {
                if msg == WM_KEYDOWN
                    && (lp & (1 << 30) != 0
                        || win
                            .surface
                            .borrow()
                            .as_ref()
                            .is_some_and(Surface::dismiss_popup)
                        || win.state.borrow_mut().dismiss_filter())
                {
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
                if !win.state.borrow_mut().allow_close() {
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
                win.state.borrow_mut().closing();
                ShowWindow(hwnd, SW_HIDE);
                KillTimer(hwnd, 1);
                win.discard_surface();
                // A synchronous WM_CLOSE can be dispatched from inside GetMessage.
                // Wake the standalone editor loop so it can exit immediately.
                if win.tray_hwnd.is_null() {
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                }
                return 0;
            }
            WM_TIMER if wp == 1 => {
                KillTimer(hwnd, 1);
            }
            WM_DPICHANGED => {
                let r = &*(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            _ if glass::changed(msg) => {}
            WM_SETFOCUS | WM_KILLFOCUS => events.push(Event::WindowFocused(msg == WM_SETFOCUS)),
            0x02a3 => events.push(Event::PointerGone),
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let pos = pos2(lp as i16 as f32, (lp >> 16) as i16 as f32) / win.scale.get();
                events.push(Event::PointerMoved(pos));
                if msg == WM_MOUSEMOVE {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    });
                } else {
                    if msg == WM_LBUTTONDOWN {
                        SetFocus(hwnd);
                        SetCapture(hwnd);
                    } else {
                        ReleaseCapture();
                    }
                    events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: msg == WM_LBUTTONDOWN,
                        modifiers,
                    });
                }
            }
            WM_MOUSEWHEEL => events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., (wp >> 16) as i16 as f32 * 0.45),
                phase: TouchPhase::Move,
                modifiers,
            }),
            WM_KEYDOWN | WM_KEYUP => {
                if ctrl && msg == WM_KEYDOWN && matches!(wp, 67 | 86 | 88) {
                    match wp {
                        67 => events.push(Event::Copy),
                        88 => events.push(Event::Cut),
                        _ => {
                            if let Some(text) = clipboard(hwnd, None) {
                                events.push(Event::Paste(text))
                            }
                        }
                    }
                } else if let Some(key) = key(wp) {
                    events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed: msg == WM_KEYDOWN,
                        repeat: lp & (1 << 30) != 0 && msg == WM_KEYDOWN,
                        modifiers,
                    });
                }
            }
            WM_CHAR if !ctrl && wp >= 32 && wp != 127 => {
                if let Some(c) = char::from_u32(wp as u32) {
                    events.push(Event::Text(c.to_string()));
                }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        if let Some(s) = win.surface.borrow_mut().as_mut() {
            s.input.modifiers = modifiers;
            s.input.events.extend(events);
            if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS) {
                s.input.focused = msg == WM_SETFOCUS;
            }
        }
        InvalidateRect(hwnd, null(), 0);
        if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN | WM_KEYUP) {
            UpdateWindow(hwnd);
        }
        0
    }
}
