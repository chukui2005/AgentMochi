//! Read only Shell geometry. UIA calls stay off the tray message thread.
use crate::overlay::{Rect, scale};
use crate::ring::strip::Widths;
use std::{
    sync::mpsc::{self, SyncSender},
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HWND, System::Com::*, UI::Accessibility::*};
use windows_sys::Win32::{
    Foundation::{HWND as RawWindow, LPARAM},
    UI::WindowsAndMessaging::*,
};

// Opt-in diagnostics for desktop acceptance. No account data, window names
// or screen contents. Stop after ten minutes even when left running.
pub(crate) fn trace(event: &str, reason: Option<ScanError>, elapsed: Duration) {
    static START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    let Some(start) = START.get_or_init(|| {
        (std::env::var_os("AGENTMOCHI_TASKBAR_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(Instant::now)
    }) else {
        return;
    };
    let age = start.elapsed();
    if age.as_secs() < 600 {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "ring t={}ms event={} reason={:?} scan={}ms",
            age.as_millis(),
            event,
            reason,
            elapsed.as_millis()
        );
    }
}

/// Wake the tray without sharing any pointers or waiting on its thread.
/// A missed post is harmless because regular polling reads the same data.
pub(crate) fn post_owned(hwnd: isize, message: u32) {
    let mut pid = 0;
    unsafe {
        if hwnd != 0
            && GetWindowThreadProcessId(hwnd as _, &mut pid) != 0
            && pid == std::process::id()
        {
            PostMessageW(hwnd as _, message, 0, 0);
        }
    }
}

/// A missed UIA query is not evidence that a previously measured slot was taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScanError {
    Timeout,
    Worker,
    Automation,
    Incomplete,
    Moved,
    InvalidHost,
    Occupied,
}

impl ScanError {
    pub(crate) fn transient(self) -> bool {
        matches!(
            self,
            Self::Timeout | Self::Worker | Self::Automation | Self::Incomplete | Self::Moved
        )
    }
}

pub(crate) type Scan = Result<Rect, ScanError>;

fn slot(bar: Rect, dpi: u32, widths: Widths, tray: Rect, parts: &[(String, Rect)]) -> Scan {
    // Fail closed for vertical bars, RTL layouts and missing XAML peers.
    let side = scale(24, dpi);
    let gap = scale(6, dpi);
    if bar.height() < side + 2 * scale(2, dpi) || bar.height() >= bar.width() {
        return Err(ScanError::InvalidHost);
    }
    if tray.is_empty() || !bar.contains(tray) {
        return Err(ScanError::Incomplete);
    }
    // A toggle inside the notification area (or straddling its edge by a
    // rounding pixel) is not an app. Its overhang still limits the gap below.
    let apps = parts
        .iter()
        .filter(|(k, r)| {
            (k.contains("TaskListButton") || k == "ToggleButton" || k == "Start")
                && r.right <= tray.left
                && bar.contains(*r)
                && !r.is_empty()
        })
        .map(|(_, r)| r.right)
        .max()
        .ok_or(ScanError::Incomplete)?;
    let y = bar.top + (bar.height() - side) / 2;
    let mut end = tray.left;
    for (k, r) in parts {
        if r.is_empty() || r.bottom <= y || r.top >= y + side {
            continue;
        }
        match k.as_str() {
            // The compatibility tree can expose the notification tooltip as
            // a Window covering the input site, not as a UIA ToolTip. Native
            // siblings are checked separately, without relying on their class.
            "Xaml_WindowedPopupClass"
            | "Windows.UI.Input.InputSite.WindowClass"
            | "Taskbar.TaskbarFrameAutomationPeer"
            | "Windows.UI.Composition.DesktopWindowContentBridge" => continue,
            _ => {}
        }
        if r.right > apps && r.left < end {
            end = r.left
        }
    }
    // Both layouts share the same right anchor and clearance. Never trade a
    // known-safe ring for a failed wide placement or persist a temporary fit.
    let right = end.saturating_sub(gap);
    let available = right.saturating_sub(apps.saturating_add(gap));
    let width = widths.fit(dpi, available).ok_or(ScanError::Occupied)?;
    Ok(Rect::new(right - width, y, right, y + side))
}

// Hidden XAML peers can still have non-empty rectangles. Tooltips transiently
// cross the row but do not reserve a slot. Keep peers with unknown properties.
fn transient_peer(offscreen: bool, kind: Option<UIA_CONTROLTYPE_ID>) -> bool {
    offscreen || kind == Some(UIA_ToolTipControlTypeId)
}

// A zero handle is normal for XAML peers. Never filter those out, even
// before we have a child of our own. Class names and bounds are not IDs.
fn is_own_child(handle: isize, exclude: isize) -> bool {
    exclude != 0 && handle == exclude
}

