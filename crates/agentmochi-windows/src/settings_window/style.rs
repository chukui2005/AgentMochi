//! Keep native input, combo and checkbox semantics. Paint section titles and actions.
use super::*;
use windows_sys::Win32::{
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
        WindowsAndMessaging::{GetDlgCtrlID, WM_CTLCOLORSTATIC, WM_DRAWITEM, WM_PAINT},
    },
};

use windows_sys::Win32::UI::WindowsAndMessaging::{
    SW_SHOWNA, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_ERASEBKGND,
};
pub(crate) const BG: u32 = 0xfcf4f2;
pub(crate) const SURFACE: u32 = 0xffffff;
const FIELD: u32 = 0xf8f1ee;
const INK: u32 = 0x3b2520;
const MUTED: u32 = 0x7a6159;
const ACCENT: u32 = 0xda5668;
const SIDE: u32 = 0xfdf0ed;
const ACTIVE: u32 = 0xf9dfde;

pub(super) fn select_page(hwnd: HWND, shared: &Shared, page: i32) {
    shared.page.set(page);
    unsafe {
        for h in shared.handles.all() {
            let group = match GetDlgCtrlID(h) {
                ID_ENGLISH | ID_AUTOSTART | ID_VISIBLE | ID_REFRESH_LABEL | ID_REFRESH_EDIT
                | ID_RETENTION_EDIT | ID_RETENTION_LABEL => 0,
                ID_SLOTS3 | ID_URGENT | ID_MODE_NOTE | ID_CAROUSEL_ALL..=ID_ACTIVE_EDIT => 1,
                ID_SKIN_NOTE | ID_CHARACTER => 3,
                ID_SAVE | ID_CLOSE | ID_NOTICE => continue,
                _ => 2,
            };
            ShowWindow(h, if page == group { SW_SHOWNA } else { SW_HIDE });
        }
        InvalidateRect(hwnd, null(), 1);
    }
}

pub(crate) fn colors(dc: HDC, bg: u32, fg: u32) -> isize {
    unsafe {
        SetTextColor(dc, fg);
        SetBkColor(dc, bg);
        SetDCBrushColor(dc, bg);
        GetStockObject(DC_BRUSH) as isize
    }
}
pub(crate) fn fill(dc: HDC, r: RECT, bg: u32) {
    unsafe {
        SetDCBrushColor(dc, bg);
        FillRect(dc, &r, GetStockObject(DC_BRUSH));
    }
}
pub(crate) fn caption(dc: HDC, mut r: RECT, text: &str, size: i32, weight: u32, color: u32) {
    unsafe {
        let f = create_font(size, weight);
        let old = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            wide(text).as_ptr(),
            -1,
            &mut r,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
        DeleteObject(f);
    }
}

pub(crate) fn action(item: &DRAWITEMSTRUCT, font: HFONT, dpi: u32, bg: u32, primary: bool) {
    unsafe {
        let dc = item.hDC;
        let save = SaveDC(dc);
        let mut r = item.rcItem;
        fill(dc, r, bg);
        let pressed = item.itemState & ODS_SELECTED != 0;
        rounded(
            dc,
            r,
            scale(16, dpi),
            if pressed {
                MUTED
            } else if primary {
                ACCENT
            } else {
                FIELD
            },
        );
        SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, if pressed || primary { BG } else { INK });
        DrawTextW(
            dc,
            wide(&get_text(item.hwndItem)).as_ptr(),
            -1,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        if item.itemState & ODS_FOCUS != 0 {
            DrawFocusRect(dc, &r);
        }
        RestoreDC(dc, save);
    }
}

