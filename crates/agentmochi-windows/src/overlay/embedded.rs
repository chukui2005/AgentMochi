//! The ring is a child of the primary taskbar. The shell owns movement and
//! clipping. Our thread owns the child, its pixels and its message handler.
use super::*;
use crate::ring::strip::{MAX_WIDTH, Strip, Widths};
use crate::taskbar::{Reading, ScanError, Target, trace};
use std::time::Duration;
use windows_sys::Win32::{
    Graphics::Gdi::ScreenToClient,
    UI::{
        HiDpi::{
            DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext,
            GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetParent, GetWindowLongW, HWND_TOP,
            IsWindowVisible, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOPARENTNOTIFY,
        },
    },
};

#[derive(Clone, Copy)]
struct Host {
    shell: HWND,
    screen: Rect,
    bar: Rect,
    dpi: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Mount {
    hwnd: HWND,
    host: Host,
    /// Only client coordinates are ever passed to CreateWindowEx / SetWindowPos.
    slot: Rect,
    uncertain_since: Option<Instant>,
}

// Four normal refresh intervals. Repeated hover messages cannot consume the
// grace period early, and a slide or successful measurement ends the streak.
const SLOT_GRACE: Duration = Duration::from_secs(2);

// A pending scan starts the grace clock once. Redrawing or receiving an
// obsolete wake-up does not reset it, age it faster or clear a hover.
fn choose_slot(
    previous: Option<Mount>,
    reading: Reading,
    now: Instant,
    native_clear: impl FnOnce(Mount) -> bool,
) -> Result<(Rect, Option<Instant>), ScanError> {
    let failure = match reading {
        Reading::Complete(Ok(slot), _) => return Ok((slot, None)),
        Reading::Sliding => return previous.map(|old| (old.slot, None)).ok_or(ScanError::Moved),
        Reading::Complete(Err(reason), _) if !reason.transient() => return Err(reason),
        Reading::Complete(Err(reason), _) => reason,
        Reading::Waiting | Reading::Unchanged => ScanError::Timeout,
    };
    let old = previous.ok_or(failure)?;
    let since = match reading {
        Reading::Unchanged => old.uncertain_since,
        _ => Some(old.uncertain_since.unwrap_or(now)),
    };
    if since.is_some_and(|t| now.saturating_duration_since(t) >= SLOT_GRACE) {
        return Err(failure);
    }
    if !native_clear(old) {
        return Err(ScanError::Occupied);
    }
    Ok((old.slot, since))
}

pub(super) fn bounds(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        return None;
    }
    let rect = rect_from(r);
    (!rect.is_empty()).then_some(rect)
}

impl Host {
    fn read() -> Option<Self> {
        let screen = primary_monitor()?.monitor;
        unsafe {
            let shell = FindWindowW(windows_sys::core::w!("Shell_TrayWnd"), null());
            if shell.is_null() || IsWindowVisible(shell) == 0 {
                return None;
            }
            let bar = bounds(shell)?;
            let dpi = GetDpiForWindow(shell);
            if bar.height() >= bar.width() || dpi == 0 {
                return None;
            }
            Some(Self {
                shell,
                screen,
                bar,
                dpi,
            })
        }
    }

    // No UIA measurement is valid mid-slide. Only reuse the last measured
    // slot for translation along the original edge, including fully hidden.
    fn same_track(self, next: Self) -> bool {
        let bar = next.bar;
        self.shell == next.shell
            && self.screen == next.screen
            && self.dpi == next.dpi
            && self.bar.left == bar.left
            && self.bar.right == bar.right
            && self.bar.height() == bar.height()
            && (self.bar == bar
                || (self.bar.bottom >= self.screen.bottom
                    && self.bar.top <= self.screen.bottom
                    && bar.bottom >= self.screen.bottom
                    && bar.top <= self.screen.bottom)
                || (self.bar.top <= self.screen.top
                    && self.bar.bottom >= self.screen.top
                    && bar.top <= self.screen.top
                    && bar.bottom >= self.screen.top))
    }