fn scan(
    ui: &IUIAutomation,
    handle: isize,
    exclude: isize,
) -> windows::core::Result<Vec<(String, Rect)>> {
    unsafe {
        let root = ui.ElementFromHandle(HWND(handle as _))?;
        let cache = ui.CreateCacheRequest()?;
        // These peers are read once. No live COM references are needed for
        // the taskbar buttons once the cached properties are available.
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
        cache.AddProperty(UIA_ClassNamePropertyId)?;
        cache.AddProperty(UIA_IsOffscreenPropertyId)?;
        cache.AddProperty(UIA_ControlTypePropertyId)?;
        cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
        cache.AddProperty(UIA_NativeWindowHandlePropertyId)?;
        let nodes =
            root.FindAllBuildCache(TreeScope_Descendants, &ui.CreateTrueCondition()?, &cache)?;
        let mut parts = Vec::new();
        for i in 0..nodes.Length()? {
            let e = nodes.GetElement(i)?;
            let hwnd = e.CachedNativeWindowHandle().map_or(0, |h| h.0 as isize);
            if is_own_child(hwnd, exclude)
                || transient_peer(
                    e.CachedIsOffscreen().is_ok_and(|flag| flag.as_bool()),
                    e.CachedControlType().ok(),
                )
            {
                continue;
            }
            let r = e.CachedBoundingRectangle()?;
            parts.push((
                e.CachedClassName()?.to_string(),
                Rect::new(r.left, r.top, r.right, r.bottom),
            ));
        }
        Ok(parts)
    }
}

// Some external strips have no UIA peer. Add the actual bounds of visible
// foreign children as obstacles too. Explorer's own full-width host windows
// are containers; the UIA scan above measures the buttons within them.
struct Children<'a> {
    bar: RawWindow,
    shell_pid: u32,
    exclude: isize,
    visit: &'a mut dyn FnMut(Rect) -> bool,
}

