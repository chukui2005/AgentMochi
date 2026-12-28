//! Coverage sampled at subpixel resolution, premultiplied BGRA for both Shell and layered windows.
use crate::RingStyle;
use agentmochi_core::summary::{Cell, Tone};
use agentmochi_ui::palette;
use std::f32::consts::{PI, TAU};
pub const ICON_SIZE: usize = 32;

#[cfg(feature = "text-marks")]
pub(crate) fn logo(_: &str) -> Option<&'static [u8; 9216]> {
    None
}

#[cfg(not(feature = "text-marks"))]
// 96 × 96 alpha masks from @lobehub/icons-static-svg 1.107.0. See marks/LICENSE.
pub(crate) fn logo(mark: &str) -> Option<&'static [u8; 9216]> {
    Some(match mark {
        "DS" => include_bytes!("marks/deepseek.alpha"),
        "CL" => include_bytes!("marks/claude.alpha"),
        "CX" => include_bytes!("marks/codex.alpha"),
        "KM" => include_bytes!("marks/kimi.alpha"),
        "GH" => include_bytes!("marks/githubcopilot.alpha"),
        "CU" => include_bytes!("marks/cursor.alpha"),
        "GL" => include_bytes!("marks/zhipu.alpha"),
        "SF" => include_bytes!("marks/siliconcloud.alpha"),
        "OR" => include_bytes!("marks/openrouter.alpha"),
        _ => return None,
    })
}
pub fn preference(name: &str) -> bool {
    use windows_sys::Win32::System::Registry::*;
    let mut value = 1u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::core::w!(
                "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"
            ),
            crate::wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut 4,
        ) == 0
            && value != 0
    }
}
pub fn light() -> bool {
    preference("SystemUsesLightTheme")
}
pub fn render_bgra() -> Vec<u8> {
    ring(None, ICON_SIZE, true)
}

const TRACK: u32 = 54;

// Endpoint caps are part of the measured sweep. Do not let two caps close
// the remaining gap at 99%, or turn 0% into a colored dot.
fn rounded_arc(offset: f32, span: f32, radius: f32, radial: f32, half: f32) -> bool {
    let start = half / radius;
    let end = (span - start).max(start);
    let distance = (offset - offset.clamp(start, end)).abs();
    radial.hypot(radius * distance) <= half
}

fn coverage(x: f32, y: f32, pct: Option<u8>, width: f32, style: RingStyle) -> u32 {
    let half = width * 0.5;
    let radius = 0.48 - half;
    let radial = (x.hypot(y) - radius).abs();
    if radial > half {
        return 0;
    }
    let a = y.atan2(x).rem_euclid(TAU);
    let (offset, span, percent) = match style {
        RingStyle::Split(parts) => {
            let upper = y < 0.;
            let gap = 0.125;
            let offset = (a - PI).abs() - gap;
            let span = PI - 2. * gap;
            if !rounded_arc(offset, span, radius, radial, half) {
                return 0;
            }
            (offset, span, parts[usize::from(!upper)].0)
        }
        RingStyle::Balance => return 160,
        RingStyle::Standard => match pct {
            Some(n) => (a, TAU, n),
            None => {
                let d = ((a * 10.).rem_euclid(TAU) - PI).abs();
                return if radial.hypot((d - 1.15).max(0.) * radius * 0.1) <= half {
                    160
                } else {
                    0
                };
            }
        },
    };
    if percent == 0 {
        return 80;
    }
    let end = span * f32::from(percent) / 100.;
    if percent >= 100 || rounded_arc(offset, end, radius, radial, half) {
        255
    } else {
        TRACK
    }
}

pub(super) fn foreground(light: bool) -> u32 {
    if light {
        palette::TEXT
    } else {
        palette::BACKGROUND
    }
}

pub(super) fn status_ink(tone: Tone, light: bool) -> u32 {
    match tone {
        Tone::Yellow => {
            if light {
                0xb15c04
            } else {
                0xffbf55
            }
        }
        Tone::Red => {
            if light {
                0xd03536
            } else {
                0xff6761
            }
        }
        _ => foreground(light),
    }
}

pub(super) fn provider_ink(mark: &str, light: bool) -> u32 {
    match mark {
        "DS" => {
            if light {
                0x315ff0
            } else {
                0x82b1ff
            }
        }
        "CL" => {
            if light {
                0xbd502a
            } else {
                0xff996f
            }
        }
        _ => foreground(light),
    }
}

