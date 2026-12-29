//! One short-lived native popup on the tray thread. Only the loader touches disk.
mod view;
use crate::{
    interact::{Request, View},
    overlay,
    tray::post_request,
    wide,
};
use agentmochi_ui::{
    Action, Board, Loader, dashboard::View as Dashboard, egui::Key, surface::Surface,
};
use std::{
    cell::RefCell,
    mem::size_of,
    ptr::null_mut,
    rc::Rc,
    sync::mpsc::{self, Receiver},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
};

// Reset by native repaints. This is a one-shot idle deadline, independent
// of the two local data timers. Allow back-to-back switches to share the GPU.
const DROP_RENDER_CACHE: usize = 3;
const DRAW_IDLE_MS: u32 = 350;
const READING_DEADLINE: usize = 4;
// Activation can change synchronously twice before posted messages are read.
// Keep automatic dismissal separate from explicit close and navigation.
const DISMISS_IF_INACTIVE: u32 = WM_APP + 1;

struct Popup {
    hwnd: HWND,
    tray: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    board: Option<Board>,
    fallback: Option<Box<Surface>>,
    glass: bool,
    view: Dashboard,
    armed_reading: Option<i64>,
    renderer: view::Renderer,
    rx: Receiver<Board>,
    _cancel: mpsc::Sender<()>,
    scale: f32,
    w: i32,
    h: i32,
}
thread_local! {static STATE:RefCell<Option<Popup>>=const{RefCell::new(None)};}

pub(super) fn is_open(tray: HWND) -> bool {
    STATE.with(|state| {
        // During a re-entrant paint, err on the side of not covering the popup.
        match state.try_borrow() {
            Ok(s) => s.as_ref().is_some_and(|p| p.tray == tray),
            Err(_) => true,
        }
    })
}

