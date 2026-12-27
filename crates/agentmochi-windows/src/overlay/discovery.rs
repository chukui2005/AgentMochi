//! Wake cold discovery at the exposed edge. No positioning, COM, rendering
//! or access to tray-owned references is allowed inside the event callback.
use super::{HWND, Rect, embedded::bounds, null_mut};
use std::cell::Cell;
use windows_sys::Win32::UI::{
    Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
    WindowsAndMessaging::{
        CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, GetWindowThreadProcessId, OBJID_WINDOW,
        PostMessageW, WINEVENT_OUTOFCONTEXT,
    },
};

#[derive(Clone, Copy)]
struct Watch {
    hook: HWINEVENTHOOK,
    shell: HWND,
    screen: Rect,
    tray: HWND,
    exposed: bool,
    invalidated: bool,
}

// Exactly one summary slot per tray. Out-of-context notifications run on
// the registering message thread. No pointers to Rust objects cross Win32.
thread_local! {
    static WATCH: Cell<Option<Watch>> = const { Cell::new(None) };
}

unsafe extern "system" fn changed(
    hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if event != EVENT_OBJECT_LOCATIONCHANGE
        || object != OBJID_WINDOW
        || child != CHILDID_SELF as i32
    {
        return;
    }
    observe(hook, hwnd);
}

fn observe(hook: HWINEVENTHOOK, shell: HWND) {
    let Some(mut watch) = WATCH.get().filter(|w| w.hook == hook && w.shell == shell) else {
        return;
    };
    let exposed = bounds(shell).is_some_and(|bar| watch.screen.contains(bar));
    if exposed == watch.exposed {
        return;
    }
    watch.exposed = exposed;
    watch.invalidated |= !exposed;
    WATCH.set(Some(watch));
    // Only a transition to fully visible wakes the tray. Intermediate pixels
    // never cause a refresh. The normal timer is a fallback for a lost event.
    if exposed {
        unsafe { PostMessageW(watch.tray, crate::tray::FIRST_OPEN, 0, 0) };
    }
}

pub(super) fn stop(tray: HWND) {
    if let Some(old) = WATCH.get().filter(|w| w.tray == tray) {
        WATCH.set(None);
        unsafe { UnhookWinEvent(old.hook) };
    }
}

pub(crate) fn active(tray: HWND) -> bool {
    WATCH.get().is_some_and(|w| w.tray == tray)
}

/// Only called without a mounted child. Return whether a pending answer
/// belongs to an older slide, including a close and reopen between polls.
pub(super) fn track(tray: HWND, shell: HWND, screen: Rect, exposed: bool) -> bool {
    if let Some(mut watch) = WATCH.get() {
        if watch.shell == shell && watch.screen == screen && watch.tray == tray {
            let cancel = watch.invalidated;
            watch.exposed = exposed;
            watch.invalidated = false;
            WATCH.set(Some(watch));
            return cancel;
        }
        stop(watch.tray);
    }
    if !exposed {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(shell, &mut pid) };
        // A zero filter would subscribe to the entire desktop.
        if thread != 0 && pid != 0 {
            let hook = unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    null_mut(),
                    Some(changed),
                    pid,
                    thread,
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if !hook.is_null() {
                WATCH.set(Some(Watch {
                    hook,
                    shell,
                    screen,
                    tray,
                    exposed,
                    invalidated: false,
                }));
                observe(hook, shell); // Close the race while installing the hook.
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::{Accessibility::NotifyWinEvent, WindowsAndMessaging::*};

    fn hidden() -> HWND {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP,
                100,
                140,
                700,
                72,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        hwnd
    }

    fn position(shell: HWND, top: i32) {
        unsafe {
            assert_ne!(
                SetWindowPos(
                    shell,
                    null_mut(),
                    100,
                    top,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER
                ),
                0
            );
            // Hidden windows do not have to raise accessibility events. Issue
            // the same notification for our own invisible test HWND.
            NotifyWinEvent(EVENT_OBJECT_LOCATIONCHANGE, shell, OBJID_WINDOW, 0);
        }
    }

    fn read_open(tray: HWND, wait: bool) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut msg = MSG::default();
        unsafe {
            loop {
                if PeekMessageW(
                    &mut msg,
                    tray,
                    crate::tray::FIRST_OPEN,
                    crate::tray::FIRST_OPEN,
                    PM_REMOVE,
                ) != 0
                {
                    return true;
                }
                if !wait || std::time::Instant::now() >= until {
                    return false;
                }
                MsgWaitForMultipleObjectsEx(0, std::ptr::null(), 10, QS_ALLINPUT, 0);
            }
        }
    }

    #[test]
    fn only_the_watched_window_wakes_once_on_exposure_and_stop_disarms_it() {
        let tray = hidden();
        let shell = hidden();
        let screen = Rect::new(0, 0, 1300, bounds(shell).unwrap().bottom - 40);
        assert!(!track(tray, shell, screen, false));
        let watch = WATCH.get().expect("registered a thread-scoped hook");
        assert!(active(tray));
        assert!(!active(shell));
        assert!(!track(tray, shell, screen, false));
        assert_eq!(WATCH.get().unwrap().hook, watch.hook);
        position(tray, 100);
        position(shell, 120);
        assert!(!read_open(tray, false));
        position(shell, 100);
        assert!(read_open(tray, true));
        observe(watch.hook, shell);
        assert!(!read_open(tray, false));
        assert!(!track(tray, shell, screen, true));
        // A full close/open between two 500 ms polls cancels a pending
        // measurement even when the exposed rectangles are identical.
        position(shell, 140);
        observe(watch.hook, shell);
        assert!(!read_open(tray, false));
        position(shell, 100);
        assert!(read_open(tray, true));
        assert!(track(tray, shell, screen, true));
        assert!(!track(tray, shell, screen, true));
        stop(tray);
        stop(tray);
        assert!(!active(tray));
        observe(watch.hook, shell);
        assert!(!read_open(tray, false));
        unsafe {
            assert_eq!(IsWindowVisible(shell), 0);
            DestroyWindow(shell);
            DestroyWindow(tray);
        }
    }

    #[test]
    fn opening_during_registration_wakes_once_and_a_new_shell_replaces_the_old_hook() {
        let tray = hidden();
        let shell = hidden();
        let replacement = hidden();
        let screen = Rect::new(0, 0, 2000, 1000);
        assert!(!track(tray, shell, screen, true));
        assert!(!active(tray));
        assert!(!track(tray, shell, screen, false));
        assert!(read_open(tray, false));
        let watch = WATCH.get().unwrap();
        assert!(!track(tray, replacement, screen, false));
        assert!(read_open(tray, false));
        assert_eq!(WATCH.get().unwrap().shell, replacement);
        observe(watch.hook, shell);
        assert!(!read_open(tray, false));
        stop(tray);
        unsafe {
            DestroyWindow(shell);
            DestroyWindow(replacement);
            DestroyWindow(tray);
        }
    }
}
