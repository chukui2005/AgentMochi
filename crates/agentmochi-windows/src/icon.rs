//! 原创麻薯托盘图标：32×32 像素画，运行时生成，不依赖外部素材。

pub const ICON_SIZE: usize = 32;

const OUTLINE: [u8; 4] = [42, 44, 74, 255]; // BGRA 深棕描边
const BODY: [u8; 4] = [214, 227, 251, 255]; // BGRA 麻薯米白
const SHADOW: [u8; 4] = [188, 198, 232, 255]; // 底部浅阴影
const EYE: [u8; 4] = [34, 36, 58, 255]; // 眼睛
const BLUSH: [u8; 4] = [176, 186, 244, 255]; // 腮红

/// 生成自上而下的 32bpp BGRA 像素，透明背景，适合 CreateDIBSection。
pub fn render_bgra() -> Vec<u8> {
    let mut pixels = vec![0u8; ICON_SIZE * ICON_SIZE * 4];
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let color = pixel(x as f32 + 0.5, y as f32 + 0.5);
            if let Some(color) = color {
                let index = (y * ICON_SIZE + x) * 4;
                pixels[index..index + 4].copy_from_slice(&color);
            }
        }
    }
    pixels
}

fn pixel(x: f32, y: f32) -> Option<[u8; 4]> {
    let outer = ellipse(x, y, 15.5, 18.0, 13.0, 11.0);
    if !outer {
        return None;
    }
    let inner = ellipse(x, y, 15.5, 18.0, 11.0, 9.0);
    if !inner {
        return Some(OUTLINE);
    }
    // 两只眼睛保持高对比，小尺寸下仍可辨认。
    if circle(x, y, 11.5, 17.5, 1.7) || circle(x, y, 20.5, 17.5, 1.7) {
        return Some(EYE);
    }
    if circle(x, y, 8.5, 21.0, 1.5) || circle(x, y, 23.5, 21.0, 1.5) {
        return Some(BLUSH);
    }
    if y > 24.5 {
        return Some(SHADOW);
    }
    Some(BODY)
}

fn ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> bool {
    let dx = (x - cx) / rx;
    let dy = (y - cy) / ry;
    dx * dx + dy * dy <= 1.0
}

fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

/// Premultiplied BGRA. No scale is implied for a monetary balance.
pub fn ball(cell: Option<&agentmochi_core::summary::Cell>) -> Vec<u8> {
    use agentmochi_core::summary::Tone;
    let pct = cell.and_then(|v| v.percent).map(|v| v.min(100));
    let accent = match cell.map(|v| v.tone) {
        Some(Tone::Green) => [210, 231, 110],
        Some(Tone::Red) => [116, 107, 255],
        Some(Tone::Yellow) => [101, 192, 255],
        _ => [203, 185, 168],
    };
    let mut pixels = vec![0; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let i = (y * 32 + x) * 4;
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let d = dx.hypot(dy);
            let alpha = (16. - d).clamp(0., 1.);
            let angle = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
            let c = if d < 12.0 {
                [52, 34, 26]
            } else if pct.is_none_or(|v| angle < std::f32::consts::TAU * v as f32 / 100.) {
                accent
            } else {
                [119, 98, 85]
            };
            for j in 0..3 {
                pixels[i + j] = (c[j] as f32 * alpha) as u8;
            }
            pixels[i + 3] = (255. * alpha) as u8;
        }
    }
    const DIGITS: [u16; 10] = [
        0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717,
    ];
    let digits = pct.map(|p| p.to_string()).unwrap_or_default();
    let w = if digits.len() == 3 { 2 } else { 3 };
    let left = 16 - (digits.len() * 4).saturating_sub(1) * w / 2;
    for (n, ch) in digits.bytes().enumerate() {
        let code = DIGITS[(ch - b'0') as usize];
        for y in 0..15 {
            for x in 0..3 * w {
                if code & (1 << (14 - y / 3 * 3 - x / w)) != 0 {
                    let i = ((y + 8) * 32 + left + 4 * w * n + x) * 4;
                    pixels[i..i + 4].fill(255);
                }
            }
        }
    }
    if pct.is_none() {
        for y in 9..23 {
            for x in 9..23 {
                if (x as f32 - 15.5).hypot(y as f32 - 15.5) < 5.5 {
                    let i = (y * 32 + x) * 4;
                    pixels[i..i + 3].copy_from_slice(&accent);
                }
            }
        }
    }
    pixels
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
        assert_eq!(pixel_at(&pixels, 15, 18), BODY);
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 400 && opaque < ICON_SIZE * ICON_SIZE);
    }

    #[test]
    fn icon_has_outline_eyes_and_blush() {
        let pixels = render_bgra();
        let count = |color: [u8; 4]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| **pixel == color)
                .count()
        };
        assert!(count(OUTLINE) > 100);
        assert!(count(EYE) >= 8);
        assert!(count(BLUSH) > 0);
        assert_eq!(pixel_at(&pixels, 11, 17), EYE);
        assert_eq!(pixel_at(&pixels, 20, 17), EYE);
    }
}