/// An open popup can still hold unredacted pixels or an in-flight load.
/// Discard both immediately, without waiting for the next periodic reload.
pub(super) fn close_unprotected(tray: HWND) {
    let hwnd = STATE.with(|s| {
        let state = s.try_borrow().ok()?;
        let p = state.as_ref()?;
        (p.tray == tray).then_some(p.hwnd)
    });
    if let Some(hwnd) = hwnd {
        // WM_DESTROY releases STATE synchronously, outside the borrow above.
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

pub(super) fn first_preferences(tray: HWND, account: Option<u64>, en: bool) {
    let changed = STATE.with(|state| {
        let mut slot = state.try_borrow_mut().ok()?;
        let popup = slot.as_mut()?;
        (popup.tray == tray && popup.view.first_preferences(account, en)).then_some(popup.hwnd)
    });
    if let Some(hwnd) = changed {
        unsafe {
            InvalidateRect(hwnd, null_mut(), 0);
        }
    }
}

pub(super) fn switch_from_taskbar(tray: HWND, id: u64) -> bool {
    let hwnd = STATE.with(|s| {
        let mut state = s.try_borrow_mut().ok()?;
        let p = state.as_mut()?;
        (p.tray == tray && p.view.switch_from_taskbar(id)).then_some(p.hwnd)
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            InvalidateRect(hwnd, null_mut(), 0);
        }
        return true;
    }
    false
}

pub fn show(
    tray: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    load: Loader,
    id: Option<u64>,
    en: bool,
    no_accounts: bool,
) -> bool {
    let Some(r) = overlay::popup_work_area() else {
        return false;
    };
    unsafe {
        let class = wide("AgentMochiDashboard");
        let instance = GetModuleHandleW(null_mut());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let existing = FindWindowW(class.as_ptr(), null_mut());
        if !existing.is_null() && GetWindow(existing, GW_OWNER) == tray {
            DestroyWindow(existing);
            return true;
        }
        let scale = (GetDpiForSystem() as f32 / 96.)
            .min((r.right - r.left - 16) as f32 / 440.)
            .min((r.bottom - r.top - 16) as f32 / 526.);
        if scale < 0.5 {
            return false;
        }
        let initial = if no_accounts {
            agentmochi_ui::EMPTY_HEIGHT
        } else {
            agentmochi_ui::FULL_HEIGHT
        };
        let (w, h) = (
            (440. * scale).ceil() as i32,
            (initial * scale).ceil() as i32,
        );
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("AgentMochi").as_ptr(),
            WS_POPUP | WS_CAPTION | WS_THICKFRAME,
            r.right - w - 8,
            r.bottom - h - 8,
            w,
            h,
            tray,
            null_mut(),
            instance,
            null_mut(),
        );
        if hwnd.is_null() {
            return false;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let (cancel, stop) = mpsc::channel();
        if std::thread::Builder::new()
            .name("local-dashboard".into())
            .spawn(move || {
                while tx.send(load()).is_ok() {
                    if !matches!(
                        stop.recv_timeout(std::time::Duration::from_secs(30)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .is_err()
        {
            DestroyWindow(hwnd);
            return false;
        }

        STATE.with(|s| {
            s.replace(Some(Popup {
                hwnd,
                tray,
                requests,
                view: Dashboard::new(id, en),
                armed_reading: None,
                renderer: view::Renderer::default(),
                fallback: None,
                board: None,
                glass: false,
                rx,
                _cancel: cancel,
                scale,
                w,
                h,
            }))
        });
        let glass = crate::glass::configure(hwnd, -1, 0);
        STATE.with(|s| {
            if let Some(p) = s.borrow_mut().as_mut() {
                p.glass = glass;
            }
        });
        set_shape(hwnd, glass, scale, w, h);
        SetTimer(hwnd, 1, 75, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        true
    }
}
fn set_shape(hwnd: HWND, glass: bool, scale: f32, w: i32, h: i32) {
    unsafe {
        if glass {
            SetWindowRgn(hwnd, null_mut(), 0);
            return;
        }
        let corner = (16. * scale) as i32;
        let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, corner, corner);
        if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
            DeleteObject(region);
        }
    }
}

fn fit_board(hwnd: HWND) {
    // Resizing can re-enter the window procedure. Release STATE before doing so.
    let resize = STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        let popup = state.as_mut()?;
        let height = (popup.board.as_ref()?.height() * popup.scale).ceil() as i32;
        if height == popup.h {
            return None;
        }
        popup.h = height;
        popup.renderer = view::Renderer::default();
        popup.view.leave();
        Some((popup.glass, popup.scale, popup.w, popup.h))
    });
    if let Some((glass, scale, w, h)) = resize {
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect) != 0 {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.bottom - h,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        set_shape(hwnd, glass, scale, w, h);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE => return 0,
            WM_NCHITTEST => return HTCLIENT as isize,
            m if crate::glass::changed(m) => {
                let glass = crate::glass::configure(hwnd, -1, 0);
                let shape = STATE.with(|s| {
                    if let Ok(mut slot) = s.try_borrow_mut()
                        && let Some(p) = slot.as_mut()
                    {
                        p.glass = glass;
                        p.renderer = view::Renderer::default();
                        return Some((p.scale, p.w, p.h));
                    }
                    None
                });
                if let Some((scale, w, h)) = shape {
                    set_shape(hwnd, glass, scale, w, h);
                }
                InvalidateRect(hwnd, null_mut(), 0);
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
            }
            WM_DESTROY => {
                STATE.with(|s| s.replace(None));
            }
            WM_KEYDOWN if wp == 27 => {
                DestroyWindow(hwnd);
            }
            WM_KEYDOWN if matches!(wp, 9 | 13 | 32 | 35 | 36 | 37 | 39) => {
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        let shift =
                            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(16) < 0;
                        p.view.key(
                            match wp {
                                13 => Key::Enter,
                                32 => Key::Space,
                                35 => Key::End,
                                36 => Key::Home,
                                37 => Key::ArrowLeft,
                                39 => Key::ArrowRight,
                                _ => Key::Tab,
                            },
                            shift,
                        );
                    }
                });
                InvalidateRect(hwnd, null_mut(), 0);
                UpdateWindow(hwnd);
            }
            WM_ACTIVATE if wp & 65535 == 0 => {
                PostMessageW(hwnd, DISMISS_IF_INACTIVE, 0, 0);
            }
            DISMISS_IF_INACTIVE => {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
                if GetActiveWindow() != hwnd && GetForegroundWindow() != hwnd {
                    DestroyWindow(hwnd);
                }
            }
            WM_TIMECHANGE | WM_TIMER if msg == WM_TIMECHANGE || wp == READING_DEADLINE => {
                // Redraw cached data once. Never reload the provider or history here.
                KillTimer(hwnd, READING_DEADLINE);
                STATE.with_borrow_mut(|state| {
                    if let Some(p) = state.as_mut() {
                        p.armed_reading = None;
                    }
                });
                InvalidateRect(hwnd, null_mut(), 0);
            }
            WM_TIMER if wp == DROP_RENDER_CACHE => {
                KillTimer(hwnd, DROP_RENDER_CACHE);
                // Drop the COM target outside the borrow (COM can re-enter).
                // Keep the pixel buffer available for the next repaint.
                let released = STATE.with(|s| {
                    let mut state = s.borrow_mut();
                    let p = state.as_mut()?;
                    p.renderer.surface.take()
                });
                drop(released);
            }
            WM_TIMER => {
                let mut disconnected = false;
                let ready = STATE.with(|s| {
                    let mut state = s.borrow_mut();
                    let Some(p) = state.as_mut() else {
                        return false;
                    };

                    match p.rx.try_recv() {
                        Ok(data) => p.board = Some(data),
                        Err(mpsc::TryRecvError::Disconnected) => {
                            KillTimer(hwnd, 1);
                            KillTimer(hwnd, 2);
                            disconnected = true;
                            p.board.get_or_insert_default();
                            return true;
                        }
                        _ => {
                            return p
                                .view
                                .next_reading_change()
                                .is_some_and(|when| when <= agentmochi_ui::now());
                        }
                    }
                    true
                });
                if ready {
                    fit_board(hwnd);
                    if wp == 1 && !disconnected {
                        KillTimer(hwnd, 1);
                        SetTimer(hwnd, 2, 15000, None);
                    }
                    InvalidateRect(hwnd, null_mut(), 0);
                }
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        p.view.leave();
                    }
                });
                InvalidateRect(hwnd, null_mut(), 0);
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                if msg == WM_MOUSEMOVE {
                    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                        TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                    };
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    });
                }
                let repaint = STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        let pos = [
                            lp as i16 as f32 / p.scale,
                            (lp >> 16) as i16 as f32 / p.scale,
                        ];
                        let changed = p.view.move_pointer(pos);
                        if msg == WM_MOUSEMOVE {
                            return changed;
                        }
                        p.view.mouse(msg == WM_LBUTTONDOWN, pos);
                    }
                    true
                });
                if repaint {
                    InvalidateRect(hwnd, null_mut(), 0);
                }
                if msg != WM_MOUSEMOVE {
                    // Both painters consume the click before drawing this frame.
                    UpdateWindow(hwnd);
                }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        let (w, h) = (p.w, p.h);
                        let hc = crate::glass::contrast();
                        let board = p.board.as_ref();
                        let at = agentmochi_ui::now();
                        let action = p.view.update(board);
                        // Only change the painter on failure. Keep the user's
                        // account, selected metric, focus and pending action.
                        // Present this selection once. An asynchronous overlay of
                        // the previous page can appear after the new page is visible.
                        let native = p.fallback.is_none()
                            && p.renderer
                                .render(
                                    &mut p.view,
                                    board,
                                    at,
                                    [w as u32, h as u32],
                                    p.scale,
                                    p.glass && !hc,
                                )
                                .is_ok();
                        let pixels = if native {
                            if hc {
                                crate::glass::high_contrast(&mut p.renderer.pixels)
                            }
                            p.renderer.pixels.as_ptr()
                        } else {
                            p.renderer = view::Renderer::default();
                            let ui = p.fallback.get_or_insert_with(Box::default);
                            p.view.software(
                                ui,
                                board,
                                at,
                                [w as usize, h as usize],
                                p.scale,
                                crate::icon::logo,
                            );
                            if hc {
                                crate::glass::high_contrast(ui.pixels.as_flattened_mut())
                            }
                            ui.pixels.as_ptr().cast::<u8>()
                        };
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
                            pixels.cast(),
                            &bmi,
                            DIB_RGB_COLORS,
                        );
                        let deadline = p.view.next_reading_change();
                        if deadline != p.armed_reading {
                            if let Some(when) = deadline {
                                let seconds = u32::try_from(when.saturating_sub(at).max(1))
                                    .unwrap_or(u32::MAX);
                                let timer = SetTimer(
                                    hwnd,
                                    READING_DEADLINE,
                                    seconds.saturating_mul(1000),
                                    None,
                                );
                                p.armed_reading = (timer != 0).then_some(when);
                            } else {
                                KillTimer(hwnd, READING_DEADLINE);
                                p.armed_reading = None;
                            }
                        }
                        if native && SetTimer(hwnd, DROP_RENDER_CACHE, DRAW_IDLE_MS, None) == 0 {
                            // A failed timer must not pin a renderer indefinitely.
                            PostMessageW(hwnd, WM_TIMER, DROP_RENDER_CACHE, 0);
                        }
                        if action != Action::None {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                        if action == Action::AddAccount {
                            post_request(p.tray, &p.requests, Request::OpenAccounts);
                        } else if let Action::Relay(id) = action {
                            post_request(p.tray, &p.requests, Request::OpenRelay(id));
                        } else if action == Action::Settings {
                            post_request(p.tray, &p.requests, Request::OpenSettings);
                        } else if let Action::Details(id) = action {
                            post_request(p.tray, &p.requests, Request::Open(View::Account(id)));
                        }
                    }
                });
                EndPaint(hwnd, &ps);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