    fn client_slot(self, card: Rect) -> Option<Rect> {
        if !self.bar.contains(card)
            || card.is_empty()
            || card.width() < card.height()
            || card.width() > MAX_WIDTH
        {
            return None;
        }
        let mut origin = POINT {
            x: card.left,
            y: card.top,
        };
        let mut client = RECT::default();
        unsafe {
            if ScreenToClient(self.shell, &mut origin) == 0
                || GetClientRect(self.shell, &mut client) == 0
            {
                return None;
            }
        }
        let slot = card.offset(card.left - origin.x, card.top - origin.y);
        rect_from(client).contains(slot).then_some(slot)
    }
}

fn owns(hwnd: HWND, shared: &Shared) -> bool {
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, null_mut())
            == windows_sys::Win32::System::Threading::GetCurrentThreadId()
            && GetWindowLongPtrW(hwnd, GWLP_USERDATA) == std::ptr::from_ref(shared) as isize
    }
}

impl Mount {
    fn valid(self, shared: &Shared) -> bool {
        owns(self.hwnd, shared)
            && unsafe {
                GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_CHILD != 0
                    && GetParent(self.hwnd) == self.host.shell
            }
    }

    fn clear_at(self, host: Host) -> bool {
        bounds(self.hwnd).is_some_and(|card| {
            host.client_slot(card) == Some(self.slot)
                && crate::taskbar::native_clear(host.shell, self.hwnd, card)
        })
    }

    fn create(host: Host, slot: Rect, shared: &Rc<Shared>) -> Option<Self> {
        unsafe {
            // A cross-process parent with incompatible DPI awareness can
            // reset the process DPI mode. Fail back before creating a child.
            for ctx in [
                GetWindowDpiAwarenessContext(host.shell),
                GetThreadDpiAwarenessContext(),
            ] {
                if GetAwarenessFromDpiAwarenessContext(ctx) != DPI_AWARENESS_PER_MONITOR_AWARE {
                    return None;
                }
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                wide(CLASS_NAME).as_ptr(),
                windows_sys::core::w!("AgentMochi Ring"),
                WS_CHILD | WS_CLIPSIBLINGS,
                slot.left,
                slot.top,
                slot.width(),
                slot.height(),
                host.shell,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let raw = Rc::into_raw(shared.clone());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                DestroyWindow(hwnd);
                return None;
            }
            Some(Self {
                hwnd,
                host,
                slot,
                uncertain_since: None,
            })
        }
    }

