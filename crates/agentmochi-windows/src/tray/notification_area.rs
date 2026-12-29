//! Decode Shell callbacks separately from the taskbar child's mouse messages.
//! Version 4 sends both a mouse-up and a selection notification for one click.
use super::TRAY_ICON_ID;
use crate::overlay::{Rect, rect_from};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    UI::{
        Shell::{
            NIN_POPUPCLOSE, NIN_POPUPOPEN, NIN_SELECT, NINF_KEY, NOTIFYICONIDENTIFIER,
            Shell_NotifyIconGetRect,
        },
        WindowsAndMessaging::{
            GetCursorPos, WM_CONTEXTMENU, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
        },
    },
};

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Input {
    Track,
    Preview,
    Leave,
    Open,
    Menu,
}

pub(super) fn input(rich: bool, wp: WPARAM, lp: LPARAM) -> Option<Input> {
    let message = lp as u32;
    if rich {
        if message >> 16 != TRAY_ICON_ID {
            return None;
        }
        match message & 0xffff {
            WM_MOUSEMOVE => Some(Input::Track),
            NIN_POPUPOPEN => Some(Input::Preview),
            NIN_POPUPCLOSE => Some(Input::Leave),
            NIN_SELECT | NIN_KEYSELECT => Some(Input::Open),
            WM_CONTEXTMENU => Some(Input::Menu),
            _ => None,
        }
    } else if wp == TRAY_ICON_ID as usize {
        match message {
            WM_MOUSEMOVE => Some(Input::Preview),
            WM_LBUTTONUP => Some(Input::Open),
            WM_RBUTTONUP => Some(Input::Menu),
            _ => None,
        }
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Hover {
    #[default]
    Idle,
    Tracking,
    Preview,
    Dismissed,
}

impl Hover {
    pub fn advance(self, input: Input) -> Self {
        match input {
            Input::Leave => Self::Idle,
            Input::Open | Input::Menu => Self::Dismissed,
            Input::Track if self == Self::Idle => Self::Tracking,
            Input::Preview if self != Self::Dismissed => Self::Preview,
            _ => self,
        }
    }
}

pub(super) fn bounds(hwnd: HWND) -> Option<Rect> {
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    let mut rect = Default::default();
    let result = unsafe { Shell_NotifyIconGetRect(&id, &mut rect) };
    (result == 0)
        .then(|| rect_from(rect))
        .filter(|r| !r.is_empty())
}

pub(super) fn under_pointer(hwnd: HWND) -> Option<Rect> {
    let rect = bounds(hwnd)?;
    let mut p = POINT::default();
    (unsafe { GetCursorPos(&mut p) } != 0 && rect.contains_point(p.x, p.y)).then_some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(msg: u32) -> Option<Input> {
        input(true, 0x8000_0001, ((TRAY_ICON_ID << 16) | msg) as LPARAM)
    }

    #[test]
    fn mouse_and_keyboard_activate_once_and_do_not_cross_protocols() {
        for (raw, selected, key, expected) in [
            (WM_LBUTTONUP, NIN_SELECT, NIN_KEYSELECT, Input::Open),
            (WM_RBUTTONUP, WM_CONTEXTMENU, WM_CONTEXTMENU, Input::Menu),
        ] {
            let events: Vec<_> = [raw, selected].into_iter().filter_map(v4).collect();
            assert_eq!(events, [expected]);
            assert_eq!(v4(key), Some(expected));
            assert_eq!(
                input(false, TRAY_ICON_ID as usize, raw as LPARAM),
                Some(expected)
            );
            assert_eq!(input(false, 2, raw as LPARAM), None);
            assert_eq!(input(true, 1, raw as LPARAM), None);
            assert_eq!(input(true, 1, (2 << 16) | selected as LPARAM), None);
            assert_eq!(
                input(false, 1, ((TRAY_ICON_ID << 16) | selected) as LPARAM),
                None
            );
        }
    }

    #[test]
    fn pointer_traffic_preserves_the_preview_until_dismissed_or_left() {
        let tracking = Hover::Idle.advance(v4(WM_MOUSEMOVE).unwrap());
        assert_eq!(tracking, Hover::Tracking);
        let shown = tracking.advance(v4(NIN_POPUPOPEN).unwrap());
        assert_eq!(shown, Hover::Preview);
        assert_eq!(shown.advance(Input::Track), shown);
        assert_eq!(shown.advance(v4(NIN_POPUPCLOSE).unwrap()), Hover::Idle);
        let legacy = input(false, TRAY_ICON_ID as usize, WM_MOUSEMOVE as LPARAM).unwrap();
        assert_eq!(Hover::Idle.advance(legacy), shown);
        for click in [Input::Open, Input::Menu] {
            let dismissed = shown.advance(click);
            assert_eq!(dismissed.advance(legacy), Hover::Dismissed);
            assert_eq!(dismissed.advance(Input::Leave).advance(legacy), shown);
        }
    }
}