unsafe extern "system" fn collect_child(hwnd: RawWindow, data: LPARAM) -> i32 {
    // EnumChildWindows calls synchronously with the stack context in visit_native().
    unsafe {
        let children = &mut *(data as *mut Children<'_>);
        if is_own_child(hwnd as isize, children.exclude)
            || GetAncestor(hwnd, GA_PARENT) != children.bar
            || IsWindowVisible(hwnd) == 0
        {
            return 1;
        }
        let mut pid = 0;
        let mut r = Default::default();
        if GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid != children.shell_pid
            && GetWindowRect(hwnd, &mut r) != 0
        {
            return (children.visit)(Rect::new(r.left, r.top, r.right, r.bottom)) as i32;
        }
    }
    1
}

fn visit_native(
    shell: RawWindow,
    shell_pid: u32,
    exclude: isize,
    mut visit: impl FnMut(Rect) -> bool,
) {
    let mut children = Children {
        bar: shell,
        shell_pid,
        exclude,
        visit: &mut visit,
    };
    unsafe {
        EnumChildWindows(shell, Some(collect_child), (&raw mut children) as LPARAM);
    }
}

fn separated(a: Rect, b: Rect) -> bool {
    a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top
}

// Read the same direct Explorer child for the scan and the final race check.
// The UIA surrogate can disappear or be clipped while the overflow UI changes.
fn notification_area(shell: RawWindow) -> Option<Rect> {
    unsafe {
        let tray = FindWindowExW(
            shell,
            std::ptr::null_mut(),
            windows_sys::core::w!("TrayNotifyWnd"),
            std::ptr::null(),
        );
        let mut r = Default::default();
        if tray.is_null() || GetWindowRect(tray, &mut r) == 0 {
            return None;
        }
        let rect = Rect::new(r.left, r.top, r.right, r.bottom);
        (!rect.is_empty()).then_some(rect)
    }
}

/// Guard both new and retained positions against native races. Never allocate a new
/// slot using native geometry alone: XAML app buttons still require UIA.
pub(crate) fn native_clear(shell: RawWindow, child: RawWindow, card: Rect) -> bool {
    let mut pid = 0;
    unsafe {
        if GetWindowThreadProcessId(shell, &mut pid) == 0 {
            return false;
        }
    }
    if notification_area(shell).is_none_or(|tray| card.right > tray.left) {
        return false;
    }
    // The tray thread only needs a yes/no answer. Stop on the first
    // conflict, without allocating a list of rectangles for every hover.
    let mut clear = true;
    visit_native(shell, pid, child as isize, |rect| {
        clear = separated(rect, card);
        clear
    });
    clear
}

/// Only the thin reveal strip may remain on screen. Never infer horizontal
/// clearance from a partially clipped shell during the animation.
pub(crate) fn parked(screen: Rect, bar: Rect, dpi: u32) -> bool {
    let reveal = 0..=scale(2, dpi);
    bar.left == screen.left
        && bar.right == screen.right
        && bar.width() > bar.height()
        && bar.height() >= scale(28, dpi)
        && ((bar.bottom > screen.bottom && reveal.contains(&(screen.bottom - bar.top)))
            || (bar.top < screen.top && reveal.contains(&(bar.bottom - screen.top))))
}

// When the taskbar is parked, Explorer hides the XAML bridge from the
// Shell_TrayWnd tree. Its own peer still exposes the complete button layout.
pub(crate) fn xaml_bridge(shell: RawWindow, bar: Rect) -> Option<RawWindow> {
    unsafe {
        let mut pid = 0;
        if shell.is_null() || GetWindowThreadProcessId(shell, &mut pid) == 0 {
            return None;
        }
        let bridge = FindWindowExW(
            shell,
            std::ptr::null_mut(),
            windows_sys::core::w!("Windows.UI.Composition.DesktopWindowContentBridge"),
            std::ptr::null(),
        );
        let mut owner = 0;
        let mut r = Default::default();
        if bridge.is_null()
            || GetWindowThreadProcessId(bridge, &mut owner) == 0
            || owner != pid
            || GetWindowRect(bridge, &mut r) == 0
            || Rect::new(r.left, r.top, r.right, r.bottom) != bar
        {
            return None;
        }
        Some(bridge)
    }
}

fn parked_layout(bar: Rect, parts: &[(String, Rect)]) -> bool {
    // A native proxy can be substantially shorter than the last XAML app.
    // Reject stale on-screen, clipped, or incomplete task lists.
    let mut found = false;
    for (k, r) in parts {
        if k.contains("TaskListButton") && !r.is_empty() {
            if !bar.contains(*r)
                || r.top > bar.top + bar.height() / 2
                || r.bottom <= bar.top + bar.height() / 2
            {
                return false;
            }
            found = true;
        }
    }
    found
}

fn measure(ui: &IUIAutomation, target: Target) -> Scan {
    let Target {
        shell: handle,
        screen,
        bar,
        dpi,
        widths,
        exclude,
    } = target;
    let shell = handle as RawWindow;
    let mut shell_pid = 0;
    let hidden = parked(screen, bar, dpi);
    // A queued request can outlive its taskbar position. Never use a clipped
    // scan to infer available space or a stale HWND to suppress a sibling.
    unsafe {
        let mut now = Default::default();
        if shell.is_null()
            || GetWindowThreadProcessId(shell, &mut shell_pid) == 0
            || IsWindowVisible(shell) == 0
            || GetWindowLongW(shell, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL != 0
            || GetWindowRect(shell, &mut now) == 0
        {
            return Err(ScanError::InvalidHost);
        }
        if Rect::new(now.left, now.top, now.right, now.bottom) != bar
            || windows_sys::Win32::UI::HiDpi::GetDpiForWindow(shell) != dpi
            || (!screen.contains(bar) && !hidden)
            || !crate::overlay::primary_monitor().is_some_and(|m| m.monitor == screen)
        {
            return Err(ScanError::Moved);
        }
        if exclude != 0 {
            let mut pid = 0;
            let child = exclude as RawWindow;
            if GetWindowThreadProcessId(child, &mut pid) == 0
                || pid != std::process::id()
                || GetAncestor(child, GA_PARENT) != shell
            {
                return Err(ScanError::InvalidHost);
            }
        }
    }
    // Keep measuring the Windows 11 taskbar row after it slides into view.
    // Walking the entire shell also visits notification-area popup hosts and
    // their descendants. Their UIA rectangles can span real task buttons.
    // A full-width bridge is accepted only when owned by this Explorer.
    let bridge = xaml_bridge(shell, bar);
    let source = match bridge {
        Some(row) => row,
        None if hidden => return Err(ScanError::Incomplete),
        None => shell,
    };
    let mut parts = scan(ui, source as isize, exclude).map_err(|_| ScanError::Automation)?;
    if xaml_bridge(shell, bar) != bridge || (hidden && !parked_layout(bar, &parts)) {
        return Err(ScanError::Incomplete);
    }
    // External strips such as BatteryHub are siblings of the row. Measure
    // their actual HWNDs on both paths, including when a popup is visible.
    visit_native(shell, shell_pid, exclude, |rect| {
        parts.push((String::new(), rect));
        true
    });
    let tray = notification_area(shell).ok_or(ScanError::Incomplete)?;
    slot(bar, dpi, widths, tray, &parts)
}

// Only window identity and geometry cross the thread boundary. A reply is
// consumed exactly once and is never passed through LPARAM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub shell: isize,
    pub screen: Rect,
    pub bar: Rect,
    pub dpi: u32,
    pub widths: Widths,
    pub exclude: isize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reading {
    Sliding,
    Unchanged,
    Waiting,
    Complete(Scan, Duration),
}

// A slow first scan can still be useful. Never apply a snapshot from a
// previous slide or one that's older than the next refresh plus some jitter.
const MAX_SCAN_AGE: Duration = Duration::from_millis(750);

struct Worker {
    requests: SyncSender<Target>,
    answers: mpsc::Receiver<Scan>,
}

impl Worker {
    fn start(notify: isize) -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel::<Target>(1);
        let (tx, answers) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("taskbar-geometry".into())
            .spawn(move || unsafe {
                use windows_sys::Win32::UI::HiDpi::*;
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                    return;
                }
                if let Ok(ui) =
                    CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                {
                    while let Ok(target) = rx.recv() {
                        let result = measure(&ui, target);
                        if tx.try_send(result).is_err() {
                            break;
                        }
                        post_owned(notify, crate::tray::GEOMETRY_READY);
                    }
                }
                CoUninitialize();
            })
            .ok()?;
        Some(Self { requests, answers })
    }
}

