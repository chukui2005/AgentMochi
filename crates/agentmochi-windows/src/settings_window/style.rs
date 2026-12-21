//! Keep native input, combo and checkbox semantics. Paint section titles and actions.
use super::*;
use windows_sys::Win32::{
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
        WindowsAndMessaging::{GetDlgCtrlID, WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_PAINT},
    },
};

const INK: u32 = 0x00251b12;
const TEAL: u32 = 0x00755e00;
const MINT: u32 = 0x00c8e868;

pub(super) fn paint(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    shared: &Shared,
) -> Option<LRESULT> {
    let dpi = shared.dpi.get();
    unsafe {
        match msg {
            WM_CTLCOLORSTATIC => {
                let dc = wp as HDC;
                SetTextColor(
                    dc,
                    if lp as HWND == shared.handles.mode_note {
                        0x00746252
                    } else {
                        INK
                    },
                );
                SetBkColor(dc, GetSysColor(COLOR_WINDOW));
                Some(GetSysColorBrush(COLOR_WINDOW) as isize)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let en = shared
                    .state
                    .try_borrow()
                    .ok()
                    .is_some_and(|s| s.language.is_en());
                let font = create_font(scale(17, dpi), 600);
                let prev = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, TEAL);
                for (x, title) in [
                    (
                        PAD_DIP,
                        if en {
                            "Display & alerts"
                        } else {
                            "显示与提醒"
                        },
                    ),
                    (
                        PAD_DIP + LEFT_WIDTH_DIP + 32,
                        if en {
                            "Refresh & thresholds"
                        } else {
                            "刷新与阈值"
                        },
                    ),
                ] {
                    let mut bounds = RECT {
                        left: scale(x, dpi),
                        top: scale(14, dpi),
                        right: r.right,
                        bottom: scale(53, dpi),
                    };
                    DrawTextW(
                        dc,
                        wide(title).as_ptr(),
                        -1,
                        &mut bounds,
                        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                    );
                }
                SelectObject(dc, prev);
                DeleteObject(font);
                EndPaint(hwnd, &ps);
                Some(0)
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                let id = GetDlgCtrlID(item.hwndItem);
                let bg = match id {
                    _ if item.itemState & ODS_SELECTED != 0 => 0x00b5d6b1,
                    ID_SAVE => MINT,
                    ID_CLOSE => 0x00f3efec,
                    ID_SKIN_NOTE => INK,
                    _ => return None,
                };
                let dc = item.hDC;
                let mut bounds = item.rcItem;
                FillRect(dc, &bounds, GetSysColorBrush(COLOR_WINDOW));
                rounded(dc, bounds, scale(14, dpi), bg);
                let saved = SaveDC(dc);
                SelectObject(dc, shared.font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, if bg == INK { MINT } else { INK });
                DrawTextW(
                    dc,
                    wide(&get_text(item.hwndItem)).as_ptr(),
                    -1,
                    &mut bounds,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                if item.itemState & ODS_FOCUS != 0 {
                    DrawFocusRect(dc, &bounds);
                }
                RestoreDC(dc, saved);
                Some(1)
            }
            _ => None,
        }
    }
}

use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetFocus,
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    WindowsAndMessaging::{
        WM_GETFONT, WM_KILLFOCUS, WM_NCDESTROY, WM_PRINTCLIENT, WM_SETFOCUS, WM_SETTEXT,
    },
};

fn rounded(dc: HDC, r: RECT, d: i32, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let old = SelectObject(dc, brush);
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(dc, r.left, r.top, r.right, r.bottom, d, d);
        SelectObject(dc, pen);
        SelectObject(dc, old);
        DeleteObject(brush);
    }
}

// Native autocheckboxes retain keyboard, accessibility and notification semantics.
pub(super) fn switch(hwnd: HWND, dpi: u32) {
    unsafe {
        SetWindowSubclass(hwnd, Some(switch_proc), 1, dpi as usize);
    }
}
unsafe extern "system" fn switch_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(switch_proc), id);
        }
        if msg != WM_PAINT && msg != WM_PRINTCLIENT {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            if matches!(msg, BM_SETCHECK | WM_SETFOCUS | WM_KILLFOCUS | WM_SETTEXT) {
                InvalidateRect(hwnd, null(), 0);
            }
            return result;
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = if msg == WM_PAINT {
            BeginPaint(hwnd, &mut ps)
        } else {
            wp as HDC
        };
        let saved = SaveDC(dc);
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r);
        let px = |v| scale(v, data as u32);
        FillRect(dc, &r, GetSysColorBrush(COLOR_WINDOW));
        SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, INK);
        let on = checked(hwnd);
        let x = r.right - px(34);
        let y = (r.bottom - px(19)) / 2;
        rounded(
            dc,
            RECT {
                left: x,
                top: y,
                right: r.right,
                bottom: y + px(19),
            },
            px(19),
            if on { TEAL } else { 0x00cfbfaf },
        );
        let k = x + px(if on { 17 } else { 2 });
        rounded(
            dc,
            RECT {
                left: k,
                top: y + px(2),
                right: k + px(15),
                bottom: y + px(17),
            },
            px(15),
            0x00ffffff,
        );
        if GetFocus() == hwnd {
            DrawFocusRect(dc, &r);
        }
        r.right = x - px(4);
        DrawTextW(
            dc,
            wide(&get_text(hwnd)).as_ptr(),
            -1,
            &mut r,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        RestoreDC(dc, saved);
        if msg == WM_PAINT {
            EndPaint(hwnd, &ps);
        }
        0
    }
}