#[cfg(test)]
mod desktop;

#[test]
#[ignore = "Opens a synthetic dashboard and checks both input paths"]
fn desktop_dashboard_keyboard() {
    use windows_sys::Win32::UI::HiDpi::*;
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide("AgentMochiDashboard");
        assert!(
            FindWindowW(class.as_ptr(), null_mut()).is_null(),
            "Close the existing dashboard first"
        );
        let owner = CreateWindowExW(
            0,
            windows_sys::core::w!("STATIC"),
            null_mut(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        );
        assert!(!owner.is_null());
        for software in [false, true] {
            let queue = Rc::new(RefCell::new(Vec::new()));
            assert!(show(
                owner,
                queue.clone(),
                Box::new(Board::default),
                None,
                false,
                true
            ));
            let h = FindWindowW(class.as_ptr(), null_mut());
            assert_eq!(GetWindow(h, GW_OWNER), owner);
            let work = overlay::popup_work_area().unwrap();
            let mut bounds = RECT::default();
            assert_ne!(GetWindowRect(h, &mut bounds), 0);
            assert_eq!(
                (bounds.right, bounds.bottom),
                (work.right - 8, work.bottom - 8)
            );
            assert!(bounds.top >= work.top && bounds.left >= work.left);
            STATE.with(|s| {
                let mut state = s.borrow_mut();
                let p = state.as_mut().unwrap();
                p.board = Some(Board::default());
                if software {
                    p.fallback = Some(Box::default());
                }
            });
            SendMessageW(h, WM_SYSCOLORCHANGE, 0, 0);
            UpdateWindow(h);
            if !software {
                let pixels = STATE.with(|s| {
                    let state = s.borrow();
                    let renderer = &state.as_ref().unwrap().renderer;
                    assert!(renderer.surface.is_some());
                    renderer.pixels.clone()
                });
                SendMessageW(h, WM_TIMER, DROP_RENDER_CACHE, 0);
                STATE.with(|s| {
                    let state = s.borrow();
                    let popup = state.as_ref().unwrap();
                    assert!(popup.renderer.surface.is_none());
                    assert!(popup.renderer.pixels == pixels);
                });
                InvalidateRect(h, null_mut(), 0);
                UpdateWindow(h);
                STATE.with(|s| {
                    let state = s.borrow();
                    let renderer = &state.as_ref().unwrap().renderer;
                    assert!(renderer.surface.is_some());
                    assert!(renderer.pixels == pixels);
                });
            }
            for k in [9, 13] {
                SendMessageW(h, WM_KEYDOWN, k, 0);
            }
            assert!(matches!(queue.borrow().as_slice(), [Request::OpenSettings]));
            assert_eq!(
                STATE.with(|s| s.borrow().as_ref().unwrap().fallback.is_some()),
                software
            );
            DestroyWindow(h);
        }
        DestroyWindow(owner);
    }
}
