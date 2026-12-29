//! Explicit Windows integration test. The simulated bar is a transparent,
//! click-through window, never a child of Explorer. Only our own windows
//! receive messages. This test does not move the pointer or change settings.
use super::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GA_PARENT, GetAncestor, HWND_BOTTOM, LWA_ALPHA, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SWP_NOSIZE,
    SetLayeredWindowAttributes, WS_VISIBLE,
};

struct Fixture {
    bar: HWND,
    inbox: HWND,
    neighbor: HWND,
    notification: HWND,
    overlay: Rc<Overlay>,
    screen: Rect,
    height: i32,
    dpi: u32,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.overlay.destroy();
        unsafe {
            DestroyWindow(self.bar);
            DestroyWindow(self.inbox);
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let screen = primary_monitor().unwrap().monitor;
        unsafe {
            let module = GetModuleHandleW(null());
            let inbox = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            assert!(!inbox.is_null());
            let slot = crate::tray::InstanceLock::fixture_slot(inbox);
            let overlay = Overlay::with_slot(inbox, Default::default(), Some(slot)).unwrap();
            let dpi = GetDpiForWindow(inbox);
            let height = scale(48, dpi);
            let width = screen.width();
            let bar = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                screen.left,
                screen.bottom - 2,
                width,
                height,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            assert!(!bar.is_null());
            assert_ne!(SetLayeredWindowAttributes(bar, 0, 0, LWA_ALPHA), 0);
            let part = |name: &str, left, right| {
                let class = wide(name);
                RegisterClassExW(&WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(DefWindowProcW),
                    hInstance: module,
                    lpszClassName: class.as_ptr(),
                    ..Default::default()
                });
                let h = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    null(),
                    WS_CHILD | WS_VISIBLE,
                    left,
                    0,
                    right - left,
                    height,
                    bar,
                    null_mut(),
                    module,
                    null(),
                );
                assert!(!h.is_null());
                h
            };
            part("Mochi.Test.TaskListButton", 0, width / 2);
            let notification = part("TrayNotifyWnd", width - 220, width);
            let neighbor = part("Mochi.Test.Sibling", width - 280, width - 225);
            ShowWindow(bar, SW_SHOWNOACTIVATE);
            Self {
                bar,
                inbox,
                neighbor,
                notification,
                overlay,
                screen,
                height,
                dpi,
            }
        }
    }

    fn move_to(&self, offset: i32) {
        unsafe {
            assert_ne!(
                SetWindowPos(
                    self.bar,
                    HWND_BOTTOM,
                    self.screen.left,
                    self.screen.bottom - self.height + offset,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE
                ),
                0
            );
        }
    }

    fn refresh(&self, request: bool) -> bool {
        let mut panel = Panel::default();
        panel.summary.visible = true;
        panel.notice = "fixture notice".to_owned();
        self.refresh_panel(&panel, request)
    }

    fn refresh_panel(&self, panel: &Panel, request: bool) -> bool {
        let host = Host {
            shell: self.bar,
            screen: self.screen,
            bar: bounds(self.bar).unwrap(),
            dpi: self.dpi,
        };
        self.overlay.refresh_at(host, panel, 0, request, || true)
    }

    fn receive(&self, message: u32) -> isize {
        let start = Instant::now();
        let mut m = MSG::default();
        unsafe {
            while start.elapsed() < Duration::from_secs(3) {
                if PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if m.hwnd == self.inbox && m.message == message {
                        return m.lParam;
                    }
                    DispatchMessageW(&m);
                } else {
                    MsgWaitForMultipleObjectsEx(
                        0,
                        std::ptr::null(),
                        25,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
            }
        }
        panic!("message {message} was not delivered");
    }
}