pub(super) fn hover_ink(color: u32, light: bool, hovered: bool) -> u32 {
    if !hovered {
        return color;
    }
    let channel = |shift: u32| {
        let c = (color >> shift) as u8;
        let c = if light {
            c.saturating_sub(12)
        } else {
            c.saturating_add(12)
        };
        u32::from(c) << shift
    };
    channel(0) | channel(8) | channel(16)
}

// The empty-account icon has its own surface. Use the shared brand geometry
// directly so even a Direct2D failure cannot turn it into a provider ring.
fn brand(side: usize, light: bool, hovered: bool) -> Vec<u8> {
    let mut result = vec![0; side * side * 4];
    let scale = side as f32 / 32.;
    for ([x, y, w, h], radius, color) in agentmochi_ui::brand_parts(scale, scale, 30. * scale) {
        let face = color == palette::TEXT;
        let ink = if face == light {
            palette::TEXT
        } else {
            palette::CARD
        };
        let ink = hover_ink(ink, light, hovered && face);
        for (i, pixel) in result.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let px = (i % side) as f32 + 0.5;
            let py = (i / side) as f32 + 0.5;
            let dx = (px - x - w * 0.5).abs();
            let dy = ((py - y - h * 0.5).abs() - (h - w) * 0.5).max(0.);
            let alpha = ((radius + 0.5 - dx.hypot(dy)).clamp(0., 1.) * 255.).round() as u32;
            for (j, channel) in pixel.iter_mut().enumerate() {
                let src = if j == 3 { 255 } else { (ink >> (j * 8)) & 255 };
                *channel = ((src * alpha + u32::from(*channel) * (255 - alpha) + 127) / 255) as u8;
            }
        }
    }
    result
}