struct Pending {
    started: Instant,
    // Cancellation sticks even if the exact same taskbar reappears.
    target: Option<Target>,
}

/// Single-flight mailbox. Never queue a second COM query behind a stuck
/// provider, including when Windows rebuilds the taskbar or the user changes
/// mode. Dropping the channels stops an idle worker without joining it here.
#[derive(Default)]
pub(crate) struct Scanner {
    worker: Option<Worker>,
    pending: Option<Pending>,
}

impl Scanner {
    pub(crate) fn cancel(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.target = None;
        }
    }

    pub(crate) fn poll(
        &mut self,
        target: Target,
        notify: isize,
        now: Instant,
        request: bool,
    ) -> Reading {
        if let Some(pending) = self.pending.take() {
            let same = pending.target == Some(target);
            let elapsed = now.saturating_duration_since(pending.started);
            let worker = self.worker.as_ref().expect("in-flight scan has a worker");
            match worker.answers.try_recv() {
                Ok(result) if same => {
                    let fresh = if elapsed > MAX_SCAN_AGE {
                        Err(ScanError::Timeout)
                    } else {
                        result
                    };
                    return Reading::Complete(fresh, elapsed);
                }
                // A cancelled answer is only a signal to retry the new target.
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => {
                    self.pending = Some(Pending {
                        target: same.then_some(target),
                        ..pending
                    });
                    return Reading::Waiting;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    return Reading::Complete(Err(ScanError::Worker), elapsed);
                }
            }
        } else if !request {
            // Hover and stale wake-ups must not start a new measurement.
            return Reading::Unchanged;
        }

        if self.worker.is_none() {
            self.worker = Worker::start(notify);
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.requests.try_send(target).is_ok())
        {
            self.pending = Some(Pending {
                started: now,
                target: Some(target),
            });
            return Reading::Waiting;
        }
        self.worker = None;
        Reading::Complete(Err(ScanError::Worker), Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn slot(bar: Rect, dpi: u32, preferred: i32, tray: Rect, parts: &[(String, Rect)]) -> Scan {
        super::slot(
            bar,
            dpi,
            Widths {
                preferred,
                compact: 24,
            },
            tray,
            parts,
        )
    }
    fn target() -> Target {
        Target {
            shell: 4,
            screen: Rect::new(0, 0, 2560, 1440),
            bar: Rect::new(0, 1368, 2560, 1440),
            dpi: 144,
            widths: Widths {
                preferred: 24,
                compact: 24,
            },
            exclude: 7,
        }
    }

    fn mailbox() -> (Scanner, mpsc::Receiver<Target>, SyncSender<Scan>) {
        let (requests, rx) = mpsc::sync_channel(1);
        let (tx, answers) = mpsc::sync_channel(1);
        let worker = Worker { requests, answers };
        (
            Scanner {
                worker: Some(worker),
                pending: None,
            },
            rx,
            tx,
        )
    }

    #[test]
    #[ignore = "requires the real Windows taskbar"]
    fn desktop_shell_geometry() {
        unsafe {
            use windows_sys::Win32::UI::HiDpi::*;
            let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let shell = FindWindowW(windows_sys::core::w!("Shell_TrayWnd"), std::ptr::null());
            let mut r = Default::default();
            assert_ne!(GetWindowRect(shell, &mut r), 0);
            let dpi = GetDpiForWindow(shell);
            let bar = Rect::new(r.left, r.top, r.right, r.bottom);
            let screen = crate::overlay::primary_monitor().unwrap().monitor;
            let target = Target {
                shell: shell as isize,
                bar,
                screen,
                dpi,
                widths: Widths {
                    preferred: 24,
                    compact: 24,
                },
                exclude: 0,
            };
            let worker = Worker::start(0).unwrap();
            let start = Instant::now();
            worker.requests.try_send(target).unwrap();
            let actual = worker.answers.recv_timeout(Duration::from_secs(3)).unwrap();
            eprintln!(
                "shell={bar:?} dpi={dpi} geometry={actual:?} elapsed={:?}",
                start.elapsed()
            );
            SetThreadDpiAwarenessContext(old);
            if let Ok(expected) = std::env::var("MOCHI_EXPECT_SLOT") {
                assert_eq!(actual.is_ok(), expected == "1");
            }
            if let Ok(r) = actual {
                assert!(bar.contains(r));
                assert_eq!(r.width(), scale(24, dpi));
            }
        }
    }

    #[test]
    fn tray_can_dispatch_a_click_before_the_scan_is_allowed_to_finish() {
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let (mut scanner, work, reply) = mailbox();
            let card = Rect::new(2035, 1386, 2071, 1422);
            let id = hwnd as isize;
            let (clicked, gate) = mpsc::sync_channel(1);
            let client = std::thread::spawn(move || {
                assert_eq!(work.recv_timeout(Duration::from_secs(3)).unwrap(), target());
                // UIA may send a synchronous question about the tray's own
                // child. The regular message loop is free to process it too.
                let ok = SendMessageTimeoutW(
                    id as _,
                    WM_GETTEXTLENGTH,
                    0,
                    0,
                    SMTO_ABORTIFHUNG,
                    2000,
                    std::ptr::null_mut(),
                );
                assert_ne!(ok, 0);
                gate.recv_timeout(Duration::from_secs(3)).unwrap();
                reply.try_send(Ok(card)).unwrap();
                PostMessageW(id as _, crate::tray::GEOMETRY_READY, 0, 0);
            });
            let start = Instant::now();
            assert_ne!(PostMessageW(hwnd, WM_LBUTTONUP, 0, 0), 0);
            assert_eq!(scanner.poll(target(), id, start, true), Reading::Waiting);
            let mut msg = MSG::default();
            let mut dispatched = false;
            loop {
                if PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                    match msg.message {
                        WM_LBUTTONUP => {
                            assert_eq!(scanner.poll(target(), id, start, false), Reading::Waiting);
                            dispatched = true;
                            clicked.try_send(()).unwrap();
                        }
                        crate::tray::GEOMETRY_READY => break,
                        _ => {
                            DispatchMessageW(&msg);
                        }
                    }
                } else {
                    MsgWaitForMultipleObjectsEx(
                        0,
                        std::ptr::null(),
                        50,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "missing completion"
                );
            }
            client.join().unwrap();
            DestroyWindow(hwnd);
            assert!(dispatched);
            let later = Duration::from_millis(120);
            assert_eq!(
                scanner.poll(target(), id, start + later, false),
                Reading::Complete(Ok(card), later)
            );
        }
    }

    #[test]
    fn requests_are_bounded_and_a_wake_or_hover_does_not_request_another_scan() {
        let (mut scanner, work, answer) = mailbox();
        let start = Instant::now();
        assert_eq!(scanner.poll(target(), 0, start, false), Reading::Unchanged);
        assert!(work.try_recv().is_err());
        assert_eq!(scanner.poll(target(), 0, start, true), Reading::Waiting);
        assert_eq!(work.try_recv(), Ok(target()));
        for i in 0..5000 {
            assert_eq!(
                scanner.poll(target(), 0, start + Duration::from_millis(i), i % 2 == 0),
                Reading::Waiting
            );
        }
        assert!(work.try_recv().is_err());
        answer.try_send(Err(ScanError::Occupied)).unwrap();
        let late = Duration::from_secs(5);
        assert_eq!(
            scanner.poll(target(), 0, start + late, false),
            Reading::Complete(Err(ScanError::Timeout), late)
        );
        assert_eq!(
            scanner.poll(target(), 0, start + late, false),
            Reading::Unchanged
        );
        assert!(work.try_recv().is_err());
    }

    #[test]
    fn late_answers_cannot_reactivate_a_ring_or_evict_a_new_window() {
        let now = Instant::now();
        let original = target();
        for target in [
            original,
            Target {
                shell: 6,
                ..original
            },
            Target {
                screen: Rect::new(0, 0, 1920, 1080),
                ..original
            },
            Target {
                bar: Rect::new(-1, 1368, 2559, 1440),
                ..original
            },
            Target {
                dpi: 120,
                ..original
            },
            Target {
                widths: Widths {
                    preferred: 64,
                    compact: 24,
                },
                ..original
            },
            Target {
                widths: Widths {
                    preferred: 64,
                    compact: 52,
                },
                ..original
            },
            Target {
                exclude: 9,
                ..original
            },
        ] {
            for stale in [Ok(original.bar), Err(ScanError::Occupied)] {
                let (mut scanner, work, answer) = mailbox();
                assert_eq!(scanner.poll(original, 0, now, true), Reading::Waiting);
                assert_eq!(work.try_recv(), Ok(original));
                if original == target {
                    scanner.cancel();
                }
                assert_eq!(scanner.poll(target, 0, now, true), Reading::Waiting);
                assert!(work.try_recv().is_err());
                answer.try_send(stale).unwrap();
                // Even if we are back to exactly the same handles, the answer
                // belongs to the cancelled measurement, never to this one.
                assert_eq!(scanner.poll(original, 0, now, false), Reading::Waiting);
                assert_eq!(work.try_recv(), Ok(original));
                answer.try_send(Err(ScanError::Incomplete)).unwrap();
                assert_eq!(
                    scanner.poll(original, 0, now, false),
                    Reading::Complete(Err(ScanError::Incomplete), Duration::ZERO)
                );
            }
        }
    }

    #[test]
    fn worker_exit_is_recoverable_and_dropping_the_scanner_does_not_join_a_worker() {
        let (mut scanner, work, answer) = mailbox();
        let now = Instant::now();
        assert_eq!(scanner.poll(target(), 0, now, true), Reading::Waiting);
        drop(answer);
        assert_eq!(
            scanner.poll(target(), 0, now, false),
            Reading::Complete(Err(ScanError::Worker), Duration::ZERO)
        );
        assert!(scanner.worker.is_none());
        assert_eq!(work.try_recv(), Ok(target()));
        assert!(work.try_recv().is_err());
        let (mut scanner, work, answer) = mailbox();
        assert_eq!(scanner.poll(target(), 0, now, true), Reading::Waiting);
        assert_eq!(work.try_recv(), Ok(target()));
        drop(scanner);
        assert!(work.try_recv().is_err());
        assert!(answer.try_send(Ok(target().bar)).is_err());
    }

    #[test]
    fn native_overlap_blocks_reuse_even_if_uia_is_unavailable() {
        let card = Rect::new(2035, 1386, 2071, 1422);
        assert!(separated(card, Rect::new(2080, 1368, 2125, 1440)));
        assert!(separated(card, Rect::new(2071, 1368, 2116, 1440)));
        assert!(!separated(card, Rect::new(2070, 1368, 2115, 1440)));
        assert!(!separated(card, card));
    }

    #[test]
    fn hidden_preflight_requires_an_edge_strip_and_current_xaml_buttons() {
        for dpi in [96, 120, 144, 192] {
            let screen = Rect::new(-2560, 0, 0, 1440);
            let h = scale(48, dpi);
            let bottom = Rect::new(-2560, 1438, 0, 1438 + h);
            let top = Rect::new(-2560, 2 - h, 0, 2);
            assert!(parked(screen, bottom, dpi) && parked(screen, top, dpi));
            assert!(!parked(screen, Rect::new(-2560, 1430, 0, 1430 + h), dpi));
            assert!(!parked(screen, Rect::new(-2560, 10 - h, 0, 10), dpi));
            assert!(!parked(screen, Rect::new(-2559, 1438, 1, 1438 + h), dpi));
            let item = Rect::new(-1400, 1438, -1300, 1438 + h);
            let btn = |r| ("Taskbar.TaskListButtonAutomationPeer".to_owned(), r);
            assert!(!parked_layout(bottom, &[("MSTaskSwWClass".into(), item)]));
            assert!(!parked_layout(
                bottom,
                &[btn(item), btn(Rect::new(-1400, 1440 - h, -1300, 1440))]
            ));
            assert!(!parked_layout(
                bottom,
                &[btn(Rect::new(-1400, 1438, -1300, 1440))]
            ));
            assert!(parked_layout(bottom, &[btn(item)]));
        }
    }

    #[test]
    fn exact_clearance_and_negative_coordinates() {
        for dpi in [96, 120, 144, 192] {
            let bar = Rect::new(-1920, -200, 0, -200 + scale(48, dpi));
            let part = |name: &str, l, r| (name.to_owned(), Rect::new(l, bar.top, r, bar.bottom));
            let left = -350 - scale(24, dpi) - 2 * scale(6, dpi);
            let tray = Rect::new(-350, bar.top, 0, bar.bottom);
            let mut parts = [part("Start", -1920, left)];
            let r = slot(bar, dpi, 24, tray, &parts).unwrap();
            assert_eq!(r.right, -350 - scale(6, dpi));
            parts[0].1.right += 1;
            assert_eq!(slot(bar, dpi, 24, tray, &parts), Err(ScanError::Occupied));
            parts[0].1.right -= 1;
            assert_eq!(slot(bar, dpi, 24, tray, &parts), Ok(r));
        }
    }

    #[test]
    fn wide_slot_shrinks_to_ring_and_restores_with_clearance_at_each_scale() {
        for dpi in [96, 120, 144, 192] {
            let bar = Rect::new(-1920, 0, 0, scale(48, dpi));
            let tray = Rect::new(-240, 0, 0, bar.bottom);
            let gap = scale(6, dpi);
            let side = scale(24, dpi);
            for width_dip in [64, 88] {
                let width = scale(width_dip, dpi);
                let right = -360 - gap;
                let mut parts = [
                    (
                        "Start".to_owned(),
                        Rect::new(bar.left, 0, right - width - gap, bar.bottom),
                    ),
                    (
                        "BatteryHub.Taskbar.Strip".to_owned(),
                        Rect::new(-360, 0, -241, bar.bottom),
                    ),
                ];
                for (available, expected) in [
                    (width, Some(width)),
                    (width - 1, Some(side)),
                    (side, Some(side)),
                    (side - 1, None),
                    (width, Some(width)),
                ] {
                    parts[0].1.right = right - gap - available;
                    let result = slot(bar, dpi, width_dip, tray, &parts);
                    if let Some(expected) = expected {
                        let r = result.unwrap();
                        assert_eq!((r.width(), r.height(), r.right), (expected, side, right));
                    } else {
                        assert_eq!(result, Err(ScanError::Occupied));
                    }
                }
            }
        }
    }

    #[test]
    fn notification_area_alone_or_a_popup_is_not_placement_evidence() {
        let bar = Rect::new(0, 0, 1920, 48);
        let tray = Rect::new(1620, 0, 1920, 48);
        let toggle = [("ToggleButton".to_string(), Rect::new(1620, 0, 1652, 48))];
        assert_eq!(slot(bar, 96, 24, tray, &toggle), Err(ScanError::Incomplete));
        let apps = [("Start".to_string(), Rect::new(0, 0, 44, 48))];
        for invalid in [Rect::default(), Rect::new(1620, -3, 1920, 48)] {
            assert_eq!(
                slot(bar, 96, 24, invalid, &apps),
                Err(ScanError::Incomplete)
            );
        }
        assert!(transient_peer(true, Some(UIA_ButtonControlTypeId)));
        assert!(transient_peer(false, Some(UIA_ToolTipControlTypeId)));
        assert!(!transient_peer(false, None));
        assert!(!transient_peer(false, Some(UIA_ButtonControlTypeId)));
    }

    #[test]
    fn chevron_tooltip_never_evicts_the_strip_before_or_after_opening_overflow() {
        // Real Win11 / 150% desktop. The tooltip was above the bar, but its
        // UIA window host repeated the input site's bounds across the row.
        let bar = Rect::new(0, 1368, 2560, 1440);
        let tray = Rect::new(2128, 1368, 2560, 1440);
        let phantom = Rect::new(0, 1368, 1706, 1416);
        let parts = [
            (
                "Taskbar.TaskListButtonAutomationPeer".into(),
                Rect::new(1347, 1368, 1413, 1440),
            ),
            ("Windows.UI.Input.InputSite.WindowClass".into(), phantom),
            (
                "SystemTray.NormalButton".into(),
                Rect::new(2127, 1368, 2175, 1440),
            ),
            (
                "BatteryHub.Taskbar.Strip".into(),
                Rect::new(2080, 1368, 2125, 1440),
            ),
        ];
        for preferred in [24, 88, 176] {
            let expected = Rect::new(2071 - scale(preferred, 144), 1386, 2071, 1422);
            for (tooltip, overflow) in [
                (false, false),
                (true, false),
                (false, true),
                (true, true),
                (false, false),
            ] {
                let mut peers = parts.to_vec();
                if tooltip {
                    peers.push(("Xaml_WindowedPopupClass".into(), phantom));
                }
                if overflow {
                    peers.push((
                        "TopLevelWindowForOverflowXamlIsland".into(),
                        Rect::new(1976, 1137, 2327, 1368),
                    ));
                }
                assert_eq!(slot(bar, 144, preferred, tray, &peers), Ok(expected));
            }
        }
        // A real, even very wide, unknown control or native sibling still counts.
        for class in ["OtherControl", ""] {
            let mut occupied = parts.to_vec();
            occupied.push((class.into(), phantom));
            assert_eq!(
                slot(bar, 144, 24, tray, &occupied),
                Err(ScanError::Occupied)
            );
        }
    }

    #[test]
    fn overflow_toggle_cannot_turn_into_the_last_app_button() {
        // Win11, 150% primary display. The two strips are independent HWNDs.
        let bar = Rect::new(0, 1368, 2560, 1440);
        let part = |class: &str, l, r| (class.to_owned(), Rect::new(l, 1368, r, 1440));
        let mut parts = vec![
            part("ToggleButton", 1082, 1150),
            part("Taskbar.TaskListButtonAutomationPeer", 1150, 1480),
            part("BatteryHub.Taskbar.Strip", 1891, 1979),
            part("BatteryHub.Taskbar.Strip", 1985, 2125),
            part("SystemTray.NormalButton", 2128, 2176),
        ];
        let tray = Rect::new(2128, 1368, 2560, 1440);
        let ring = Rect::new(1846, 1386, 1882, 1422);
        assert_eq!(slot(bar, 144, 24, tray, &parts), Ok(ring));
        parts.push(part("ToggleButton", 2128, 2176));
        assert_eq!(slot(bar, 144, 24, tray, &parts), Ok(ring));
        // A one-pixel offset was present in the dual-DPI trace.
        parts.push(part("ToggleButton", 2127, 2175));
        assert_eq!(slot(bar, 144, 24, tray, &parts), Ok(ring));
        // A real app button in front of the notification area must still win.
        parts.push(part("ToggleButton", 1820, 1880));
        assert_eq!(slot(bar, 144, 24, tray, &parts), Err(ScanError::Occupied));
    }

    #[test]
    fn repeated_measurements_ignore_only_our_exact_child_handle() {
        let bar = Rect::new(0, 1368, 2560, 1440);
        let tray = Rect::new(2128, 1368, 2560, 1440);
        let original = Rect::new(2035, 1386, 2071, 1422);
        let measure = |exclude: isize, own: isize, sibling: isize| {
            let parts: Vec<_> = [
                (
                    0,
                    "Taskbar.TaskListButtonAutomationPeer",
                    Rect::new(825, 1368, 1710, 1440),
                ),
                (
                    18,
                    "BatteryHub.Taskbar.Strip",
                    Rect::new(2080, 1368, 2125, 1440),
                ),
                // Repeated bounds and class names cannot establish identity.
                (own, "Ring", original),
                (sibling, "Ring", original),
            ]
            .into_iter()
            .filter(|(handle, _, _)| !is_own_child(*handle, exclude))
            .map(|(_, class, bounds)| (class.to_string(), bounds))
            .collect();
            slot(bar, 144, 24, tray, &parts)
        };
        // Both UIA and native scans can see the same child.
        assert_eq!(measure(70, 70, 70), Ok(original));
        for candidate in [measure(70, 70, 71), measure(70, 70, 0), measure(0, 0, 0)] {
            assert_eq!(candidate.unwrap().right, original.left - scale(6, 144));
        }
    }

    #[test]
    fn foreign_native_bounds_block_even_without_a_uia_class() {
        let bar = Rect::new(0, 0, 2560, 72);
        let tray = Rect::new(2128, 0, 2560, 72);
        let mut parts = vec![("Start".into(), Rect::new(0, 0, 1710, 72))];
        assert_eq!(slot(bar, 144, 24, tray, &parts).unwrap().right, 2119);
        parts.push((String::new(), Rect::new(2080, 0, 2125, 72)));
        assert_eq!(slot(bar, 144, 24, tray, &parts).unwrap().right, 2071);
        parts.push((String::new(), Rect::new(1720, 0, 2071, 72)));
        assert_eq!(slot(bar, 144, 24, tray, &parts), Err(ScanError::Occupied));
    }
    #[test]
    fn left_center_crowded_and_neighbor() {
        for dpi in [96, 120, 144, 192] {
            let bar = Rect::new(0, 0, 2560, scale(48, dpi));
            let part = |k: &str, l, r| (k.to_owned(), Rect::new(l, 0, r, bar.bottom));
            let tray = Rect::new(2128, 0, 2560, bar.bottom);
            for start in [0, 850] {
                let mut parts = vec![
                    part("Taskbar.TaskListButtonAutomationPeer", start, 1710),
                    part("BatteryHub.Taskbar.Strip", 2080, 2125),
                ];
                let r = slot(bar, dpi, 24, tray, &parts).unwrap();
                assert!(bar.contains(r) && r.right < 2080 && r.left > 1710);
                assert_eq!(r.width(), scale(24, dpi));
                parts.push(part("extra", 1720, 2079));
                assert_eq!(slot(bar, dpi, 24, tray, &parts), Err(ScanError::Occupied));
            }
            assert_eq!(slot(bar, dpi, 24, tray, &[]), Err(ScanError::Incomplete));
        }
    }
}
