//! System backdrop lives behind the client area. Clients provide premultiplied BGRA.
use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::*,
        WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
        },
    },
};

// Only in the interactive test binary. Force the real DWM call to reject a
// backdrop without touching the compositor or other windows on the desktop.
#[cfg(test)]
thread_local! {
    pub(crate) static REJECT_BACKDROP: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

pub fn animations_enabled() -> bool {
    let mut enabled = 0i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        ) != 0
            && enabled != 0
    }
}

pub fn contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            (&mut hc as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && hc.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}
pub fn configure(hwnd: HWND, header: i32, side: i32) -> bool {
    let enable = !contrast() && crate::icon::preference("EnableTransparency");
    unsafe {
        let attr = |key: i32, value: i32| {
            #[cfg(test)]
            if key == DWMWA_SYSTEMBACKDROP_TYPE
                && value == DWMSBT_TRANSIENTWINDOW
                && REJECT_BACKDROP.get().is_some()
            {
                let hr = DwmSetWindowAttribute(hwnd, key as u32, (&value as *const i32).cast(), 0);
                REJECT_BACKDROP.set(Some(hr));
                return hr >= 0;
            }
            DwmSetWindowAttribute(hwnd, key as u32, (&value as *const i32).cast(), 4) >= 0
        };
        attr(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
        apply_backdrop(
            enable,
            |kind| attr(DWMWA_SYSTEMBACKDROP_TYPE, kind),
            |margins| DwmExtendFrameIntoClientArea(hwnd, &margins) >= 0,
            header,
            side,
        )
    }
}
fn apply_backdrop(
    enable: bool,
    mut set: impl FnMut(i32) -> bool,
    extend: impl FnOnce(MARGINS) -> bool,
    header: i32,
    side: i32,
) -> bool {
    let supported = enable && set(DWMSBT_TRANSIENTWINDOW);
    let m = if supported && header < 0 { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: if supported && side > 0 { side } else { m },
        cxRightWidth: m,
        cyTopHeight: if supported { header } else { 0 },
        cyBottomHeight: m,
    };
    if extend(margins) && supported {
        return true;
    }
    set(DWMSBT_NONE);
    false
}

pub fn changed(msg: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    matches!(
        msg,
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED | WM_SYSCOLORCHANGE
    )
}

/// Count real queued paint/timer messages after the initial layout and font pass.
/// Exercise only the test window. Never consume input from another UI thread.
#[cfg(test)]
pub(crate) fn check_idle(hwnd: HWND, name: &str) {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let pump = |ms| unsafe {
        let until = Instant::now() + Duration::from_millis(ms);
        let mut paints = 0;
        let mut timers = 0;
        let mut msg = MSG::default();
        while Instant::now() < until {
            if PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                paints += u32::from(msg.message == WM_PAINT);
                timers += u32::from(msg.message == WM_TIMER);
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_ne!(IsWindowVisible(hwnd), 0, "lost {name} during idle test");
        (paints, timers)
    };
    pump(650);
    let (paints, timers) = pump(1000);
    eprintln!("idle {name} 1000ms paints={paints} timers={timers}");
    // Allow a one-shot cache release or a late layout. Reject a redraw loop.
    assert!(paints <= 2 && timers <= 2, "{name} is still updating");
}

// Map opaque panels and dashboard surfaces to the system text/background pair.
pub fn high_contrast(pixels: &mut [u8]) {
    let bg = unsafe { GetSysColor(COLOR_WINDOW) }.to_le_bytes();
    let fg = unsafe { GetSysColor(COLOR_WINDOWTEXT) }.to_le_bytes();
    map_contrast(pixels, bg, fg);
}
fn map_contrast(pixels: &mut [u8], bg: [u8; 4], fg: [u8; 4]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        let v = (p[0] as i32 * 11 + p[1] as i32 * 59 + p[2] as i32 * 30) / 100;
        // The desktop palette uses luma 247 for the canvas and 230 for borders.
        // Keep the canvas flat and reserve a visible middle tone for outlines
        // and progress tracks, well apart from both the canvas and the text.
        // White glyphs blended onto the blue primary action would otherwise
        // collapse into the same foreground as the button at small sizes.
        // Their blue-red separation scales linearly with the remaining fill.
        let [b, _, r, _] = agentmochi_ui::palette::BLUE.to_le_bytes();
        let chroma = i32::from(b - r);
        // Only pixels on the accent-to-white line qualify. The neutral
        // border is also blue-shifted, but must keep its middle tone.
        let on_accent = (i32::from(255 - p[0]) * i32::from(255 - r)
            - i32::from(255 - p[2]) * i32::from(255 - b))
        .abs()
            <= 255;
        let coverage = if on_accent && p[0] >= b && p[0] > p[1] && p[1] > p[2] {
            (i32::from(p[0] - p[2]) * 100 / chroma).min(100)
        } else if v >= 230 {
            (246 - v).max(0) * 3
        } else {
            (48 + 230 - v).min(100)
        };
        for i in 0..3 {
            p[2 - i] = ((bg[i] as i32 * (100 - coverage) + fg[i] as i32 * coverage) / 100) as u8;
        }
        p[3] = 255;
    }
}

#[test]
fn contrast_retains_antialiasing_on_primary_actions() {
    for (bg, fg) in [(0, 255), (255, 0)] {
        let mut samples = [[235, 99, 37, 255], [247, 194, 170, 255], [255; 4]];
        map_contrast(samples.as_flattened_mut(), [bg; 4], [fg; 4]);
        assert_eq!(samples[0][0], fg);
        assert_eq!(samples[2][0], bg);
        assert!(samples[1][0].abs_diff(fg) > 140);
        assert!(samples[1][0].abs_diff(bg) > 65);
    }
}

#[test]
fn contrast_separates_input_borders_from_background_and_focus() {
    use agentmochi_ui::palette::{BACKGROUND, BLUE, BORDER, CARD};
    for (bg, fg) in [(32, 255), (255, 0)] {
        let mut pixels = [BACKGROUND, CARD, BORDER, BLUE].map(u32::to_le_bytes);
        map_contrast(pixels.as_flattened_mut(), [bg; 4], [fg; 4]);
        assert_eq!(pixels[0], [bg, bg, bg, 255]);
        assert_eq!(pixels[0], pixels[1]);
        assert_eq!(pixels[3], [fg, fg, fg, 255]);
        assert!(pixels[2][0].abs_diff(bg) >= 90);
        assert!(pixels[2][0].abs_diff(fg) >= 90);
    }
}

#[test]
fn contrast_uses_system_rgb_on_both_backgrounds() {
    for (bg, fg) in [
        ([0, 0, 0, 0], [255, 235, 20, 0]),
        ([255, 255, 255, 0], [16, 32, 48, 0]),
    ] {
        let mut pixels = [255, 255, 255, 255, 39, 24, 17, 255, 235, 99, 37, 255];
        map_contrast(&mut pixels, bg, fg);
        assert_eq!(
            pixels,
            [
                bg[2], bg[1], bg[0], 255, fg[2], fg[1], fg[0], 255, fg[2], fg[1], fg[0], 255
            ]
        );
    }
}

#[test]
fn disabled_or_failed_backdrop_reverts_to_solid() {
    for enable in [false, true] {
        for accepted in [false, true] {
            for extended in [false, true] {
                let mut calls = vec![];
                let result = apply_backdrop(
                    enable,
                    |kind| {
                        calls.push(kind);
                        accepted
                    },
                    |m| {
                        assert_eq!(m.cyTopHeight, if enable && accepted { -1 } else { 0 });
                        extended
                    },
                    -1,
                    0,
                );
                assert_eq!(result, enable && accepted && extended);
                assert_eq!(
                    calls.last(),
                    Some(&if result {
                        DWMSBT_TRANSIENTWINDOW
                    } else {
                        DWMSBT_NONE
                    })
                );
                if !enable {
                    assert_eq!(calls, vec![DWMSBT_NONE]);
                }
            }
        }
    }
}
