//! Text alerts use the same short-lived layered window as animations.
//! Paint once per presentation (or monitor change), never on each tick.
use crate::{UiEvent, glass, icon, native, overlay::scale};
use agentmochi_core::{
    alerts::EventKind,
    model::Provider,
    settings::{Language, localized},
    summary::provider_mark,
};
use agentmochi_ui::palette;
use windows_sys::Win32::Foundation::HWND;

const WIDTH: i32 = 352;
const HEIGHT: i32 = 96;

pub(super) struct Card {
    pub language: Language,
    pub more: usize,
}

pub(super) fn size(dpi: u32) -> (i32, i32) {
    (scale(WIDTH, dpi), scale(HEIGHT, dpi))
}

impl Card {
    pub fn present(&self, hwnd: HWND, alert: Option<&UiEvent>, dpi: u32) -> bool {
        let (w, h) = size(dpi);
        self.pixels(alert, dpi)
            .is_some_and(|pixels| super::present_indicator(hwnd, None, w, h, &pixels))
    }

    fn pixels(&self, alert: Option<&UiEvent>, dpi: u32) -> Option<Vec<u8>> {
        let en = self.language.is_en();
        let (w, h) = size(dpi);
        let (provider, title, body) = if let Some(e) = alert {
            (e.provider, e.title.as_str(), e.body.as_str())
        } else if en {
            (
                Provider::Codex,
                "Codex · Preview",
                "5-hour quota remaining 15%",
            )
        } else {
            (Provider::Codex, "Codex · 预览", "5 小时额度剩余 15%")
        };
        let (zh, english) = match alert.map(|e| e.kind) {
            None | Some(EventKind::Sleepy) => ("用量预警", "Low quota"),
            Some(EventKind::Wilted) => ("额度告急", "Critical"),
            Some(EventKind::Panic) => ("预计耗尽", "Running low"),
            Some(EventKind::Recovered) => ("已恢复", "Recovered"),
            Some(EventKind::Error) => ("查询失败", "Refresh failed"),
        };
        let mut state = localized(self.language, zh, english);
        if self.more > 0 {
            state.push_str(&format!("  +{}", self.more));
        }
        let mut pixels = native::paint(w as u32, h as u32, dpi as f32 / 96., |c| {
            c.fill([0., 0., WIDTH as f32, HEIGHT as f32], 0., palette::CARD);
            let mark = provider_mark(provider);
            if let Some(mask) = icon::logo(mark) {
                c.mark([22., 21., 20., 20.], mask)?;
            } else {
                c.text([18., 19., 28., 24.], mark, 12., palette::TEXT, 0, true)?;
            }
            let status_width = c.width(&state, 13., false)?.ceil() + 2.;
            let status_x = WIDTH as f32 - 22. - status_width;
            c.text(
                [50., 18., status_x - 58., 26.],
                title,
                15.,
                palette::TEXT,
                -1,
                true,
            )?;
            c.text(
                [status_x, 18., status_width, 26.],
                &state,
                13.,
                palette::SECONDARY,
                1,
                false,
            )?;
            c.text(
                [22., 48., WIDTH as f32 - 44., 26.],
                body,
                15.,
                palette::TEXT,
                -1,
                false,
            )
        })
        .ok()?;
        let contrast = glass::contrast();
        if contrast {
            glass::high_contrast(&mut pixels);
        }
        glass::finish_popup(&mut pixels, w, h, scale(6, dpi), scale(8, dpi), contrast);
        Some(pixels)
    }
}

#[cfg(test)]
#[test]
fn alert_sample_at_desktop_scales() {
    for (language, name) in [(Language::ZhCn, "zh"), (Language::EnUs, "en")] {
        for dpi in [96, 120, 144, 192] {
            let (w, h) = size(dpi);
            let card = Card {
                language,
                more: if language.is_en() { 2 } else { 0 },
            };
            let pixels = card.pixels(None, dpi).unwrap();
            assert_eq!(pixels.len(), (w * h * 4) as usize);
            assert_eq!(pixels[3], 0);
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] == 255 && p[0] < 100)
            );
            crate::save_frame(
                &format!("notice-{name}-{dpi}"),
                w as u32,
                h as u32,
                png::ColorType::Rgba,
                || {
                    pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|&[b, g, r, a]| {
                            let unpremultiply =
                                |v| (u16::from(v) * 255 / u16::from(a.max(1))).min(255) as u8;
                            [unpremultiply(r), unpremultiply(g), unpremultiply(b), a]
                        })
                        .collect()
                },
            );
        }
    }
}