#[test]
#[ignore = "requires Win32 UI Automation"]
fn desktop_transparent_test_bar() {
    let f = Fixture::new();
    assert!(!f.refresh(true));
    assert!(discovery::active(f.inbox));
    let start = Instant::now();
    f.move_to(0);
    f.receive(crate::tray::FIRST_OPEN);
    let wake = start.elapsed();
    assert!(!f.refresh(true));
    assert!(!f.overlay.reserved());
    f.receive(crate::tray::GEOMETRY_READY);
    assert!(f.refresh(false));
    assert!(!discovery::active(f.inbox));
    let initial = start.elapsed();
    assert!(f.overlay.shared.tooltip.get().is_none());
    let child = f.overlay.child.get().unwrap();
    assert_eq!(unsafe { GetAncestor(child.hwnd, GA_PARENT) }, f.bar);
    let card = bounds(child.hwnd).unwrap();
    let gap = bounds(f.neighbor).unwrap().left - card.right;
    assert_eq!(gap, scale(6, f.dpi));
    let mut checks = 0;
    for _ in 0..6 {
        for shift in (0..=f.height - 2).chain((0..f.height - 2).rev()) {
            f.move_to(shift);
            assert_eq!(bounds(child.hwnd), Some(card.offset(0, -shift)));
            if shift > 0 {
                assert!(f.refresh(true));
            }
            checks += 1;
        }
        assert!(f.refresh(true));
        f.receive(crate::tray::GEOMETRY_READY);
        assert!(f.refresh(false));
        let current = f.overlay.child.get().unwrap();
        assert_eq!(current.hwnd, child.hwnd);
        assert_eq!(current.slot, child.slot);
        assert!(current.uncertain_since.is_none());
    }
    eprintln!(
        "test fixture dpi={} wake={wake:?} first={initial:?} trips=6 checks={checks} gap={gap}",
        f.dpi
    );
    // A slide starts between the host snapshot and the native guard. The
    // old card is outside the old screen rect but still valid in the parent.
    assert!(f.refresh(true));
    f.receive(crate::tray::GEOMETRY_READY);
    let panel = Panel::default();
    f.move_to(f.height / 2);
    assert!(f.overlay.refresh_at(child.host, &panel, 0, false, || true));
    assert_eq!(f.overlay.child.get().unwrap().hwnd, child.hwnd);
    f.move_to(0);
    // A foreground overlay must not force a notification icon handoff.
    // Drop the outstanding answer, keep the mount, and validate it on return.
    assert!(f.refresh(true));
    f.overlay.shared.state.borrow_mut().inside = true;
    assert!(f.overlay.pause_covered(child.host));
    assert!(!f.overlay.shared.state.borrow().inside);
    assert_eq!(f.overlay.child.get().unwrap().hwnd, child.hwnd);
    assert_eq!(bounds(child.hwnd), Some(card));
    let other = Host {
        dpi: child.host.dpi + 24,
        ..child.host
    };
    assert!(!f.overlay.pause_covered(other));
    f.receive(crate::tray::GEOMETRY_READY);
    assert!(f.refresh(false));
    f.receive(crate::tray::GEOMETRY_READY);
    assert!(f.refresh(false));
    assert_eq!(f.overlay.child.get().unwrap().hwnd, child.hwnd);
    // Same-process children are recognized by their UIA peers.
    assert!(f.refresh(true));
    unsafe {
        assert_ne!(
            SetWindowPos(
                f.neighbor,
                HWND_TOP,
                child.slot.left,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE
            ),
            0
        );
    }
    f.receive(crate::tray::GEOMETRY_READY);
    assert!(f.refresh(false));
    // Another scan after the move also covers a first scan which took
    // its snapshot immediately before the window moved.
    assert!(f.refresh(true));
    f.receive(crate::tray::GEOMETRY_READY);
    assert!(f.refresh(false));
    let moved = f.overlay.child.get().unwrap();
    assert_eq!(child.hwnd, moved.hwnd);
    assert_eq!(
        bounds(f.neighbor).unwrap().left - bounds(child.hwnd).unwrap().right,
        gap
    );
    assert!(moved.slot.left < child.slot.left);
    // A confirmed conflict with the notification area cannot wait for UIA.
    assert!(f.refresh(true));
    unsafe {
        assert_ne!(
            SetWindowPos(
                f.notification,
                HWND_TOP,
                moved.slot.left,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE
            ),
            0
        );
    }
    assert!(!f.overlay.pause_covered(moved.host));
    assert!(!f.refresh(false));
    f.overlay.reset_child();
    assert!(!f.overlay.reserved());
    assert!(!discovery::active(f.inbox));
    // Hiding the ring during another cold discovery must disarm the hook
    // even though there is no child to unmount.
    f.move_to(f.height - 2);
    assert!(!f.refresh(true));
    assert!(discovery::active(f.inbox));
    let mut off = Panel::default();
    off.summary.visible = false;
    f.overlay
        .refresh(&off, 0, true, || panic!("hidden summary reserved the slot"));
    assert!(!discovery::active(f.inbox));
    assert!(!f.overlay.reserved());
    assert!(f.overlay.shared.tooltip.get().is_none());
}

