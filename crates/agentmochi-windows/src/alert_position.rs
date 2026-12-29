//! Resolve a saved screen preference at presentation time. No monitor handles
//! or physical coordinates survive a topology change.
use crate::overlay::{Rect, popup_work_area, rect_from, scale};
use agentmochi_core::settings::AlertPosition;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{LPARAM, RECT},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    UI::WindowsAndMessaging::MONITORINFOF_PRIMARY,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Display {
    pub id: u32,
    pub primary: bool,
    pub work: Rect,
}

pub(crate) fn displays() -> Vec<Display> {
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0 {
            let end = info
                .szDevice
                .iter()
                .position(|u| *u == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..end]);
            let work = rect_from(info.monitorInfo.rcWork);
            if let Some(id) = name
                .strip_prefix(r"\\.\DISPLAY")
                .and_then(|s| s.parse().ok())
                && id != 0
                && !work.is_empty()
            {
                // EnumDisplayMonitors invokes this callback synchronously.
                unsafe { &mut *(data as *mut Vec<Display>) }.push(Display {
                    id,
                    work,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                });
            }
        }
        1
    }
    let mut all = Vec::<Display>::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(visit),
            (&mut all as *mut Vec<Display>) as LPARAM,
        )
    };
    all.sort_unstable_by_key(|m| m.id);
    all
}

fn select(screens: &[Display], id: u32, primary: impl FnOnce() -> Option<Rect>) -> Option<Rect> {
    let chosen = screens.iter().find(|m| m.id == id);
    match chosen {
        Some(m) if !m.primary => Some(m.work),
        _ => primary().or_else(|| screens.iter().find(|m| m.primary).map(|m| m.work)),
    }
}

pub(crate) fn work_area(position: AlertPosition) -> Option<Rect> {
    if position.display == 0 {
        return popup_work_area();
    }
    select(&displays(), position.display, popup_work_area)
}

/// Distribute only the free space after accounting for the actual window size.
/// The same anchor therefore works for a tall sprite and a wide text notice.
pub(crate) fn bounds(
    work: Rect,
    position: AlertPosition,
    width: i32,
    height: i32,
    dpi: u32,
) -> Rect {
    let axis = |start: i32, span: i32, size: i32, value: u16| {
        let room = (span - size).max(0);
        let margin = scale(20, dpi).min(room / 2);
        let end = i64::from(AlertPosition::END);
        let fraction = i64::from(room - 2 * margin) * i64::from(value.min(AlertPosition::END));
        start + margin + ((fraction + end / 2) / end) as i32
    };
    let x = axis(work.left, work.width(), width, position.x);
    let y = axis(work.top, work.height(), height, position.y);
    Rect::new(x, y, x + width, y + height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unplugged_display_does_not_overwrite_the_saved_target() {
        let primary = Rect::new(0, 0, 1920, 1032);
        let secondary = Display {
            id: 3,
            primary: false,
            work: Rect::new(-1920, -300, 0, 740),
        };
        let main = Display {
            id: 1,
            primary: true,
            work: Rect::new(0, 0, 1920, 1080),
        };
        let all = [main, secondary];
        for id in [0, 1, 4] {
            assert_eq!(select(&all, id, || Some(primary)), Some(primary));
        }
        assert_eq!(select(&[main], 3, || Some(primary)), Some(primary));
        assert_eq!(select(&all, 3, || panic!()), Some(secondary.work));
    }

    #[test]
    fn corners_center_and_small_workspaces_use_visible_bounds() {
        let work = Rect::new(-1920, -300, 0, 740);
        for dpi in [96, 120, 144, 192] {
            let (w, h) = (scale(230, dpi), scale(226, dpi));
            let end = bounds(work, AlertPosition::default(), w, h, dpi);
            assert_eq!(end.right, work.right - scale(20, dpi));
            assert_eq!(end.bottom, work.bottom - scale(20, dpi));
            let mut pos = AlertPosition {
                display: 3,
                x: 0,
                y: 0,
            };
            let first = bounds(work, pos, w, h, dpi);
            assert_eq!(first.left, work.left + scale(20, dpi));
            assert_eq!(first.top, work.top + scale(20, dpi));
            pos.x = 500;
            pos.y = 500;
            let middle = bounds(work, pos, w, h, dpi);
            assert!((middle.left + middle.right - work.left - work.right).abs() <= 1);
            assert!((middle.top + middle.bottom - work.top - work.bottom).abs() <= 1);
            let tight = Rect::new(0, 0, w + 6, h);
            assert_eq!(bounds(tight, pos, w, h, dpi), Rect::new(3, 0, w + 3, h));
        }
    }
}
