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
mod caption;
pub(crate) mod dialog;
mod nav;
pub use nav::{Symbol, account_nav, nav, picker, service_picker};
mod theme;
pub use theme::*;

pub trait Content: Sized + 'static {
    type Action;
    /// Return true to consume Esc while keeping the tool window open.
    fn handle_escape(&mut self) -> bool {
        false
    }
    fn allow_close(&mut self) -> bool {
        true
    }
    fn closing(&mut self) {}
    const CLASS: &'static str;
    const SIZE: [f32; 2] = [824., 574.];
    fn title(&self) -> String;
    fn english(&self) -> bool;
    fn frame(&mut self, ui: &mut Ui) -> (Option<Self::Action>, Option<caption::Action>) {
        background(ui);
        let content = self.draw(ui);
        (content, caption::buttons(ui, self.english()))
    }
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
fn size_for<T: Content>(work: overlay::Rect, dpi: u32) -> (i32, i32) {
    let [width, height] = T::SIZE;
    let scale = (overlay::normalize_dpi(dpi) as f32 / 96.)
        .min((work.width() - 16).max(1) as f32 / width)
        .min((work.height() - 16).max(1) as f32 / height);
    (
        (width * scale).round().max(1.) as i32,
        (height * scale).round().max(1.) as i32,
    )
}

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
            let (w, h) = size_for::<T>(work, GetDpiForSystem());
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
            // After a primary monitor change the system DPI can be stale.
            let dpi = GetDpiForWindow(hwnd);
            let (cw, ch) = size_for::<T>(work, dpi);
            if (cw, ch) != (w, h) {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    work.left + (work.width() - cw) / 2,
                    work.top + (work.height() - ch) / 2,
                    cw,
                    ch,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let scale = (dpi as f32 / 96.)
                .min(cw as f32 / T::SIZE[0])
                .min(ch as f32 / T::SIZE[1]);
            use windows_sys::Win32::Graphics::Dwm::{
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
            };
            // On earlier Windows versions the frame keeps its default corners.
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&DWMWCP_ROUND as *const i32).cast(),
                size_of::<i32>() as u32,
            );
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
    /// Present a pending mask before signalling that privacy is in effect.
    pub(super) fn flush_redraw(&self) {
        unsafe { UpdateWindow(self.hwnd) };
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
                .min(w as f32 / T::SIZE[0])
                .min(h as f32 / T::SIZE[1]);
            self.scale.set(scale);
            let hc = glass::contrast();
            let (mut action, mut command) = (None, None);
            let (delay, copy) = {
                let mut slot = self.surface.borrow_mut();
                let surface = slot.get_or_insert_with(Surface::default);
                let out = surface.frame(w as usize, h as usize, scale, |ui| {
                    (action, command) = self.state.borrow_mut().frame(ui);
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
            // Post after EndPaint and all surface/state borrows. WM_CLOSE
            // runs the same pending-save guard and cleanup as Alt+F4.
            if let Some(command) = command {
                match command {
                    caption::Action::Minimize => {
                        PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0)
                    }
                    caption::Action::Close => PostMessageW(hwnd, WM_CLOSE, 0, 0),
                };
            } else if let Some(a) = action {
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
        // WM_NCCALCSIZE already arrives during CreateWindowEx. Keep WS_CAPTION
        // for shell semantics, but let the client cover the entire window.
        match msg {
            WM_NCCALCSIZE | WM_NCPAINT => return 0,
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wp, -1),
            _ => {}
        }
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
            WM_NCHITTEST => {
                let mut pt = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                let mut client = RECT::default();
                ScreenToClient(hwnd, &mut pt);
                GetClientRect(hwnd, &mut client);
                let scale = win.scale.get();
                if caption::can_drag(
                    client.right as f32 / scale,
                    pos2(pt.x as f32, pt.y as f32) / scale,
                ) {
                    return HTCAPTION as LRESULT;
                }
                return HTCLIENT as LRESULT;
            }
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
                        || win.state.borrow_mut().handle_escape())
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
            WM_DPICHANGED if lp != 0 => {
                let r = &*(lp as *const RECT);
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let mut bounds = *r;
                if GetMonitorInfoW(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST), &mut mi) != 0 {
                    let a = mi.rcWork;
                    let (w, h) = size_for::<T>(
                        overlay::Rect::new(a.left, a.top, a.right, a.bottom),
                        wp as u16 as u32,
                    );
                    bounds.left = r.left.clamp(a.left, (a.right - w).max(a.left));
                    bounds.top = r.top.clamp(a.top, (a.bottom - h).max(a.top));
                    bounds.right = bounds.left + w;
                    bounds.bottom = bounds.top + h;
                }
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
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
