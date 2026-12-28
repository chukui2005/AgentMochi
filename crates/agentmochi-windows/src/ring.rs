//! One pixel identity for the taskbar window and its Shell fallback.
//! Aliases, counters and other tooltip text never invalidate this key.
use crate::{Panel, RingStyle, icon};
use agentmochi_core::summary::{Cell, IndicatorStyle, Tone, URGENT_MARK};

pub(crate) mod strip;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Face {
    service: Option<Cell>,
    style: RingStyle,
    light: bool,
}

impl Face {
    pub fn from_panel(panel: &Panel, light: bool) -> Self {
        Self::at(panel, 0, light)
    }

    pub fn at(panel: &Panel, index: usize, light: bool) -> Self {
        let use_ring = panel.preferences.visible && panel.summary.visible;
        let service = panel
            .summary
            .cells
            .get(index)
            .filter(|_| use_ring)
            .map(|v| Cell {
                mark: v.mark.clone(),
                percent: v.percent.filter(|_| v.tone != Tone::Gray),
                tone: v.tone,
                text: String::new(),
            });
        let style = match &service {
            Some(cell) if cell.tone != Tone::Gray => panel
                .indicators
                .get(index)
                .map_or(RingStyle::Standard, |item| item.ring_style),
            _ => RingStyle::Standard,
        };
        Self {
            service,
            style,
            light,
        }
    }

    pub fn is_provider(&self) -> bool {
        self.service.is_some()
    }

    pub fn pixels(&self, side: usize, hovered: bool) -> Vec<u8> {
        icon::styled_for_hover(self.service.as_ref(), side, self.light, self.style, hovered)
    }
}

/// Text belongs to the embedded entry only. The notification icon stays
/// square, and its pixel cache must not depend on a changing amount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Readout {
    label: String,
    progress: Option<u8>,
    pub width_dip: i32,
}

impl Readout {
    pub fn from_panel(panel: &Panel) -> Option<Self> {
        Self::at(panel, 0)
    }

    pub fn at(panel: &Panel, index: usize) -> Option<Self> {
        let style = panel.preferences.indicator_style;
        if style == IndicatorStyle::Ring || !panel.preferences.visible || !panel.summary.visible {
            return None;
        }
        let cell = panel.summary.cells.get(index)?;
        let item = panel.indicators.get(index);
        let current = cell.tone != Tone::Gray;
        let ratio = cell.percent.filter(|p| current && *p <= 100);
        let amount = item
            .and_then(|i| i.amount.as_deref())
            .filter(|_| current && ratio.is_none());
        // Never put an account alias, a status message or stale cell text here.
        let text = cell.text.trim_start_matches(URGENT_MARK);
        let label = match ratio {
            Some(1) if text == "<1%" => "<1%".into(),
            Some(p) => format!("{p}%"),
            None if current && text == "∞" => "∞".into(),
            None => amount.unwrap_or("—").to_owned(),
        };
        Some(Self {
            label,
            progress: ratio.filter(|_| style == IndicatorStyle::Progress),
            width_dip: if amount.is_some()
                || item.is_some_and(|i| i.ring_style == RingStyle::Balance)
            {
                88
            } else {
                64
            },
        })
    }
}

impl Face {
    /// A failed or overlong DirectWrite layout falls back to a complete ring,
    /// never a clipped amount. Output is premultiplied BGRA for the layered HWND.
    pub fn indicator_pixels(
        &self,
        readout: Option<&Readout>,
        width: usize,
        height: usize,
        hovered: bool,
    ) -> Vec<u8> {
        if width == height {
            return self.pixels(height, hovered);
        }
        debug_assert!(width > height);
        if let (Some(readout), Some(cell)) = (readout, self.service.as_ref())
            && let Some(pixels) = readout.paint(cell, self.light, width, height, hovered)
        {
            return pixels;
        }
        let mut pixels = vec![0; width * height * 4];
        let start = (width - height) / 2 * 4;
        for (row, ring) in pixels
            .chunks_exact_mut(width * 4)
            .zip(self.pixels(height, hovered).chunks_exact(height * 4))
        {
            row[start..start + ring.len()].copy_from_slice(ring);
        }
        pixels
    }
}