#[test]
#[ignore = "requires Win32"]
fn desktop_auxiliary_windows_are_created_once_and_released() {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    let f = Fixture::new();
    let view = &f.overlay;
    let mut off = Panel::default();
    off.summary.visible = false;
    view.refresh(&off, 0, true, || panic!("unexpected reservation"));
    assert!(view.shared.existing_tip().is_none());
    let tip = view.shared.hover_tip().unwrap().hwnd;
    for _ in 0..3 {
        view.refresh(&off, 0, true, || panic!("unexpected reservation"));
        assert_eq!(view.shared.hover_tip().unwrap().hwnd, tip);
        assert_ne!(unsafe { IsWindow(tip) }, 0);
        assert_eq!(unsafe { IsWindowVisible(tip) }, 0);
    }

    let fallback = Overlay::with_slot(f.inbox, Default::default(), None).unwrap();
    fallback.refresh(&off, 0, true, || panic!("unexpected fallback reservation"));
    assert!(!fallback.reserved());
    assert!(fallback.shared.existing_tip().is_none());
    let anchor = Rect::new(
        f.screen.right - 40,
        f.screen.bottom - 40,
        f.screen.right,
        f.screen.bottom,
    );
    let foreground = unsafe { GetForegroundWindow() };
    fallback.show_shell_tip(anchor, &off, None);
    let popup = fallback.shared.existing_tip().unwrap().hwnd;
    assert_ne!(unsafe { IsWindowVisible(popup) }, 0);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    assert_eq!(unsafe { GetDpiForWindow(popup) }, f.dpi);
    assert!(f.screen.contains(bounds(popup).unwrap()));
    fallback.show_shell_tip(Rect::default(), &off, None);
    assert_eq!(unsafe { IsWindowVisible(popup) }, 0);
    fallback.show_shell_tip(anchor, &off, Some(0));
    assert_eq!(fallback.shared.existing_tip().unwrap().hwnd, popup);
    fallback.hide_tooltip();
    assert_eq!(unsafe { IsWindowVisible(popup) }, 0);
    fallback.destroy();
    assert_eq!(unsafe { IsWindow(popup) }, 0);

    let shared = Rc::downgrade(&view.shared);
    drop(f);
    assert!(shared.upgrade().is_none());
    assert_eq!(unsafe { IsWindow(tip) }, 0);
}

#[test]
#[ignore = "requires Win32 UI Automation"]
fn desktop_parallel_taskbar_tracks_siblings_and_routes_each_hit() {
    use agentmochi_core::summary::{Cell, IndicatorStyle, ProviderMode, Tone};
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
    let f = Fixture::new();
    f.move_to(0);
    let mut p = Panel::default();
    p.summary.visible = true;
    p.preferences.provider_layout.mode = ProviderMode::Parallel;
    for (id, mark, pct) in [(7, "CX", Some(42)), (12, "DS", None)] {
        p.summary.cells.push(Cell {
            mark: mark.into(),
            percent: pct,
            tone: Tone::Green,
            text: String::new(),
        });
        p.indicators.push(crate::Indicator {
            account_id: id,
            amount: pct.is_none().then(|| "¥12.30".into()),
            ..Default::default()
        });
    }
    let mut hwnd = None;
    for (style, expected) in [
        (IndicatorStyle::Ring, 52),
        (IndicatorStyle::Inline, 156),
        (IndicatorStyle::Progress, 156),
    ] {
        p.preferences.indicator_style = style;
        assert_eq!(f.refresh_panel(&p, true), hwnd.is_some());
        f.receive(crate::tray::GEOMETRY_READY);
        assert!(f.refresh_panel(&p, false));
        let window = f.overlay.child.get().unwrap().hwnd;
        assert_eq!(window, *hwnd.get_or_insert(window));
        let r = bounds(window).unwrap();
        assert_eq!(r.width(), scale(expected, f.dpi));
        assert_eq!(bounds(f.neighbor).unwrap().left - r.right, scale(6, f.dpi));
        for y in [f.height / 2, f.height - 2, f.height / 2, 0] {
            f.move_to(y);
            assert_eq!(bounds(window), Some(r.offset(0, -y)));
            if y != 0 {
                assert!(f.refresh_panel(&p, true));
            }
        }
        let shared = &f.overlay.shared;
        shared.requests.borrow_mut().clear();
        for (x, id) in [(2, 7), (r.width() - 2, 12)] {
            let pos = (((r.height() / 2) << 16) | x) as isize;
            unsafe {
                SendMessageW(window, WM_MOUSEMOVE, 0, pos);
                SendMessageW(window, WM_MOUSEMOVE, 0, pos - 1);
                SendMessageW(window, WM_LBUTTONUP, 0, pos);
            }
            assert_eq!(
                *shared.requests.borrow(),
                [Request::Relayout, Request::Dashboard(id)]
            );
            shared.requests.borrow_mut().clear();
        }
        unsafe {
            SendMessageW(window, WM_RBUTTONUP, 0, 2);
            SendMessageW(window, WM_MOUSELEAVE_MSG, 0, 0);
        }
        assert_eq!(
            f.receive(crate::tray::INDICATOR_CLICK),
            WM_RBUTTONUP as isize
        );
    }
    // Available space is measured between two real native fixture siblings.
    for (room, expected) in [(70, 52), (44, 24), (180, 156)] {
        let left = f.screen.width() / 2 + scale(room, f.dpi);
        unsafe {
            assert_ne!(
                SetWindowPos(
                    f.neighbor,
                    HWND_TOP,
                    left,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE
                ),
                0
            );
        }
        f.refresh_panel(&p, true);
        f.receive(crate::tray::GEOMETRY_READY);
        assert!(f.refresh_panel(&p, false));
        let child = f.overlay.child.get().unwrap();
        assert_eq!(child.slot.width(), scale(expected, f.dpi));
        assert_eq!(child.slot.right, left - scale(6, f.dpi));
        assert_eq!(p.preferences.provider_layout.mode, ProviderMode::Parallel);
    }
}