pub fn ring(cell: Option<&Cell>, side: usize, light: bool) -> Vec<u8> {
    styled(cell, side, light, RingStyle::Standard)
}
pub fn styled(cell: Option<&Cell>, side: usize, light: bool, style: RingStyle) -> Vec<u8> {
    styled_for_hover(cell, side, light, style, false)
}
pub(crate) fn styled_for_hover(
    cell: Option<&Cell>,
    side: usize,
    light: bool,
    style: RingStyle,
    hovered: bool,
) -> Vec<u8> {
    let Some(cell) = cell else {
        return brand(side, light, hovered);
    };
    let mark = cell.mark.as_str();
    let mask = logo(mark);
    let (style, pct) = if cell.tone == Tone::Gray {
        (RingStyle::Standard, None)
    } else {
        (style, cell.percent)
    };
    let ink = foreground(light);
    let center = provider_ink(mark, light);
    let mut result = vec![0; side * side * 4];
    if mask.is_none()
        && let Ok(p) = crate::native::paint(side as u32, side as u32, side as f32 / 32., |c| {
            c.text(
                [5., 4., 22., 23.],
                mark,
                if mark.len() == 1 { 14. } else { 11. },
                center,
                0,
                true,
            )
        })
    {
        result = p
    }
    const SS: usize = 6;
    // A 1.5 DIP stroke in a 24 DIP taskbar slot, with a pixel floor for small icons.
    let width = (1.5_f32 / 24.).max(1.25 / side as f32);
    let track_ink = hover_ink(ink, light, hovered);
    for (i, pixel) in result.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let mut alpha = 0;
        let tone = match style {
            RingStyle::Split(parts) => parts[usize::from(i / side >= side / 2)].1,
            RingStyle::Standard if pct.is_none() => Tone::Gray,
            _ => cell.tone,
        };
        let mut color = hover_ink(status_ink(tone, light), light, hovered);
        let mut track = 0;
        for j in 0..SS * SS {
            let coord =
                |v: usize, s: usize| (v as f32 + (s as f32 + 0.5) / SS as f32) / side as f32 - 0.5;
            let x = coord(i % side, j % SS);
            let y = coord(i / side, j / SS);
            if x.hypot(y) < 0.35 {
                if let Some(m) = mask {
                    let sample = |z: f32| (z * 160. + 48.) as isize;
                    let (u, v) = (sample(x), sample(y));
                    if (0..96).contains(&u) && (0..96).contains(&v) {
                        alpha += m[(v * 96 + u) as usize] as u32;
                        color = center;
                    }
                }
            } else {
                let sample = coverage(x, y, pct, width, style);
                if sample == TRACK {
                    track += sample
                }
                alpha += sample;
            }
        }
        if alpha != 0 {
            let a = (alpha + 18) / 36;
            for (j, c) in pixel[..3].iter_mut().enumerate() {
                let channel = |rgb: u32| (rgb >> (8 * j)) & 255;
                let value = (channel(color) * (alpha - track) + channel(track_ink) * track) / alpha;
                *c = (value * a / 255) as u8
            }
            pixel[3] = a as u8;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "text-marks"))]
    #[test]
    fn claude_replaces_both_brand_eyes_and_leaves_the_gaps_clear() {
        let cell = Cell {
            mark: "CL".into(),
            text: String::new(),
            tone: Tone::Green,
            percent: Some(42),
        };
        for side in [16, 24, 30, 36, 48] {
            for light in [true, false] {
                let empty = ring(None, side, light);
                let claude = ring(Some(&cell), side, light);
                let bgra = if light {
                    [0x2a, 0x50, 0xbd]
                } else {
                    [0x6f, 0x99, 0xff]
                };
                let mut clear = 0;
                let mut ink = 0;
                for (i, px) in claude.as_chunks::<4>().0.iter().enumerate() {
                    let x = (i % side) as f32 + 0.5 - side as f32 * 0.5;
                    let y = (i / side) as f32 + 0.5 - side as f32 * 0.5;
                    if x.hypot(y) > side as f32 * 0.34 {
                        continue;
                    }
                    assert_eq!(empty[i * 4 + 3], 255);
                    // Every covered subpixel, including the two former eye
                    // locations, must be Claude ink on a transparent surface.
                    for channel in 0..3 {
                        assert_eq!(
                            u32::from(px[channel]),
                            bgra[channel] * u32::from(px[3]) / 255
                        );
                    }
                    clear += usize::from(px[3] == 0);
                    ink += usize::from(px[3] > 128);
                }
                assert!(clear > 0 && ink > 0);
                assert_eq!(empty, ring(None, side, light));
            }
        }
    }

    #[test]
    fn hover_is_a_small_color_change_only_and_stale_data_drops_both_arcs() {
        let mut cell = Cell {
            mark: "CL".into(),
            text: String::new(),
            tone: Tone::Yellow,
            percent: Some(13),
        };
        let split = RingStyle::Split([(13, Tone::Yellow), (80, Tone::Green)]);
        for light in [true, false] {
            let base = styled(Some(&cell), 36, light, split);
            let hover = styled_for_hover(Some(&cell), 36, light, split, true);
            assert_ne!(base, hover);
            for (i, (a, b)) in base.iter().zip(hover).enumerate() {
                let x = (i / 4 % 36) as f32 - 17.5;
                let y = (i / 4 / 36) as f32 - 17.5;
                if i % 4 == 3 || x.hypot(y) < 14. {
                    assert_eq!(*a, b);
                }
                assert!(a.abs_diff(b) <= 12);
            }
        }
        cell.tone = Tone::Gray;
        let stale = styled(Some(&cell), 36, true, split);
        cell.tone = Tone::Green;
        cell.percent = None;
        assert_eq!(stale, ring(Some(&cell), 36, true));
        assert_ne!(stale, styled(Some(&cell), 36, true, RingStyle::Balance));
    }

    #[test]
    fn split_windows_keep_their_own_caps_and_endpoint_gaps() {
        let split = |n| RingStyle::Split([(n, Tone::Green), (0, Tone::Red)]);
        let at = |angle: f32, n| {
            let width = 1.5 / 24.;
            let radius = 0.48 - width * 0.5;
            coverage(
                radius * angle.cos(),
                radius * angle.sin(),
                None,
                width,
                split(n),
            )
        };
        assert_eq!(at(0., 100), 0);
        assert_eq!(at(PI, 100), 0);
        assert_eq!(at(PI * 1.5, 0), 80);
        assert_eq!(at(PI * 1.5, 100), 255);
        assert_eq!(at(PI * 0.5, 100), 80);
        assert_eq!(at(TAU - 0.14, 99), TRACK);
        assert_eq!(at(TAU - 0.14, 100), 255);
    }

    #[test]
    fn identity_and_track() {
        let draw = |mark: &str, tone, percent| {
            ring(
                Some(&Cell {
                    mark: mark.into(),
                    text: String::new(),
                    tone,
                    percent,
                }),
                36,
                true,
            )
        };
        let ds = draw("DS", Tone::Green, Some(25));
        let red = draw("DS", Tone::Red, Some(25));
        assert_ne!(ds, red);
        assert_ne!(ds, draw("OR", Tone::Green, Some(25)));
        assert_eq!(
            draw("DS", Tone::Gray, Some(25)),
            draw("DS", Tone::Green, None)
        );
        for i in 0..36 * 36 {
            if (8..28).contains(&(i % 36)) && (8..28).contains(&(i / 36)) {
                assert_eq!(ds[i * 4..i * 4 + 4], red[i * 4..i * 4 + 4])
            }
        }
        let mut last = 0;
        for n in [0, 1, 25, 50, 99, 100] {
            let p = draw("DS", Tone::Green, Some(n));
            let opaque = p.as_chunks::<4>().0.iter().filter(|c| c[3] > 210).count();
            assert!(opaque > last);
            last = opaque;
            assert!(
                p.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|c| c[..3].iter().all(|x| *x <= c[3]))
            );
            assert_eq!(p[3], 0);
        }
    }
    #[test]
    #[cfg(feature = "text-marks")]
    fn explicit_text_build_omits_masks() {
        for mark in ["DS", "CL", "CX", "KM", "CU", "GH", "GL", "SF", "OR"] {
            assert!(logo(mark).is_none());
        }
    }
    #[cfg(not(feature = "text-marks"))]
    #[test]
    fn all_builtin_services_have_distinct_visible_logos() {
        use agentmochi_core::{model::Provider, summary::provider_mark};
        let icons = Provider::ALL.map(|p| logo(provider_mark(p)).expect("missing logo"));
        for (index, mask) in icons.iter().enumerate() {
            assert!(mask.contains(&0) && mask.contains(&255));
            assert!(!icons[..index].contains(mask));
        }
        assert!(logo("??").is_none());
    }

    #[test]
    fn swatches() {
        let Some(dir) = std::env::var_os("MOCHI_RING_PROOFS") else {
            return;
        };
        for size in [16, 20, 22, 24, 28, 30, 32, 33, 36, 44, 48] {
            for light in [true, false] {
                // Include the exact two-window fixture that exposed the collision.
                let mut identities = ring(None, size, light);
                for (mark, tone, percent, style) in [
                    (
                        "CL",
                        Tone::Green,
                        Some(42),
                        RingStyle::Split([(75, Tone::Green), (42, Tone::Green)]),
                    ),
                    ("DS", Tone::Green, None, RingStyle::Balance),
                    ("CX", Tone::Yellow, Some(18), RingStyle::Standard),
                    ("CL", Tone::Red, Some(5), RingStyle::Standard),
                    ("CL", Tone::Gray, None, RingStyle::Standard),
                ] {
                    let cell = Cell {
                        mark: mark.into(),
                        text: String::new(),
                        percent,
                        tone,
                    };
                    identities.extend(styled(Some(&cell), size, light, style));
                }
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("identity-{size}-{light}")),
                    identities,
                )
                .unwrap();
                let mut out = vec![];
                for mark in ["DS", "CL", "CX", "KM", "CU", "GH", "GL", "SF", "OR", "AB"] {
                    out.extend(ring(
                        Some(&Cell {
                            mark: mark.into(),
                            tone: Tone::Green,
                            percent: Some(72),
                            text: String::new(),
                        }),
                        size,
                        light,
                    ));
                }
                for (mark, style, pct) in [
                    (
                        "CX",
                        RingStyle::Split([(76, Tone::Green), (5, Tone::Red)]),
                        5,
                    ),
                    (
                        "CL",
                        RingStyle::Split([(14, Tone::Yellow), (86, Tone::Green)]),
                        14,
                    ),
                    ("OR", RingStyle::Standard, 68),
                    ("DS", RingStyle::Balance, 0),
                    ("KM", RingStyle::Balance, 0),
                ] {
                    out.extend(styled(
                        Some(&Cell {
                            mark: mark.into(),
                            tone: Tone::Green,
                            percent: (pct > 0).then_some(pct),
                            text: String::new(),
                        }),
                        size,
                        light,
                        style,
                    ));
                }
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("{size}-{light}")),
                    out,
                )
                .unwrap()
            }
        }
    }
}
