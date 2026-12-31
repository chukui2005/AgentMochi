use super::*;
use crate::{Indicator, RingStyle};
use agentmochi_core::summary::{Cell, IndicatorStyle, Tone};

fn sample(mode: ProviderMode, style: IndicatorStyle) -> Panel {
    let mut p = Panel::default();
    p.summary.visible = true;
    p.preferences.indicator_style = style;
    p.preferences.provider_layout.mode = mode;
    for (account, mark, percent) in [(7, "CX", Some(42)), (12, "DS", None)] {
        p.summary.cells.push(Cell {
            mark: mark.into(),
            text: String::new(),
            percent,
            tone: Tone::Green,
        });
        p.indicators.push(Indicator {
            account_id: account,
            ring_style: if percent.is_some() {
                RingStyle::Split([(75, Tone::Green), (42, Tone::Green)])
            } else {
                RingStyle::Balance
            },
            amount: percent.is_none().then(|| "¥12.30".to_owned()),
        });
    }
    p
}

#[test]
fn rotation_tracks_time_not_updates_and_holds_while_reading() {
    let mut p = sample(ProviderMode::Rotate, IndicatorStyle::Inline);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut clock = Rotation::default();
    assert_eq!(clock.page(&p, false, start), 0);
    p.summary.cells[0].percent = Some(2);
    p.indicators[0].account_id = 99;
    assert_eq!(clock.page(&p, false, at(9999)), 0);
    assert_eq!(clock.page(&p, false, at(10000)), 1);
    assert_eq!(clock.page(&p, false, at(20123)), 0);
    assert_eq!(clock.page(&p, false, at(30000)), 1);
    assert_eq!(clock.page(&p, true, at(39999)), 1);
    assert_eq!(clock.page(&p, true, at(51000)), 1);
    assert_eq!(clock.page(&p, false, at(52000)), 1);
    assert_eq!(clock.page(&p, false, at(61999)), 1);
    assert_eq!(clock.page(&p, false, at(62000)), 0);
    assert_eq!(clock.page(&p, false, at(92000)), 1);
    p.indicators.pop();
    p.summary.cells.pop();
    assert_eq!(clock.page(&p, false, at(93000)), 0);
    assert_eq!(clock.page(&p, false, at(199999)), 0);
}

#[test]
fn identical_service_marks_keep_distinct_hits_and_rotate_when_space_runs_out() {
    let mut panel = sample(ProviderMode::Parallel, IndicatorStyle::Ring);
    panel.summary.cells[1].mark = "CX".into();
    let frame = Strip::new(&panel, 0).frame(&panel, true, 96, (52, 24), None);
    assert_eq!(frame.hit(12).unwrap().account, Some(7));
    assert_eq!(frame.hit(40).unwrap().account, Some(12));
    let mut rotation = Rotation::default();
    let start = Instant::now();
    for (t, id) in [(start, 7), (start + STEP, 12)] {
        let page = rotation.page(&panel, false, t);
        let frame = Strip::new(&panel, page).frame(&panel, true, 96, (24, 24), None);
        assert_eq!(frame.hit(12).unwrap().account, Some(id));
    }
}

#[test]
fn rotation_reserves_the_larger_readout_and_shell_uses_the_same_identity() {
    let p = sample(ProviderMode::Rotate, IndicatorStyle::Progress);
    for index in 0..2 {
        let strip = Strip::new(&p, index);
        assert_eq!(
            strip.widths,
            Widths {
                preferred: 88,
                compact: 24
            }
        );
        let frame = strip.frame(&p, true, 144, (132, 36), None);
        assert_eq!(frame.hit(4).unwrap().account, p.account_at(index));
        assert_eq!(frame.hit(131).unwrap().index, index);
        assert_eq!(frame.items[0].face, Face::at(&p, index, true));
        assert_eq!(
            frame.items[0].readout.as_ref().unwrap().progress,
            if index == 0 { Some(42) } else { None }
        );
        assert_eq!(frame.pixels().len(), 132 * 36 * 4);
    }
}

#[test]
fn fitting_keeps_both_providers_then_uses_rotating_ring_without_changing_preferences() {
    for style in [
        IndicatorStyle::Ring,
        IndicatorStyle::Inline,
        IndicatorStyle::Progress,
    ] {
        let p = sample(ProviderMode::Parallel, style);
        let widths = Strip::new(&p, 0).widths;
        let preferred = if style == IndicatorStyle::Ring {
            52
        } else {
            156
        };
        assert_eq!(
            widths,
            Widths {
                preferred,
                compact: 52
            }
        );
        for dpi in 72..=480 {
            let side = scale(24, dpi);
            let full = scale(preferred, dpi);
            let compact = scale(52, dpi);
            assert_eq!(widths.fit(dpi, side - 1), None);
            assert_eq!(widths.fit(dpi, compact - 1), Some(side));
            assert_eq!(widths.fit(dpi, compact), Some(compact));
            assert_eq!(widths.fit(dpi, full), Some(full));
            for w in [full, compact, side, full] {
                let frame = Strip::new(&p, 1).frame(&p, true, dpi, (w, side), Some(w - 1));
                assert_eq!(frame.hit(w - 1).unwrap().account, Some(12));
                assert!(frame.items.last().unwrap().hovered);
                assert_eq!(frame.items.len(), if w == side { 1 } else { 2 });
                for item in &frame.items {
                    assert!(item.hit.right - item.hit.left >= side);
                    assert!((0..=w).contains(&item.hit.left));
                    assert!(item.hit.right <= w);
                    assert_eq!(
                        item.readout.is_some(),
                        w == full && style != IndicatorStyle::Ring
                    );
                }
                if w > side {
                    assert_eq!(frame.hit(side / 2).unwrap().account, Some(7));
                    assert!(!frame.items[0].hovered);
                    assert!(frame.hit(frame.items[0].hit.right).is_none());
                }
                if matches!(dpi, 96 | 120 | 144 | 192) {
                    let pixels = frame.pixels();
                    assert_eq!(pixels.len(), (w * side * 4) as usize);
                    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 120));
                    for x in 0..w {
                        assert_eq!(pixels[x as usize * 4 + 3] != 0, frame.hit(x).is_some());
                    }
                }
            }
        }
        assert_eq!(p.preferences.indicator_style, style);
    }
}