pub(super) fn paint(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    shared: &Shared,
) -> Option<LRESULT> {
    let dpi = shared.dpi.get();
    let px = |v| scale(v, dpi);
    let page = shared.page.get();
    let rect = |l, t, r, b| RECT {
        left: px(l),
        top: px(t),
        right: px(r),
        bottom: px(b),
    };
    unsafe {
        match msg {
            WM_ERASEBKGND => Some(1),
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let (bg, fg) = match GetDlgCtrlID(lp as HWND) {
                    ID_MODE_NOTE => (BG, MUTED),
                    ID_NOTICE => (BG, ACCENT),
                    _ if msg == WM_CTLCOLORSTATIC => (SURFACE, INK),
                    _ => (FIELD, INK),
                };
                Some(colors(wp as HDC, bg, fg))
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
                fill(dc, r, BG);
                fill(
                    dc,
                    RECT {
                        right: px(190),
                        ..r
                    },
                    SIDE,
                );
                rounded(dc, rect(27, 34, 51, 58), px(24), ACCENT);

                for x in [34, 41] {
                    rounded(dc, rect(x, 44, x + 3, 49), px(3), BG);
                }
                caption(
                    dc,
                    rect(62, 24, 184, 68),
                    "AgentMochi",
                    17i32 * dpi as i32 / 96,
                    650,
                    INK,
                );
                caption(
                    dc,
                    RECT {
                        left: px(28),
                        top: r.bottom - px(68),
                        bottom: r.bottom - px(20),
                        right: px(180),
                    },
                    concat!("v", env!("CARGO_PKG_VERSION")),
                    px(13),
                    400,
                    MUTED,
                );
                let (zh, eng, sub, description) = PAGES[page as usize];
                caption(
                    dc,
                    rect(220, 19, 755, 56),
                    if en { eng } else { zh },
                    px(24),
                    650,
                    INK,
                );
                caption(
                    dc,
                    rect(220, 56, 758, 85),
                    if en { description } else { sub },
                    px(14),
                    400,
                    MUTED,
                );
                let edge = r.right - px(30);
                let box_rect = |a, b| RECT {
                    right: edge,
                    ..rect(
                        220,
                        if a == 0 { 100 } else { 107 + a * 48 },
                        755,
                        96 + b * 48,
                    )
                };
                let (split, end, fields) = match page {
                    0 => (3, 5, &[3, 4][..]),
                    1 => (3, 7, &[0, 3, 5, 6][..]),
                    2 => (4, 7, &[1, 2, 3, 5, 6][..]),
                    _ => (4, 6, &[][..]),
                };
                for (a, b) in [(0, split), (split, end)] {
                    rounded(dc, box_rect(a, b), px(24), SURFACE);
                    for n in a + 1..b {
                        if page != 3 || n >= 5 {
                            fill(
                                dc,
                                RECT {
                                    left: px(238),
                                    right: edge - px(18),
                                    top: px(101 + n * 48),
                                    bottom: px(101 + n * 48) + 1,
                                },
                                FIELD,
                            );
                        }
                    }
                }
                for n in fields {
                    let y = 109 + n * 48;
                    rounded(
                        dc,
                        RECT {
                            left: edge - px(216),
                            right: edge - px(16),
                            top: px(y),
                            bottom: px(y + 33),
                        },
                        px(12),
                        FIELD,
                    );
                }
                if page == 3 {
                    for (i, c) in [ACCENT, 0x2379ce, 0x5940d4].into_iter().enumerate() {
                        let x = 302 + i as i32 * 182;
                        rounded(dc, rect(x - 32, 136, x + 32, 200), px(64), BG);
                        rounded(dc, rect(x - 19, 151, x + 19, 185), px(32), c);
                        for k in [x - 7, x + 4] {
                            let y = 165 + i as i32;
                            rounded(dc, rect(k, y, k + 4, y + 8 - i as i32 * 2), px(4), BG);
                        }
                        let label = if en {
                            ["Warning", "Critical", "Forecast"]
                        } else {
                            ["额度预警", "紧急提醒", "预测耗尽"]
                        };
                        caption(
                            dc,
                            rect(x - 28, 213, x + 66, 244),
                            label[i],
                            px(14),
                            500,
                            INK,
                        );
                    }
                    caption(
                        dc,
                        rect(222, 410, 750, 452),
                        if en {
                            "No skin installed? Text notifications still work."
                        } else {
                            "未配置精灵皮肤的服务仍可使用文字提醒。"
                        },
                        px(14),
                        400,
                        MUTED,
                    );
                }
                EndPaint(hwnd, &ps);
                Some(0)
            }
            WM_DRAWITEM if lp != 0 => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                let id = GetDlgCtrlID(item.hwndItem);
                if (NAV..NAV + 4).contains(&id) {
                    let active = id == NAV + page;
                    let dc = item.hDC;
                    let r = item.rcItem;
                    fill(dc, r, SIDE);
                    if active || item.itemState & ODS_SELECTED != 0 {
                        rounded(dc, r, px(16), ACTIVE);
                    }
                    let fg = if active { ACCENT } else { MUTED };
                    let font = CreateFontW(
                        -px(17),
                        0,
                        0,
                        0,
                        400,
                        0,
                        0,
                        0,
                        1,
                        0,
                        0,
                        5,
                        0,
                        windows_sys::core::w!("Segoe MDL2 Assets"),
                    );
                    let old = SelectObject(dc, font);
                    SetBkMode(dc, TRANSPARENT as i32);
                    SetTextColor(dc, fg);
                    let glyph = [0xe713, 0xe7f4, 0xea8f, 0xe735][(id - NAV) as usize];
                    let mut icon = RECT { left: px(16), ..r };
                    DrawTextW(dc, &glyph, 1, &mut icon, DT_SINGLELINE | DT_VCENTER);
                    SelectObject(dc, old);
                    DeleteObject(font);
                    caption(
                        dc,
                        RECT { left: px(48), ..r },
                        &get_text(item.hwndItem),
                        px(15),
                        if active { 600 } else { 400 },
                        fg,
                    );
                    if item.itemState & ODS_FOCUS != 0 {
                        rounded(dc, rect(4, 12, 7, 30), px(3), ACCENT);
                    }
                } else {
                    action(
                        item,
                        shared.font,
                        dpi,
                        if id == ID_SKIN_NOTE { SURFACE } else { BG },
                        id == ID_SAVE,
                    );
                }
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

pub(crate) fn rounded(dc: HDC, r: RECT, d: i32, color: u32) {
    unsafe {
        if crate::native::round_dc(dc, r, d, color).is_ok() {
            return;
        }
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
            if matches!(
                msg,
                BM_SETCHECK | CB_SETCURSEL | WM_SETFOCUS | WM_KILLFOCUS | WM_SETTEXT
            ) {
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
        fill(dc, r, SURFACE);
        SelectObject(dc, SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, INK);
        if GetDlgCtrlID(hwnd) == ID_MODE_COMBO {
            fill(dc, r, FIELD);
            caption(
                dc,
                RECT {
                    right: r.right - px(25),
                    ..r
                },
                &get_text(hwnd),
                px(14),
                400,
                INK,
            );
            caption(
                dc,
                RECT {
                    left: r.right - px(20),
                    ..r
                },
                "⌄",
                px(17),
                600,
                if GetFocus() == hwnd { ACCENT } else { MUTED },
            );
            RestoreDC(dc, saved);
            if msg == WM_PAINT {
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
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
            if on { ACCENT } else { 0xbcaea9 },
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
            SURFACE,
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

pub(crate) fn light_title(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    let enable = 0i32;
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&enable as *const i32).cast(),
            4,
        );
    }
}
