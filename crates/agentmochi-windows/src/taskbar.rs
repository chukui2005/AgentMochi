//! Read only Shell geometry. UIA calls stay off the tray message thread.
use crate::overlay::{Rect, scale};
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

fn slot(bar: Rect, dpi: u32, parts: &[(String, Rect)]) -> Scan {
    // Fail closed for vertical bars, RTL layouts and missing XAML peers.
    let side = scale(24, dpi);
    let gap = scale(6, dpi);
    if bar.height() < side + 2 * scale(2, dpi) || bar.height() >= bar.width() {
        return Err(ScanError::InvalidHost);
    }
    let tray = parts
        .iter()
        .find(|(k, r)| k == "TrayNotifyWnd" && bar.contains(*r) && !r.is_empty())
        .ok_or(ScanError::Incomplete)?
        .1;
    let apps = parts
        .iter()
        .filter(|(k, r)| {
            (k.contains("TaskListButton") || k == "ToggleButton" || k == "Start")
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
            "Windows.UI.Input.InputSite.WindowClass"
            | "Taskbar.TaskbarFrameAutomationPeer"
            | "Windows.UI.Composition.DesktopWindowContentBridge" => continue,
            _ => {}
        }
        if r.right > apps && r.left < end {
            end = r.left
        }
    }
    let x = end.saturating_sub(gap).saturating_sub(side);
    if x < apps.saturating_add(gap) {
        return Err(ScanError::Occupied);
    }
    Ok(Rect::new(x, y, x + side, y + side))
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
        // the taskbar buttons once the three cached properties are available.
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
        cache.AddProperty(UIA_ClassNamePropertyId)?;
        cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
        cache.AddProperty(UIA_NativeWindowHandlePropertyId)?;
        let nodes =
            root.FindAllBuildCache(TreeScope_Descendants, &ui.CreateTrueCondition()?, &cache)?;
        let mut parts = Vec::new();
        for i in 0..nodes.Length()? {
            let e = nodes.GetElement(i)?;
            let hwnd = e.CachedNativeWindowHandle().map_or(0, |h| h.0 as isize);
            if is_own_child(hwnd, exclude) {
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

/// Guard both new and retained positions against native races. Never allocate a new
/// slot using native geometry alone: XAML app buttons still require UIA.
pub(crate) fn native_clear(shell: RawWindow, child: RawWindow, card: Rect) -> bool {
    let mut pid = 0;
    unsafe {
        if GetWindowThreadProcessId(shell, &mut pid) == 0 {
            return false;
        }
        let tray = FindWindowExW(
            shell,
            std::ptr::null_mut(),
            windows_sys::core::w!("TrayNotifyWnd"),
            std::ptr::null(),
        );
        let mut bounds = Default::default();
        if tray.is_null() || GetWindowRect(tray, &mut bounds) == 0 || card.right > bounds.left {
            return false;
        }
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

fn measure(ui: &IUIAutomation, target: Target) -> Scan {
    let Target {
        shell: handle,
        screen,
        bar,
        dpi,
        exclude,
    } = target;
    let shell = handle as RawWindow;
    let mut shell_pid = 0;
    // A queued request can outlive the expanded taskbar. Never use a clipped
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
            || !screen.contains(bar)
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
    let mut parts = scan(ui, handle, exclude).map_err(|_| ScanError::Automation)?;
    visit_native(shell, shell_pid, exclude, |rect| {
        parts.push((String::new(), rect));
        true
    });
    slot(bar, dpi, &parts)
}

// Only window identity and geometry cross the thread boundary. A reply is
// consumed exactly once and is never passed through LPARAM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub shell: isize,
    pub screen: Rect,
    pub bar: Rect,
    pub dpi: u32,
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
    fn target() -> Target {
        Target {
            shell: 4,
            screen: Rect::new(0, 0, 2560, 1440),
            bar: Rect::new(0, 1368, 2560, 1440),
            dpi: 144,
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
    fn exact_clearance_and_negative_coordinates() {
        for dpi in [96, 120, 144, 192] {
            let bar = Rect::new(-1920, -200, 0, -200 + scale(48, dpi));
            let part = |name: &str, l, r| (name.to_owned(), Rect::new(l, bar.top, r, bar.bottom));
            let left = -350 - scale(24, dpi) - 2 * scale(6, dpi);
            let mut parts = [part("TrayNotifyWnd", -350, 0), part("Start", -1920, left)];
            let r = slot(bar, dpi, &parts).unwrap();
            assert_eq!(r.right, -350 - scale(6, dpi));
            parts[1].1.right += 1;
            assert_eq!(slot(bar, dpi, &parts), Err(ScanError::Occupied));
            parts[1].1.right -= 1;
            assert_eq!(slot(bar, dpi, &parts), Ok(r));
        }
    }

    #[test]
    fn repeated_measurements_ignore_only_our_exact_child_handle() {
        let bar = Rect::new(0, 1368, 2560, 1440);
        let original = Rect::new(2035, 1386, 2071, 1422);
        let measure = |exclude: isize, own: isize, sibling: isize| {
            let parts: Vec<_> = [
                (
                    0,
                    "Taskbar.TaskListButtonAutomationPeer",
                    Rect::new(825, 1368, 1710, 1440),
                ),
                (7, "TrayNotifyWnd", Rect::new(2128, 1368, 2560, 1440)),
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
            slot(bar, 144, &parts)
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
        let mut parts = vec![
            ("Start".into(), Rect::new(0, 0, 1710, 72)),
            ("TrayNotifyWnd".into(), Rect::new(2128, 0, 2560, 72)),
        ];
        assert_eq!(slot(bar, 144, &parts).unwrap().right, 2119);
        parts.push((String::new(), Rect::new(2080, 0, 2125, 72)));
        assert_eq!(slot(bar, 144, &parts).unwrap().right, 2071);
        parts.push((String::new(), Rect::new(1720, 0, 2071, 72)));
        assert_eq!(slot(bar, 144, &parts), Err(ScanError::Occupied));
    }
    #[test]
    fn left_center_crowded_and_neighbor() {
        for dpi in [96, 120, 144, 192] {
            let bar = Rect::new(0, 0, 2560, scale(48, dpi));
            let part = |k: &str, l, r| (k.to_owned(), Rect::new(l, 0, r, bar.bottom));
            for start in [0, 850] {
                let mut parts = vec![
                    part("TrayNotifyWnd", 2128, 2560),
                    part("Taskbar.TaskListButtonAutomationPeer", start, 1710),
                    part("BatteryHub.Taskbar.Strip", 2080, 2125),
                ];
                let r = slot(bar, dpi, &parts).unwrap();
                assert!(bar.contains(r) && r.right < 2080 && r.left > 1710);
                assert_eq!(r.width(), scale(24, dpi));
                parts.push(part("extra", 1720, 2079));
                assert_eq!(slot(bar, dpi, &parts), Err(ScanError::Occupied));
            }
            assert_eq!(slot(bar, dpi, &[]), Err(ScanError::Incomplete));
        }
    }
}
