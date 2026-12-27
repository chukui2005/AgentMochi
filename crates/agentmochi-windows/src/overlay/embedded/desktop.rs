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
            let overlay = Overlay::create(inbox, Default::default())
                .expect("close AgentMochi before this test");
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
        panel.preferences.mode = SummaryMode::Ball;
        panel.summary.visible = true;
        panel.notice = "fixture notice".to_owned();
        let host = Host {
            shell: self.bar,
            screen: self.screen,
            bar: bounds(self.bar).unwrap(),
            dpi: self.dpi,
        };
        let face = crate::ring::Face::from_panel(&panel, true);
        self.overlay
            .refresh_at(host, &panel, &face, request, || true)
    }

    fn receive(&self, message: u32) {
        let start = Instant::now();
        let mut m = MSG::default();
        unsafe {
            while start.elapsed() < Duration::from_secs(3) {
                if PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if m.hwnd == self.inbox && m.message == message {
                        return;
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
#[ignore = "requires Win32 UI Automation and an unused summary slot"]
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
    assert!(f.overlay.legacy.get().is_none());
    assert!(f.overlay.shared.tooltip.get().is_none());
    assert!(f.overlay.shared.state.borrow().layout.is_none());
    assert!(f.overlay.shared.state.borrow().panel.notice.is_empty());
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
    let face = crate::ring::Face::from_panel(&panel, true);
    f.move_to(f.height / 2);
    assert!(
        f.overlay
            .refresh_at(child.host, &panel, &face, false, || true)
    );
    assert_eq!(f.overlay.child.get().unwrap().hwnd, child.hwnd);
    f.move_to(0);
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
    assert!(!f.refresh(false));
    f.overlay.reset_child();
    assert!(!f.overlay.reserved());
    assert!(!discovery::active(f.inbox));
    // Switching away during another cold discovery must disarm the hook
    // even though there is no child to unmount.
    f.move_to(f.height - 2);
    assert!(!f.refresh(true));
    assert!(discovery::active(f.inbox));
    let mut off = Panel::default();
    off.summary.visible = false;
    off.preferences.mode = SummaryMode::Smart;
    assert!(!f.overlay.refresh(&off, &face, true, || panic!(
        "hidden summary reserved the slot"
    )));
    assert!(!discovery::active(f.inbox));
    assert!(!f.overlay.reserved());
    assert!(f.overlay.legacy.get().is_none());
    assert!(f.overlay.shared.tooltip.get().is_none());
}

#[test]
#[ignore = "requires Win32 and an unused summary slot"]
fn desktop_auxiliary_windows_are_created_once_and_released() {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    let f = Fixture::new();
    let view = &f.overlay;
    let mut off = Panel::default();
    let face = crate::ring::Face::from_panel(&off, true);
    for mode in [SummaryMode::Smart, SummaryMode::Ball, SummaryMode::Carousel] {
        off.preferences.mode = mode;
        assert!(!view.refresh(&off, &face, true, || panic!("unexpected reservation")));
        assert!(view.legacy.get().is_none());
        assert!(view.shared.tooltip.get().is_none());
    }
    // Exercise the first-use paths without displaying any content.
    assert!(view.legacy_for(false).is_none());
    let legacy = view.legacy_for(true).unwrap();
    assert!(view.shared.existing_tip().is_none());
    let tip = view.shared.hover_tip().unwrap().hwnd;
    assert_ne!(legacy, tip);
    for mode in [SummaryMode::Ball, SummaryMode::Smart, SummaryMode::Ball] {
        off.preferences.mode = mode;
        assert!(!view.refresh(&off, &face, true, || panic!("unexpected reservation")));
        assert_eq!(view.legacy_for(true), Some(legacy));
        assert_eq!(view.shared.hover_tip().unwrap().hwnd, tip);
        for hwnd in [legacy, tip] {
            assert_ne!(unsafe { IsWindow(hwnd) }, 0);
            assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
        }
    }
    let shared = Rc::downgrade(&view.shared);
    drop(f);
    assert!(shared.upgrade().is_none());
    for hwnd in [legacy, tip] {
        assert_eq!(unsafe { IsWindow(hwnd) }, 0);
    }
}