#[test]
#[ignore = "requires Win32 UI Automation"]
fn desktop_wide_taskbar_resizes_the_same_child_and_routes_clicks() {
    use agentmochi_core::summary::{Cell, IndicatorStyle, Tone};
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
    let f = Fixture::new();
    f.move_to(0);
    let mut p = Panel::default();
    p.summary.visible = true;
    p.summary.cells.push(Cell {
        mark: "CL".into(),
        percent: Some(64),
        tone: Tone::Green,
        text: "64%".into(),
    });
    let mut hwnd = None;
    for (style, expected) in [
        (IndicatorStyle::Ring, 24),
        (IndicatorStyle::Inline, 64),
        (IndicatorStyle::Progress, 64),
        (IndicatorStyle::Ring, 24),
    ] {
        p.preferences.indicator_style = style;
        assert_eq!(f.refresh_panel(&p, true), hwnd.is_some());
        f.receive(crate::tray::GEOMETRY_READY);
        assert!(f.refresh_panel(&p, false));
        let window = f.overlay.child.get().unwrap().hwnd;
        assert_eq!(window, *hwnd.get_or_insert(window));
        let r = bounds(window).unwrap();
        assert_eq!(
            (r.width(), r.height()),
            (scale(expected, f.dpi), scale(24, f.dpi))
        );
        assert_eq!(bounds(f.neighbor).unwrap().left - r.right, scale(6, f.dpi));
        for offset in [f.height / 2, f.height - 2, 0] {
            f.move_to(offset);
            assert_eq!(bounds(window), Some(r.offset(0, -offset)));
            if offset != 0 {
                assert!(f.refresh_panel(&p, true));
            }
        }
        for (x, action) in [
            (2, WM_LBUTTONUP),
            (r.width() - 2, WM_LBUTTONUP),
            (r.width() - 2, WM_RBUTTONUP),
        ] {
            let pos = (((r.height() / 2) << 16) | x) as isize;
            unsafe {
                SendMessageW(window, WM_MOUSEMOVE, 0, pos);
                assert!(f.overlay.shared.state.borrow().inside);
                SendMessageW(window, action, 0, pos);
                SendMessageW(window, WM_MOUSELEAVE_MSG, 0, 0);
            }
            assert_eq!(f.receive(crate::tray::INDICATOR_CLICK), action as isize);
        }
        if style == IndicatorStyle::Progress {
            // Reduce the measured gap to 48 DIP, then reopen it. UIA should
            // resize the same HWND twice without disturbing the preference.
            for (left, expected) in [
                (f.screen.width() / 2 + scale(48, f.dpi), 24),
                (f.screen.width() - 280, 64),
            ] {
                unsafe {
                    assert_ne!(
                        SetWindowPos(
                            f.neighbor,
                            HWND_TOP,
                            left,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE
                        ),
                        0
                    );
                }
                assert!(f.refresh_panel(&p, true));
                f.receive(crate::tray::GEOMETRY_READY);
                assert!(f.refresh_panel(&p, false));
                let child = f.overlay.child.get().unwrap();
                assert_eq!(child.hwnd, window);
                assert_eq!(child.slot.width(), scale(expected, f.dpi));
                assert_eq!(child.slot.right, left - scale(6, f.dpi));
            }
        }
    }
}
