//! One short-lived native popup on the tray thread. Only the loader touches disk.
mod transition;
mod view;
use crate::{
    interact::{Request, View},
    overlay,
    tray::post_request,
    wide,
};
use agentmochi_ui::{Action, Board, Dashboard, Event, Loader, Modifiers, PointerButton, pos2};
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

struct Popup {
    tray: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    board: Option<Board>,
    fallback: Option<Dashboard>,
    id: Option<u64>,
    en: bool,
    view: view::ViewState,
    previous: Vec<u8>,
    transition: Option<transition::Transition>,
    rx: Receiver<Board>,
    _cancel: mpsc::Sender<()>,
    scale: f32,
    w: i32,
    h: i32,
}
thread_local! {static STATE:RefCell<Option<Popup>>=const{RefCell::new(None)};}

pub fn show(
    tray: HWND,
    requests: Rc<RefCell<Vec<Request>>>,
    load: Loader,
    id: Option<u64>,
    en: bool,
) -> bool {
    let Some(m) = overlay::primary_monitor() else {
        return false;
    };
    let r = m.work;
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
        let (w, h) = ((440. * scale).ceil() as i32, (526. * scale).ceil() as i32);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            wide("AgentMochi").as_ptr(),
            WS_POPUP,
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
                tray,
                requests,
                view: view::ViewState::new(id, en),
                previous: vec![],
                transition: None,
                fallback: None,
                board: None,
                id,
                en,
                rx,
                _cancel: cancel,
                scale,
                w,
                h,
            }))
        });
        let corner = (32. * scale) as i32;
        let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, corner, corner);
        if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
            DeleteObject(region);
        }
        SetTimer(hwnd, 1, 75, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        true
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CLOSE => {
                DestroyWindow(hwnd);
            }
            WM_DESTROY => {
                STATE.with(|s| s.replace(None));
            }
            WM_KEYDOWN if wp == 27 => {
                DestroyWindow(hwnd);
            }
            WM_KEYDOWN if matches!(wp, 9 | 13 | 32 | 37 | 39) => {
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        p.view.key(
                            wp,
                            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(16) < 0,
                        )
                    }
                });
                InvalidateRect(hwnd, null_mut(), 0);
            }
            WM_ACTIVATE if wp & 65535 == 0 => {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            WM_TIMER => {
                let ready = STATE.with(|s| {
                    let mut state = s.borrow_mut();
                    let Some(p) = state.as_mut() else {
                        return false;
                    };

                    match p.rx.try_recv() {
                        Ok(data) => p.board = Some(data),
                        Err(mpsc::TryRecvError::Disconnected) => p.board = Some(Board::default()),
                        _ => return p.board.is_some(),
                    }
                    true
                });
                if ready {
                    if wp == 1 {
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
                        p.view.pointer = None;
                        if let Some(ui) = p.fallback.as_mut() {
                            ui.events.push(Event::PointerGone);
                        }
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
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        let pos = pos2(
                            lp as i16 as f32 / p.scale,
                            (lp >> 16) as i16 as f32 / p.scale,
                        );
                        p.view.pointer = Some([pos.x, pos.y]);
                        p.view.mouse(msg, [pos.x, pos.y]);
                        if let Some(ui) = p.fallback.as_mut() {
                            ui.events.push(Event::PointerMoved(pos));
                            if msg != WM_MOUSEMOVE {
                                ui.events.push(Event::PointerButton {
                                    pos,
                                    button: PointerButton::Primary,
                                    pressed: msg == WM_LBUTTONDOWN,
                                    modifiers: Modifiers::NONE,
                                });
                            }
                        }
                    }
                });
                InvalidateRect(hwnd, null_mut(), 0);
                if msg != WM_MOUSEMOVE {
                    UpdateWindow(hwnd);
                    if msg == WM_LBUTTONUP {
                        InvalidateRect(hwnd, null_mut(), 0);
                    }
                }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                STATE.with(|s| {
                    if let Some(p) = s.borrow_mut().as_mut() {
                        let (w, h) = (p.w, p.h);
                        let animate = p.view.changing()
                            && !p.previous.is_empty()
                            && transition::Transition::enabled();
                        let frame = p.view.render(p.board.as_ref(), w as u32, h as u32, p.scale);
                        let (action, pixels) = match &frame {
                            Ok((action, bytes)) => {
                                p.fallback = None;
                                (*action, bytes.as_ptr())
                            }
                            Err(_) => {
                                let ui =
                                    p.fallback.get_or_insert_with(|| Dashboard::new(p.id, p.en));
                                ui.board = p.board.take();
                                let action = ui.frame(w as usize, h as usize, p.scale);
                                p.board = ui.board.take();
                                (action, ui.pixels.as_ptr().cast::<u8>())
                            }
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
                        if let Ok((_, bytes)) = frame {
                            if animate {
                                if p.transition.is_none() {
                                    p.transition = transition::Transition::new(hwnd).ok();
                                }
                                if p.transition.as_ref().is_some_and(|fx| {
                                    fx.fade(w as u32, h as u32, &p.previous).is_err()
                                }) {
                                    p.transition = None;
                                }
                            }
                            p.previous = bytes;
                        } else {
                            p.previous.clear()
                        }
                        if action != Action::None {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                        if action == Action::Settings {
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
