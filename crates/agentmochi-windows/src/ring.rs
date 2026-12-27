//! One pixel identity for the taskbar window and its Shell fallback.
//! Aliases, counters and other tooltip text never invalidate this key.
use crate::{Panel, RingStyle, icon};
use agentmochi_core::summary::{Cell, SummaryMode, Tone};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Face {
    service: Option<Cell>,
    style: RingStyle,
    light: bool,
}

impl Face {
    pub fn from_panel(panel: &Panel, light: bool) -> Self {
        let use_ring = panel.preferences.mode == SummaryMode::Ball
            && panel.preferences.visible
            && panel.summary.visible;
        let service = panel
            .summary
            .cells
            .first()
            .filter(|_| use_ring)
            .map(|v| Cell {
                mark: v.mark.clone(),
                percent: v.percent.filter(|_| v.tone != Tone::Gray),
                tone: v.tone,
                text: String::new(),
            });
        let style = match &service {
            Some(cell) if cell.tone != Tone::Gray => panel.ring_style,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_replaces_the_entire_brand_and_stays_on_error() {
        let mut panel = Panel::default();
        panel.preferences.mode = SummaryMode::Ball;
        panel.summary.visible = true;
        let brand = Face::from_panel(&panel, true);
        panel.ball_account = Some(3);
        panel.summary.cells.push(Cell {
            mark: "CL".into(),
            text: "75%".into(),
            tone: Tone::Green,
            percent: Some(75),
        });
        panel.ring_style = RingStyle::Split([(75, Tone::Green), (42, Tone::Green)]);
        let claude = Face::from_panel(&panel, true);
        assert_ne!(brand, claude);
        for side in [16, 24, 30, 32, 36, 48] {
            assert_eq!(
                claude.pixels(side, false),
                icon::styled(panel.summary.cells.first(), side, true, panel.ring_style)
            );
        }
        panel.ball_account = Some(4);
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
        panel.preferences.mode = SummaryMode::Smart;
        assert_eq!(brand, Face::from_panel(&panel, true));
    }
}
