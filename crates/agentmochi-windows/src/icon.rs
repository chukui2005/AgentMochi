//! Direct2D quota glyphs with a supersampled GDI fallback. Both output premultiplied BGRA.
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;
pub const ICON_SIZE: usize = 32;
const N: usize = 128;

// Render the system typeface on black and use its coverage as an alpha mask.
fn digits(n: u8) -> Vec<u8> {
    let mut mask = vec![0; N * N];
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return mask;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = N as i32;
        info.bmiHeader.biHeight = -(N as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut ptr = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, std::ptr::null_mut(), 0);
        let font = CreateFontW(
            if n == 100 { -51 } else { -73 },
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            1,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            windows_sys::core::w!("Segoe UI"),
        );
        if !bmp.is_null() && !font.is_null() {
            let prev = SelectObject(dc, bmp);
            let old = SelectObject(dc, font);
            PatBlt(dc, 0, 0, 128, 128, BLACKNESS);
            SetTextColor(dc, 0xffffff);
            SetBkColor(dc, 0);
            let mut r = RECT {
                left: 0,
                top: -4,
                right: 128,
                bottom: 124,
            };
            let chars: Vec<_> = n.to_string().encode_utf16().collect();
            DrawTextW(
                dc,
                chars.as_ptr(),
                chars.len() as i32,
                &mut r,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            GdiFlush();
            for (i, a) in mask.iter_mut().enumerate() {
                *a = *ptr.cast::<u8>().add(4 * i + 1);
            }
            SelectObject(dc, old);
            SelectObject(dc, prev);
        }
        DeleteObject(font);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    mask
}

pub fn render_bgra() -> Vec<u8> {
    ball(None)
}
fn fallback(cell: Option<&agentmochi_core::summary::Cell>) -> Vec<u8> {
    use agentmochi_core::summary::Tone;
    let pct = cell.and_then(|c| c.percent).map(|n| n.min(100));
    let color = match cell.map(|v| v.tone) {
        Some(Tone::Red) => [122., 101., 255.],
        Some(Tone::Yellow) => [95., 194., 255.],
        Some(Tone::Gray) => [208., 182., 162.],
        _ => [207., 230., 93.],
    };
    let mask = pct.map(digits);
    let mut sums = vec![0u16; 32 * 32 * 4];
    for y in 0..N {
        for x in 0..N {
            let dx = x as f32 - 63.5;
            let dy = y as f32 - 63.5;
            let d = dx.hypot(dy);
            if d > 63. {
                continue;
            }
            let i = 4 * (y / 4 * 32 + x / 4);
            let ink = [37., 26., 16.];
            let rgb = if d >= 51. {
                if pct.is_none_or(|n| {
                    dx.atan2(-dy).rem_euclid(std::f32::consts::TAU)
                        < std::f32::consts::TAU * n as f32 / 100.
                }) {
                    color
                } else {
                    [112., 93., 77.]
                }
            } else if let Some(alpha) = &mask {
                let a = alpha[y * N + x] as f32 / 255.;
                ink.map(|v| v * (1. - a) + 255. * a)
            } else if ((dx.abs() - 10.).powi(2) + (dy.abs() - 4.).max(0.).powi(2)) < 25. {
                ink
            } else if d < 31. || (dx.abs() < 31. && (0.0..22.0).contains(&dy)) {
                color
            } else {
                ink
            };
            for j in 0..3 {
                sums[i + j] += rgb[j] as u16;
            }
            sums[i + 3] += 255;
        }
    }
    sums.into_iter().map(|v| ((v + 8) / 16) as u8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_ball_distinguishes_empty_full_and_unavailable() {
        use agentmochi_core::summary::{Cell, Tone};
        let draw = |percent| {
            ball(Some(&Cell {
                mark: "CX".into(),
                text: String::new(),
                percent,
                tone: Tone::Green,
            }))
        };
        assert_ne!(draw(None), draw(Some(0)));
        assert_ne!(draw(Some(100)), draw(Some(0)));
        for n in 0..=100 {
            let pixels = draw(Some(n));
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] > 235 && p[1] > 235 && p[2] > 235)
            );
            for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                if *pixel == [255; 4] {
                    assert!(
                        ((i % 32) as f32 - 15.5).hypot((i / 32) as f32 - 15.5) < 13.,
                        "{n}"
                    );
                }
            }
            assert_eq!(pixels.len(), 32 * 32 * 4);
            assert_eq!(pixels[3], 0);
            assert_eq!(pixel_at(&pixels, 16, 16)[3], 255);
        }
    }
    fn pixel_at(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
        let index = (y * ICON_SIZE + x) * 4;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    }

    #[test]
    fn icon_has_transparent_background_and_opaque_mochi_center() {
        let pixels = render_bgra();
        assert_eq!(pixels.len(), ICON_SIZE * ICON_SIZE * 4);
        for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31)] {
            assert_eq!(pixel_at(&pixels, x, y)[3], 0, "corner {x},{y}");
        }
        assert_eq!(pixel_at(&pixels, 15, 18)[3], 255);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| (1..255).contains(&p[3]))
        );
        assert_ne!(pixel_at(&pixels, 13, 16), pixel_at(&pixels, 16, 16));
    }
}
pub fn ball(cell: Option<&agentmochi_core::summary::Cell>) -> Vec<u8> {
    orb(cell, ICON_SIZE as u32).unwrap_or_else(|_| fallback(cell))
}
pub(crate) fn orb(
    cell: Option<&agentmochi_core::summary::Cell>,
    size: u32,
) -> windows::core::Result<Vec<u8>> {
    use agentmochi_core::summary::Tone;
    let pct = cell.and_then(|c| c.percent).map(|n| n.min(100));
    let (top, base) = match cell.map(|c| c.tone) {
        Some(Tone::Red) => (0xee526d, 0xaf1247),
        Some(Tone::Yellow) => (0xe48a23, 0xa94a09),
        Some(Tone::Gray) => (0x818da8, 0x48536d),
        _ => (0x8676fa, 0x4933c7),
    };
    crate::native::paint(size, size, size as f32 / 32., |c| {
        c.gradient([0., 0., 32., 32.], 16., 0xdadfff, top)?;
        let inner = [1.3, 1.3, 29.4, 29.4];
        c.gradient(inner, 14.7, 0x465177, 0x1e2545)?;
        if let Some(n) = pct {
            let h = 29.4 * n as f32 / 100.;
            if n > 0 {
                c.clip([0., 30.7 - h, 32., h], || {
                    c.gradient(inner, 14.7, top, base)
                })?;
            }
            c.text(
                [0., -0.7, 32., 32.],
                n.to_string(),
                if n == 100 { 14. } else { 20. },
                0xffffff,
                0,
                true,
            )?;
        } else {
            c.gradient(inner, 14.7, top, base)?;
            for x in [10., 18.] {
                c.fill([x, 11., 4., 10.], 2., 0xffffff)
            }
        }
        Ok(())
    })
}
#[cfg(test)]
#[test]
fn native_levels() {
    use agentmochi_core::summary::{Cell, Tone};
    let mut prev = vec![];
    let mut samples = vec![];
    for tone in [Tone::Green, Tone::Yellow, Tone::Red, Tone::Gray] {
        for percent in [None, Some(0), Some(8), Some(50), Some(76), Some(100)] {
            let cell = Cell {
                mark: String::new(),
                text: String::new(),
                tone,
                percent,
            };
            let p = orb(Some(&cell), 32).unwrap();
            assert_ne!(prev, p);
            prev = p.clone();
            samples.extend(p);
        }
    }
    if let Some(path) = std::env::var_os("MOCHI_TEST_SWATCHES") {
        std::fs::write(path, samples).unwrap()
    }
}