impl Readout {
    fn paint(
        &self,
        cell: &Cell,
        light: bool,
        w: usize,
        h: usize,
        hovered: bool,
    ) -> Option<Vec<u8>> {
        let scale = h as f32 / 24.;
        let width = w as f32 / scale;
        let ink = icon::hover_ink(icon::foreground(light), light, hovered);
        let status = icon::hover_ink(icon::status_ink(cell.tone, light), light, hovered);
        let provider = icon::provider_ink(&cell.mark, light);
        let mut fits = false;
        let pixels = crate::native::paint(w as u32, h as u32, scale, |canvas| {
            let available = width - 28.;
            let size = if canvas.width(&self.label, 14., true)? <= available {
                14.
            } else if canvas.width(&self.label, 12., true)? <= available {
                12.
            } else {
                return Ok(());
            };
            fits = true;
            let center = if self.progress.is_some() { 9.5 } else { 12. };
            let logo = [3., center - 9., 18., 18.];
            if let Some(mask) = icon::logo(&cell.mark) {
                canvas.colored_mark(logo, mask, provider)?;
            } else {
                canvas.text(logo, &cell.mark, 11., provider, 0, true)?;
            }
            canvas.text(
                [25., 0., available + 2., center * 2.],
                &self.label,
                size,
                if self.progress.is_some() { ink } else { status },
                -1,
                true,
            )?;
            if let Some(pct) = self.progress {
                let length = width - 6.;
                canvas.tint([3., 21., length, 2.5], 1.25, ink, 0.20);
                if pct > 0 {
                    let fill = length * f32::from(pct) / 100.;
                    canvas.fill([3., 21., fill, 2.5], 1.25_f32.min(fill / 2.), status);
                }
            }
            Ok(())
        })
        .ok()?;
        fits.then_some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_replaces_the_entire_brand_and_stays_on_error() {
        let mut panel = Panel::default();
        panel.summary.visible = true;
        let brand = Face::from_panel(&panel, true);
        panel.indicators.push(crate::Indicator {
            account_id: 3,
            ..Default::default()
        });
        panel.summary.cells.push(Cell {
            mark: "CL".into(),
            text: "75%".into(),
            tone: Tone::Green,
            percent: Some(75),
        });
        panel.indicators[0].ring_style = RingStyle::Split([(75, Tone::Green), (42, Tone::Green)]);
        let claude = Face::from_panel(&panel, true);
        assert_ne!(brand, claude);
        for side in [16, 24, 30, 32, 36, 48] {
            assert_eq!(
                claude.pixels(side, false),
                icon::styled(
                    panel.summary.cells.first(),
                    side,
                    true,
                    panel.indicators[0].ring_style
                )
            );
        }
        panel.indicators[0].account_id = 4;
        panel.summary.cells[0].text = "Updated".into();
        assert_eq!(claude, Face::from_panel(&panel, true));
        panel.summary.cells[0].tone = Tone::Gray;
        let stale = Face::from_panel(&panel, true);
        assert!(stale.is_provider());
        assert_eq!(stale.style, RingStyle::Standard);
        assert_eq!(stale.service.as_ref().unwrap().percent, None);
        panel.summary.cells[0].mark = "DS".into();
        let whale = Face::from_panel(&panel, true);
        assert_ne!(stale.pixels(36, false), whale.pixels(36, false));
        assert_ne!(whale, Face::from_panel(&panel, false));
        panel.preferences.visible = false;
        assert_eq!(brand, Face::from_panel(&panel, true));
        panel.preferences.visible = true;
        panel.preferences.mode = agentmochi_core::summary::SummaryMode::Smart;
        assert_eq!(whale, Face::from_panel(&panel, true));
    }

    fn sample(style: IndicatorStyle) -> Panel {
        let mut p = Panel::default();
        p.summary.visible = true;
        p.preferences.indicator_style = style;
        p.indicators.push(Default::default());
        p.summary.cells.push(Cell {
            mark: "CL".into(),
            text: "64%".into(),
            percent: Some(64),
            tone: Tone::Green,
        });
        p
    }

    #[test]
    fn current_only_and_no_invented_balance_progress() {
        let mut p = sample(IndicatorStyle::Progress);
        p.summary.cells[0].text = "!<1%".into();
        p.summary.cells[0].percent = Some(1);
        assert_eq!(Readout::from_panel(&p).unwrap().label, "<1%");
        p.summary.cells[0].tone = Tone::Gray;
        p.indicators[0].amount = Some("¥23.45".into());
        let unknown = Readout::from_panel(&p).unwrap();
        assert_eq!(unknown.label, "—");
        assert_eq!(unknown.progress, None);
        p.summary.cells[0].tone = Tone::Green;
        p.summary.cells[0].percent = None;
        p.indicators[0].ring_style = RingStyle::Balance;
        let balance = Readout::from_panel(&p).unwrap();
        assert_eq!(balance.label, "¥23.45");
        assert_eq!(balance.progress, None);
        p.indicators[0].amount = None;
        p.summary.cells[0].text = "private alias".into();
        assert_eq!(Readout::from_panel(&p).unwrap().label, "—");
        p.preferences.indicator_style = IndicatorStyle::Ring;
        assert!(Readout::from_panel(&p).is_none());
        p.preferences.indicator_style = IndicatorStyle::Inline;
        p.summary.cells.clear();
        assert!(Readout::from_panel(&p).is_none());
    }

    #[test]
    fn progress_ink_tracks_remaining_quota_and_respects_dpi() {
        let mut p = sample(IndicatorStyle::Progress);
        for light in [true, false] {
            for dpi in [96, 120, 144, 192] {
                let h = crate::overlay::scale(24, dpi) as usize;
                let w = crate::overlay::scale(64, dpi) as usize;
                let mut last = None;
                for percent in [0, 1, 64, 100] {
                    p.summary.cells[0].percent = Some(percent);
                    let face = Face::from_panel(&p, light);
                    let readout = Readout::from_panel(&p).unwrap();
                    let pixels = face.indicator_pixels(Some(&readout), w, h, false);
                    assert_eq!(pixels.len(), w * h * 4);
                    let line = &pixels[(22 * h / 24) * w * 4..][..w * 4];
                    let ink: u32 = line
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|px| u32::from(px[3]))
                        .sum();
                    assert!(
                        ink > 0 && last.is_none_or(|prev| prev < ink),
                        "{dpi} {percent} {ink}"
                    );
                    last = Some(ink);
                    assert_eq!(
                        face.indicator_pixels(Some(&readout), h, h, false),
                        face.pixels(h, false)
                    );
                }
                p.preferences.indicator_style = IndicatorStyle::Inline;
                let face = Face::from_panel(&p, light);
                let text = Readout::from_panel(&p).unwrap();
                let row = face.indicator_pixels(Some(&text), w, h, false);
                assert!(
                    row.chunks_exact(w * 4)
                        .any(|line| line[..w].iter().any(|b| *b > 0)
                            && line[2 * w..].iter().any(|b| *b > 0))
                );
                assert!(row[(h - 1) * w * 4..].iter().all(|v| *v == 0));
                p.preferences.indicator_style = IndicatorStyle::Progress;
            }
        }
    }
}