    fn destroy(self, shared: &Shared) {
        // Explorer can have destroyed the child (and the HWND can be reused).
        if owns(self.hwnd, shared) {
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

impl Overlay {
    pub(super) fn cancel_discovery(&self) {
        self.parked_scan.set(None);
        discovery::stop(self.shared.tray_hwnd);
        self.scanner.borrow_mut().cancel();
    }

    pub(super) fn unmount(&self) {
        self.cancel_discovery();
        self.shared.presented.replace(None);
        if let Some(child) = self.child.take() {
            trace("unmount", None, Duration::ZERO);
            child.destroy(&self.shared);
        }
    }

    pub(super) fn refresh_child(
        &self,
        panel: &Panel,
        page: usize,
        request: bool,
        reserve: impl FnOnce() -> bool,
    ) -> bool {
        let Some(host) = Host::read() else {
            self.cancel_discovery();
            if self.reserved() {
                trace("host-unavailable", None, Duration::ZERO);
            }
            return false;
        };
        // A screen-sized foreground window is not evidence that Explorer
        // relinquished the taskbar (e.g. a shell overlay or a borderless app).
        // Only pause when the shell itself has also gone behind that window.
        let style = unsafe { GetWindowLongW(host.shell, GWL_EXSTYLE) } as u32;
        if style & WS_EX_TOPMOST == 0 && fullscreen_foreground(Some(host.screen)) {
            return self.pause_covered(host);
        }
        self.refresh_at(host, panel, page, request, reserve)
    }

    fn pause_covered(&self, host: Host) -> bool {
        // An existing WS_CHILD is already behind the fullscreen window with
        // its parent. Leave it there rather than registering a second route.
        // A tooltip is a separate top-level window, so it must be dismissed.
        self.cancel_discovery();
        self.hide_tooltip();
        self.shared.state.replace(State::default());
        let Some(mut old) = self.child.get() else {
            return false;
        };
        if !old.valid(&self.shared) || !old.host.same_track(host) {
            return false;
        }
        if host.screen.contains(host.bar) && !old.clear_at(host) {
            return false;
        }
        old.uncertain_since = None;
        self.child.set(Some(old));
        true
    }

    fn read_slot(
        &self,
        host: Host,
        previous: Option<Mount>,
        now: Instant,
        request: bool,
        widths: Widths,
    ) -> Reading {
        let exposed = host.screen.contains(host.bar);
        if previous.is_none()
            && discovery::track(self.shared.tray_hwnd, host.shell, host.screen, exposed)
        {
            self.scanner.borrow_mut().cancel();
        }
        let parked = crate::taskbar::parked(host.screen, host.bar, host.dpi);
        if !parked {
            self.parked_scan.set(None);
        }
        if exposed || parked {
            let target = Target {
                shell: host.shell as isize,
                screen: host.screen,
                bar: host.bar,
                dpi: host.dpi,
                widths,
                exclude: previous.map_or(0, |child| child.hwnd as isize),
            };
            // A stable parked layout needs no polling of XAML. Only prepare a
            // new child or a new width, and leave first-open discovery armed
            // when the hidden tree cannot provide trustworthy bounds.
            if parked {
                if let Some(old) = previous {
                    if !old.clear_at(host) {
                        return Reading::Complete(Err(ScanError::Occupied), Duration::ZERO);
                    }
                    if old.slot.width() == scale(widths.preferred, host.dpi) {
                        self.scanner.borrow_mut().cancel();
                        return Reading::Sliding;
                    }
                }
                if self.parked_scan.get() == Some(target)
                    || crate::taskbar::xaml_bridge(host.shell, host.bar).is_none()
                {
                    self.scanner.borrow_mut().cancel();
                    return Reading::Sliding;
                }
            }
            let reading = self.scanner.borrow_mut().poll(
                target,
                self.shared.tray_hwnd as isize,
                now,
                request,
            );
            if parked && matches!(reading, Reading::Complete(..)) {
                self.parked_scan.set(Some(target));
            }
            match reading {
                Reading::Complete(Ok(card), elapsed) => {
                    // UIA measured a snapshot. A sibling or notification area
                    // may already have moved into the proposed slot.
                    let slot = host
                        .client_slot(card)
                        .ok_or(ScanError::Incomplete)
                        .and_then(|slot| {
                            if crate::taskbar::native_clear(
                                host.shell,
                                target.exclude as HWND,
                                card,
                            ) {
                                Ok(slot)
                            } else {
                                Err(ScanError::Occupied)
                            }
                        });
                    Reading::Complete(slot, elapsed)
                }
                other => other,
            }
        } else {
            self.scanner.borrow_mut().cancel();
            Reading::Sliding
        }
    }

    fn refresh_at(
        &self,
        host: Host,
        panel: &Panel,
        page: usize,
        request: bool,
        reserve: impl FnOnce() -> bool,
    ) -> bool {
        if let Some(child) = self.child.get()
            && (!child.valid(&self.shared) || !child.host.same_track(host))
        {
            trace("host-changed", None, Duration::ZERO);
            self.hide();
        }
        let previous = self.child.get();
        let now = Instant::now();
        let strip = Strip::new(panel, page);
        let mut reading = self.read_slot(host, previous, now, request, strip.widths);
        let elapsed = match reading {
            Reading::Complete(_, elapsed) => elapsed,
            _ => Duration::ZERO,
        };
        let mut decision = choose_slot(previous, reading, now, |old| {
            old.valid(&self.shared) && old.clear_at(host)
        });
        // The parent may start sliding between the screen and client reads.
        // A mismatch in that case invalidates the measurement, not the mount.
        if reading != Reading::Sliding {
            let Some(bar) = bounds(host.shell) else {
                return false;
            };
            if unsafe { GetDpiForWindow(host.shell) } != host.dpi {
                return false;
            }
            if bar != host.bar {
                self.scanner.borrow_mut().cancel();
                if !host.same_track(Host { bar, ..host }) {
                    return false;
                }
                let Some(old) = previous else {
                    discovery::track(self.shared.tray_hwnd, host.shell, host.screen, false);
                    return false;
                };
                reading = Reading::Sliding;
                decision = Ok((old.slot, None));
            }
        }
        let (slot, uncertain_since) = match decision {
            Ok(plan) => plan,
            Err(reason) => {
                if previous.is_some() || matches!(reading, Reading::Complete(..)) {
                    trace("fallback", Some(reason), elapsed);
                }
                return false;
            }
        };
        if let Reading::Complete(Err(reason), _) = reading {
            trace("retain", Some(reason), elapsed);
        }
        let sliding = reading == Reading::Sliding;
        let (child, moved) = match previous {
            Some(child) => (
                Mount {
                    host: if sliding { child.host } else { host },
                    slot,
                    uncertain_since,
                    ..child
                },
                slot != child.slot,
            ),
            None => {
                let Some(child) = Mount::create(host, slot, &self.shared) else {
                    trace("create-failed", None, elapsed);
                    return false;
                };
                discovery::stop(self.shared.tray_hwnd);
                trace("create", None, elapsed);
                (child, true)
            }
        };
        self.child.set(Some(child));
        if !child.valid(&self.shared) {
            return false;
        }
        let (width, height) = (slot.width(), slot.height());
        // A layered HWND uses its bitmap alpha for hit testing. Resizing the
        // HWND first leaves the new text area transparent until DirectWrite
        // finishes. Publish the new origin, dimensions and pixels together.
        let resize =
            previous.is_some_and(|old| (old.slot.width(), old.slot.height()) != (width, height));
        if moved
            && !resize
            && unsafe {
                SetWindowPos(
                    child.hwnd,
                    HWND_TOP,
                    slot.left,
                    slot.top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
            } == 0
        {
            return false;
        }

        if moved || sliding {
            self.hide_tooltip();
        }
        let pointer = {
            let mut state = self.shared.state.borrow_mut();
            if moved || sliding {
                state.inside = false;
                state.tip_dismissed = false;
            }
            state.inside.then_some(state.x)
        };

        let frame = strip.frame(
            panel,
            crate::icon::light(),
            host.dpi,
            (width, height),
            pointer,
        );
        let hovered = pointer.and_then(|x| frame.hit(x));
        if self.shared.presented.borrow().as_ref() != Some(&frame) {
            let pixels = frame.pixels();
            let origin = resize.then_some(POINT {
                x: slot.left,
                y: slot.top,
            });
            if !crate::character_window::present_indicator(
                child.hwnd, origin, width, height, &pixels,
            ) {
                return false;
            }
            self.shared.presented.replace(Some(frame));
        }
        // Keep the tray icon until the first frame has actually succeeded.
        if !reserve() || !child.valid(&self.shared) {
            return false;
        }
        if let Some(hit) = hovered {
            show_ring_tooltip(
                &self.shared,
                child.hwnd,
                panel,
                host.dpi,
                host.screen,
                host.bar,
                hit,
            );
        } else {
            self.hide_tooltip();
        }
        unsafe {
            if IsWindowVisible(child.hwnd) == 0 {
                ShowWindow(child.hwnd, SW_SHOWNOACTIVATE);
            }
            IsWindowVisible(child.hwnd) != 0 && child.valid(&self.shared)
        }
    }
}

#[cfg(all(test, target_env = "msvc"))]
mod desktop;

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(result: crate::taskbar::Scan) -> Reading {
        Reading::Complete(result, Duration::ZERO)
    }

    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, SendMessageW};

    fn host(shell: HWND) -> Host {
        Host {
            shell,
            screen: Rect::new(0, 0, 2560, 1440),
            bar: Rect::new(0, 1368, 2560, 1440),
            dpi: 144,
        }
    }

    fn sample_mount() -> Mount {
        Mount {
            host: host(null_mut()),
            slot: Rect::new(2035, 18, 2071, 54),
            hwnd: std::ptr::dangling_mut(),
            uncertain_since: None,
        }
    }

    #[test]
    #[ignore = "requires BatteryHub inside the real primary taskbar"]
    fn desktop_native_sibling_blocks_its_own_bounds() {
        use crate::taskbar::native_clear;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, GetWindowThreadProcessId,
        };
        unsafe {
            let shell = FindWindowW(windows_sys::core::w!("Shell_TrayWnd"), std::ptr::null());
            assert!(!shell.is_null());
            let other = FindWindowExW(
                shell,
                std::ptr::null_mut(),
                windows_sys::core::w!("BatteryHub.Taskbar.Strip"),
                std::ptr::null(),
            );
            let occupied = bounds(other).expect("BatteryHub strip");
            let mut pid = 0;
            let mut explorer = 0;
            GetWindowThreadProcessId(other, &mut pid);
            GetWindowThreadProcessId(shell, &mut explorer);
            assert_ne!(pid, explorer);
            assert_ne!(pid, 0);
            assert!(!native_clear(shell, std::ptr::null_mut(), occupied));
            // Control for unrelated guard failures, such as a missing tray.
            let clear = Rect::new(
                occupied.left - 2,
                occupied.top,
                occupied.left,
                occupied.bottom,
            );
            assert!(native_clear(shell, std::ptr::null_mut(), clear));
        }
    }

    #[test]
    fn failed_first_scan_never_guesses_a_position_and_real_conflicts_win() {
        let now = Instant::now();
        let child = sample_mount();
        for error in [
            ScanError::Timeout,
            ScanError::Automation,
            ScanError::Worker,
            ScanError::Incomplete,
            ScanError::Moved,
        ] {
            assert_eq!(
                choose_slot(None, complete(Err(error)), now, |_| true),
                Err(error)
            );
            assert_eq!(
                choose_slot(Some(child), complete(Err(error)), now, |_| true),
                Ok((child.slot, Some(now)))
            );
            assert_eq!(
                choose_slot(Some(child), complete(Err(error)), now, |_| false),
                Err(ScanError::Occupied)
            );
        }
        for error in [ScanError::Occupied, ScanError::InvalidHost] {
            assert_eq!(
                choose_slot(Some(child), complete(Err(error)), now, |_| true),
                Err(error)
            );
        }
        assert!(choose_slot(None, Reading::Sliding, now, |_| true).is_err());
    }

    #[test]
    fn an_outstanding_scan_keeps_the_hover_but_not_an_unsafe_or_expired_position() {
        let mut old = sample_mount();
        let start = Instant::now();
        assert!(choose_slot(None, Reading::Waiting, start, |_| true).is_err());
        assert_eq!(
            choose_slot(Some(old), Reading::Unchanged, start, |_| true),
            Ok((old.slot, None))
        );
        assert_eq!(
            choose_slot(Some(old), Reading::Waiting, start, |_| false),
            Err(ScanError::Occupied)
        );
        for (ms, event) in [
            (0, Reading::Waiting),
            (100, Reading::Unchanged),
            (500, Reading::Waiting),
            (1000, complete(Err(ScanError::Incomplete))),
            (1999, Reading::Waiting),
        ] {
            let now = start + Duration::from_millis(ms);
            let decision = choose_slot(Some(old), event, now, |_| true).unwrap();
            assert_eq!(decision, (old.slot, Some(start)));
            old.uncertain_since = decision.1;
        }
        for event in [Reading::Waiting, Reading::Unchanged] {
            assert_eq!(
                choose_slot(Some(old), event, start + SLOT_GRACE, |_| true),
                Err(ScanError::Timeout)
            );
        }
        assert_eq!(
            choose_slot(Some(old), Reading::Sliding, start + SLOT_GRACE, |_| false),
            Ok((old.slot, None))
        );
    }

    #[test]
    fn sustained_failure_expires_but_repeated_hover_does_not_exhaust_the_grace_period() {
        let mut old = sample_mount();
        let start = Instant::now();
        let error = complete(Err(ScanError::Timeout));
        for ms in [0, 1, 2, 3, 4, 500, 1000, 1500, 1999] {
            let decision = choose_slot(Some(old), error, start + Duration::from_millis(ms), |_| {
                true
            })
            .unwrap();
            assert_eq!(decision, (old.slot, Some(start)));
            old.uncertain_since = decision.1;
        }
        assert_eq!(
            choose_slot(Some(old), error, start + SLOT_GRACE, |_| true),
            Err(ScanError::Timeout)
        );
        let other = old.slot.offset(45, 0);
        assert_eq!(
            choose_slot(Some(old), complete(Ok(other)), start + SLOT_GRACE, |_| true),
            Ok((other, None))
        );
        assert_eq!(
            choose_slot(
                Some(old),
                Reading::Sliding,
                start + Duration::from_secs(300),
                |_| false
            ),
            Ok((old.slot, None))
        );
    }

    #[test]
    fn seven_transient_misses_at_the_recorded_failure_times_keep_the_slot() {
        // Input times from the 2026-12-27 desktop trace. The old binary didn't
        // record the underlying error, so inject missed scans at those points.
        let mut child = sample_mount();
        let start = Instant::now();
        let card = child.slot;
        let ok = complete(Ok(card));
        let miss = complete(Err(ScanError::Timeout));
        for (ms, scan) in [
            (108530, miss),
            (108987, ok),
            (115022, miss),
            (115379, Reading::Sliding),
            (115755, Reading::Sliding),
            (120878, Reading::Sliding),
            (121525, ok),
            (124525, miss),
            (124714, Reading::Sliding),
            (125116, Reading::Sliding),
            (126263, Reading::Sliding),
            (126970, ok),
            (133520, miss),
            (134002, ok),
            (134517, miss),
            (134563, Reading::Sliding),
            (134941, Reading::Sliding),
            (135482, Reading::Sliding),
            (135995, ok),
            (136517, miss),
            (137004, ok),
            (137518, miss),
            (137999, ok),
        ] {
            let (slot, uncertain) =
                choose_slot(Some(child), scan, start + Duration::from_millis(ms), |_| {
                    true
                })
                .unwrap();
            assert_eq!(slot, card);
            child.uncertain_since = uncertain;
        }
        assert!(child.uncertain_since.is_none());
    }

    #[test]
    fn only_vertical_translation_on_the_original_edge_reuses_a_slot() {
        let bottom = host(null_mut());
        let top = Host {
            bar: Rect::new(0, 0, 2560, 72),
            ..bottom
        };
        let parked_bottom = Host {
            bar: bottom.bar.offset(0, -70),
            ..bottom
        };
        let parked_top = Host {
            bar: top.bar.offset(0, 70),
            ..top
        };
        for dy in 0..=72 {
            assert!(parked_bottom.same_track(Host {
                bar: bottom.bar.offset(0, -dy),
                ..bottom
            }));
            assert!(parked_top.same_track(Host {
                bar: top.bar.offset(0, dy),
                ..top
            }));
            assert!(bottom.same_track(Host {
                bar: bottom.bar.offset(0, -dy),
                ..bottom
            }));
            assert!(top.same_track(Host {
                bar: top.bar.offset(0, dy),
                ..top
            }));
        }
        for changed in [
            top,
            Host {
                shell: std::ptr::dangling_mut(),
                ..bottom
            },
            Host { dpi: 120, ..bottom },
            Host {
                bar: bottom.bar.offset(-1, 0),
                ..bottom
            },
            Host {
                bar: bottom.bar.offset(0, 1),
                ..bottom
            },
            Host {
                bar: Rect::new(0, 1400, 2560, 1440),
                ..bottom
            },
            Host {
                screen: Rect::new(0, 0, 1920, 1080),
                ..bottom
            },
        ] {
            assert!(!bottom.same_track(changed));
        }
    }

    #[cfg(target_env = "msvc")]
    fn test_state(parent: HWND) -> Rc<Shared> {
        unsafe {
            let module = GetModuleHandleW(null());
            let class_name = wide(CLASS_NAME);
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: module,
                lpszClassName: class_name.as_ptr(),
                ..Default::default()
            });
            Rc::new(Shared {
                state: RefCell::default(),
                presented: RefCell::default(),
                tray_hwnd: parent,
                requests: Default::default(),
                tooltip: OnceCell::new(),
            })
        }
    }

    // Invoked separately on a real desktop. No ShowWindow, no taskbar
    // position claim, no tray notification registration or simulated input.
    #[test]
    #[cfg(target_env = "msvc")]
    #[ignore = "requires a real Windows primary taskbar"]
    fn desktop_invisible_layered_child() {
        let host = Host::read().expect("no primary horizontal taskbar");
        let shared = test_state(null_mut());
        let slot = Rect::new(0, 0, 1, 1);
        let child =
            Mount::create(host, slot, &shared).expect("cross-process child creation failed");
        assert!(child.valid(&shared));
        assert_eq!(unsafe { IsWindowVisible(child.hwnd) }, 0);
        assert!(crate::character_window::present_indicator(
            child.hwnd, None, 1, 1, &[0; 4]
        ));
        assert_eq!(unsafe { IsWindowVisible(child.hwnd) }, 0);
        let parent_pid = unsafe {
            let mut pid = 0;
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                host.shell, &mut pid,
            );
            pid
        };
        assert_ne!(parent_pid, 0);
        assert_ne!(parent_pid, std::process::id());
        eprintln!(
            "verified invisible WS_CHILD: parent={:?}, dpi={}, parent PID={}, own PID={}, bounds={:?}",
            host.shell,
            host.dpi,
            parent_pid,
            std::process::id(),
            bounds(child.hwnd)
        );
        child.destroy(&shared);
        assert!(!child.valid(&shared));
        assert_eq!(Rc::strong_count(&shared), 1);
    }

    // Neither claims the global slot nor sends any messages to Explorer.
    #[test]
    #[cfg(target_env = "msvc")]
    fn real_layered_child_tracks_parent_routes_clicks_and_releases_state() {
        unsafe {
            let module = GetModuleHandleW(null());
            let parent = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                1368,
                2560,
                72,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            assert!(!parent.is_null());
            let shared = test_state(parent);
            let host = host(parent);
            let card = Rect::new(2035, 1386, 2071, 1422);
            let slot = host.client_slot(card).unwrap();
            assert_eq!(slot, Rect::new(2035, 18, 2071, 54));
            assert!(host.client_slot(card.offset(-500, 0)).is_none());
            let child = Mount::create(host, slot, &shared).unwrap();
            assert!(child.valid(&shared));
            assert_eq!(GetWindowLongW(child.hwnd, GWL_STYLE) as u32 & WS_POPUP, 0);
            assert_eq!(Rc::strong_count(&shared), 2);
            let pixels = crate::ring::Face::from_panel(&Panel::default(), true).pixels(36, false);
            assert!(crate::character_window::present_indicator(
                child.hwnd, None, 36, 36, &pixels
            ));
            for shift in (0..=70).chain((0..70).rev()) {
                assert_ne!(
                    SetWindowPos(
                        parent,
                        null_mut(),
                        0,
                        1368 + shift,
                        2560,
                        72,
                        SWP_NOACTIVATE
                    ),
                    0
                );
                assert_eq!(bounds(child.hwnd), Some(card.offset(0, -shift)));
            }
            // A burst over the single hit target produces only an entry and
            // a leave refresh. No cell layout or panel is needed for clicks.
            for i in 0..1_000 {
                SendMessageW(child.hwnd, WM_MOUSEMOVE, 0, i % 36);
            }
            assert!(shared.state.borrow().inside);
            assert!(matches!(
                shared.requests.borrow().as_slice(),
                [Request::Relayout]
            ));
            SendMessageW(child.hwnd, WM_MOUSELEAVE_MSG, 0, 0);
            SendMessageW(child.hwnd, WM_MOUSELEAVE_MSG, 0, 0);
            assert!(!shared.state.borrow().inside);
            assert!(matches!(
                shared.requests.borrow().as_slice(),
                [Request::Relayout, Request::Relayout]
            ));
            let callback = crate::tray::CALLBACK_MESSAGE;
            for event in [WM_LBUTTONUP, WM_RBUTTONUP] {
                SendMessageW(child.hwnd, WM_MOUSEMOVE, 0, 0);
                SendMessageW(child.hwnd, event, 0, 0);
                assert!(shared.state.borrow().tip_dismissed);
                assert!(shared.hover_tip().is_none());
                SendMessageW(child.hwnd, WM_MOUSELEAVE_MSG, 0, 0);
                assert!(!shared.state.borrow().tip_dismissed);
                let mut msg = MSG::default();
                assert_ne!(
                    PeekMessageW(&mut msg, parent, callback, callback, PM_REMOVE),
                    0
                );
                assert_eq!((msg.wParam, msg.lParam), (1, event as isize));
            }
            child.destroy(&shared);
            assert!(!child.valid(&shared));
            assert_eq!(Rc::strong_count(&shared), 1);
            let child = Mount::create(host, slot, &shared).unwrap();
            assert_ne!(DestroyWindow(parent), 0);
            assert!(!child.valid(&shared));
            child.destroy(&shared);
            assert_eq!(Rc::strong_count(&shared), 1);
        }
    }
}
