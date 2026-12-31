use super::*;
use crate::surface::Surface;

const AT: i64 = 1_790_000_000;

#[derive(Default)]
struct Trace(Vec<(Bounds, String)>);
impl Trace {
    fn bounds(&self, text: &str) -> Bounds {
        self.0
            .iter()
            .find(|(_, s)| s == text)
            .unwrap_or_else(|| panic!("missing label {text}"))
            .0
    }
}
impl Paint for Trace {
    fn tint(&mut self, _: Bounds, _: f32, _: u32, _: f32) {}
    fn line(&mut self, _: Point, _: Point, _: f32, _: u32) {}
    fn text(&mut self, b: Bounds, label: &str, _: f32, _: u32, _: i8, _: bool) {
        assert!(
            b[2] > 0. && b[3] > 0.,
            "non-positive text bounds {b:?} for {label}"
        );
        self.0.push((b, label.to_owned()));
    }
    fn width(&mut self, label: &str, size: f32, _: bool) -> f32 {
        label
            .chars()
            .map(|v| if v.is_ascii() { size * 0.55 } else { size })
            .sum()
    }
    fn mark(&mut self, _: Bounds, _: &'static str) {}
    fn area(&mut self, _: &[Point], _: f32, _: f32) {}
}
fn frame(view: &mut View, board: &Board) -> (Action, Trace) {
    let action = view.update(Some(board));
    let mut trace = Trace::default();
    view.draw(&mut trace, Some(board), AT, false);
    for (i, &(bounds, hit)) in view.controls.iter().enumerate() {
        let [x, y, w, h] = bounds;
        assert!(
            x >= 0. && y >= 0. && x + w <= 440. && y + h <= board.height(),
            "{hit:?} bounds {bounds:?}"
        );
        for &([a, b, u, v], other) in &view.controls[..i] {
            assert!(
                x >= a + u || y >= b + v || x + w <= a || y + h <= b,
                "{hit:?} overlaps {other:?}"
            );
            assert_ne!(hit, other, "ambiguous focus");
        }
    }
    (action, trace)
}
fn click(v: &mut View, p: Point) {
    v.mouse(true, p);
    v.mouse(false, p);
}
fn quotas(n: usize) -> Board {
    let series = (0..n)
        .map(|i| Series {
            key: i.to_string(),
            label: format!("{} h", i + 1),
            unit: "%".into(),
            value: Some("50".into()),
            reset: Some(AT + (n - i) as i64 * 300),
            points: vec![(AT - 2000, 90.), (AT - 1940, 82.), (AT, 50.)],
            ..Default::default()
        })
        .collect();
    Board {
        update_ready: false,
        entries: vec![Entry {
            id: 42,
            alias: "Work".into(),
            provider: "Codex",
            mark: "CX",
            series,
            ..Default::default()
        }],
    }
}

fn timed_quotas(n: usize) -> Board {
    let mut b = quotas(n);
    let e = &mut b.entries[0];
    e.updated = Some(AT);
    let q = &mut e.series[0];
    q.key = "quota/short".into();
    q.label = "5 h".into();
    q.reset = Some(AT + 5000);
    q.recent = vec![crate::RecentUsage {
        points_per_hour: "60.5".into(),
        valid_through: AT + 300,
        exhaustion: Some(AT + 61),
    }];
    b
}

#[test]
fn rate_and_eta_yield_to_inspection_switches_and_renewal() {
    for (en, rate, eta, renewal) in [
        (
            true,
            "60.5 pp/h",
            "At this rate, about 2m left",
            "Renewal in 2 d",
        ),
        (
            false,
            "每小时消耗 60.5 个百分点",
            "按近期速度，约可用 2 分钟",
            "订阅将在 2 天后续费",
        ),
    ] {
        let mut b = timed_quotas(2);
        let mut v = View::new(None, en);
        let (_, live) = frame(&mut v, &b);
        let [x, _, w, _] = live.bounds(rate);
        let [a, _, width, _] = live.bounds(&b.entries[0].series[0].trend_title(en));
        let (button, _) = v
            .controls
            .iter()
            .find(|(_, hit)| matches!(hit, Hit::Cycle(..)))
            .unwrap();
        assert!(a + width + 10. <= x && x + w + 12. <= button[0]);
        assert_eq!(live.bounds(eta)[1], 473.);
        assert_eq!(v.next_reading_change(), Some(AT + 1));
        let check_hidden = |t: Trace| assert!(!t.0.iter().any(|(_, l)| l == rate || l == eta));
        v.move_pointer([100., 355.]);
        check_hidden(frame(&mut v, &b).1);
        assert_eq!(v.next_reading_change(), None);
        v.leave();
        for _ in 0..v.controls.len() {
            v.key(Key::Tab, false);
            if v.focus == Some(Hit::Plot) {
                break;
            }
        }
        assert_eq!(v.focus, Some(Hit::Plot));
        v.key(Key::Home, false);
        check_hidden(frame(&mut v, &b).1);
        v.key(Key::Tab, false);
        assert_eq!(frame(&mut v, &b).1.bounds(rate), live.bounds(rate));
        click(&mut v, [369., 285.]);
        check_hidden(frame(&mut v, &b).1);
        assert_eq!(v.next_reading_change(), None);
        click(&mut v, [369., 285.]);
        b.entries[0].renewal_days = Some(2);
        let (_, renewing) = frame(&mut v, &b);
        assert!(renewing.0.iter().all(|(_, l)| l != eta));
        assert_eq!(renewing.bounds(renewal)[1], 473.);
        assert_eq!(v.next_reading_change(), Some(AT + 301));
    }
}

#[test]
fn hovering_an_empty_plot_does_not_hide_the_period_note() {
    let mut b = timed_quotas(1);
    let s = &mut b.entries[0].series[0];
    s.recent.clear();
    s.points.truncate(1);
    let mut v = View::new(None, true);
    let note = |t: Trace| t.0.into_iter().find(|(_, l)| l.contains("pace")).unwrap();
    let before = note(frame(&mut v, &b).1);
    v.move_pointer([100., 355.]);
    assert_eq!(note(frame(&mut v, &b).1), before);
}

#[test]
fn a_rolling_rate_replaces_the_old_one_without_waiting_for_a_reload() {
    let mut b = timed_quotas(1);
    b.entries[0].series[0].recent.push(crate::RecentUsage {
        points_per_hour: "9".into(),
        valid_through: AT + 310,
        exhaustion: Some(AT + 420),
    });
    let mut v = View::new(None, true);
    v.update(Some(&b));
    for (time, rate, until) in [(300, "60.5 pp/h", 301), (301, "9 pp/h", 311)] {
        let mut t = Trace::default();
        v.draw(&mut t, Some(&b), AT + time, false);
        assert!(t.0.iter().any(|(_, s)| s == rate));
        assert_eq!(v.next_reading_change(), Some(AT + until));
    }
}

#[test]
fn cached_repaint_expires_the_eta_and_rate_without_a_new_snapshot() {
    let b = timed_quotas(1);
    let mut v = View::new(None, true);
    v.update(Some(&b));
    for (elapsed, deadline) in [
        (1, Some(61)),
        (60, Some(61)),
        (61, Some(301)),
        (300, Some(301)),
        (301, None),
        (5000, None),
    ] {
        let mut t = Trace::default();
        v.draw(&mut t, Some(&b), AT + elapsed, false);
        assert_eq!(
            t.0.iter().any(|(_, l)| l == "At this rate, about 1m left"),
            elapsed < 61
        );
        assert_eq!(t.0.iter().any(|(_, l)| l.contains("pp/h")), elapsed <= 300);
        assert!(t.0.iter().all(|(_, l)| !l.contains("0m left")));
        assert_eq!(v.next_reading_change(), deadline.map(|x| AT + x));
    }
}

#[test]
fn very_long_window_names_keep_their_width_and_button() {
    let mut b = timed_quotas(2);
    b.entries[0].series[0].label = "Long provider window name".repeat(3);
    let mut v = View::new(None, true);
    let (_, labels) = frame(&mut v, &b);
    assert!(!labels.0.iter().any(|(_, l)| l.contains("pp/h")));
    assert_eq!(
        labels.bounds(&b.entries[0].series[0].trend_title(true))[2],
        297.
    );
    assert_eq!(labels.bounds("1 / 2")[0], 336.);
}

#[test]
fn compact_software_actions_follow_visible_focus() {
    for en in [true, false] {
        for data in [Board::default(), quotas(0)] {
            let expected = prompt(data.entries.first(), en).action;
            let h = data.height() as usize;
            let mut v = View::new(None, en);
            let mut s = Surface::default();
            let mut draw = |v: &mut View| {
                let action = v.update(Some(&data));
                v.software(&mut s, Some(&data), AT, [440, h], 1., |_| None);
                action
            };
            draw(&mut v);
            for _ in 0..3 {
                v.key(Key::Tab, false);
                draw(&mut v);
            }
            v.key(Key::Enter, false);
            assert_eq!(draw(&mut v), expected);
            assert_eq!(draw(&mut v), Action::None);
        }
    }
}

#[test]
fn verified_update_dot_keeps_settings_click_target_in_both_languages() {
    for en in [false, true] {
        let mut data = Board::default();
        let mut view = View::new(None, en);
        let mut surface = Surface::default();
        let size = [440, data.height() as usize];
        view.software(&mut surface, Some(&data), AT, size, 1., |_| None);
        let previous = surface.pixels.clone();
        data.update_ready = true;
        view.software(&mut surface, Some(&data), AT, size, 1., |_| None);
        let x = if en { 330 } else { 350 };
        assert_ne!(previous[18 * 440 + x], surface.pixels[18 * 440 + x]);
        frame(&mut view, &data);
        click(&mut view, [x as f32, 18.]);
        assert_eq!(frame(&mut view, &data).0, Action::Settings);
    }
}

#[test]
fn software_dashboard_keyboard_opens_settings() {
    let data = Board::default();
    let mut v = View::new(None, false);
    frame(&mut v, &data);
    for shift in [false, false, true] {
        v.key(Key::Tab, shift);
        frame(&mut v, &data);
    }
    v.key(Key::Enter, false);
    assert_eq!(frame(&mut v, &data).0, Action::Settings);
}

#[test]
fn compact_hover_only_repaints_on_control_changes() {
    let mut v = View::new(None, false);
    frame(&mut v, &Board::default());
    assert!(!v.move_pointer([10., 110.]));
    assert!(v.move_pointer([60., 170.]));
    assert!(!v.move_pointer([80., 170.]));
    assert!(v.move_pointer([180., 170.]));
    assert!(!v.move_pointer([182., 170.]));
    assert!(!v.move_pointer([140., 351.])); // no plot on an empty board
    assert_eq!(v.controls.len(), 3);
    let board = quotas(2);
    frame(&mut v, &board);
    v.leave();
    assert!(v.move_pointer([140., 351.]));
    assert!(!v.move_pointer([150., 351.]));
    assert!(v.move_pointer([350., 351.]));
    assert!(v.move_pointer([350., 423.]));
    assert!(!v.move_pointer([370., 423.]));
}

#[test]
fn leaving_inspection_restores_every_label_bound_and_control() {
    let b = quotas(2);
    for english in [true, false] {
        let mut v = View::new(Some(42), english);
        let labels = frame(&mut v, &b).1.0;
        let controls = v.controls.clone();
        for p in [[180., 360.], [320., 330.], [390., 340.]] {
            assert!(v.move_pointer(p));
            assert_ne!(frame(&mut v, &b).1.0, labels);
            v.leave();
            assert_eq!(frame(&mut v, &b).1.0, labels);
            assert_eq!(v.controls, controls);
            assert_eq!(v.account, Some(42));
            assert_eq!(v.metric, 0);
        }
    }
}

#[test]
fn stable_hit_boxes_and_no_invisible_click_target() {
    let mut v = View::new(None, false);
    let b = quotas(3);
    frame(&mut v, &b);
    let before = v.controls.clone();
    assert!(v.move_pointer([330., 226.]));
    frame(&mut v, &b);
    assert_eq!(v.controls, before);
    for pos in [
        [57., 286.],
        [332., 286.],
        [411., 286.],
        [320., 470.],
        [185., 490.],
    ] {
        click(&mut v, pos);
        assert_eq!(frame(&mut v, &b).0, Action::None);
        assert_eq!(v.metric, 0);
    }
    v.mouse(true, [52., 223.]);
    v.mouse(false, [52., 177.]);
    frame(&mut v, &b);
    assert_eq!(v.metric, 0);
    click(&mut v, [370., 286.]);
    frame(&mut v, &b);
    assert_eq!(v.metric, 1);
    click(&mut v, [370., 286.]);
    frame(&mut v, &b);
    assert_eq!(v.metric, 2);
    click(&mut v, [370., 286.]);
    frame(&mut v, &b);
    assert_eq!(v.metric, 0);
    click(&mut v, [360., 490.]);
    assert_eq!(frame(&mut v, &b).0, Action::Details(42));
}

#[test]
fn keyboard_plot_and_pointer_inspect_the_same_raw_values() {
    let b = quotas(2);
    let mut v = View::new(None, false);
    let heading = frame(&mut v, &b).1.bounds("1 小时剩余趋势");
    for _ in 0..v.controls.len() {
        v.key(Key::Tab, false);
        if v.focus == Some(Hit::Plot) {
            break;
        }
    }
    assert_eq!(v.focus, Some(Hit::Plot));
    for (key, index) in [
        (Key::Home, 0),
        (Key::ArrowRight, 1),
        (Key::End, 2),
        (Key::ArrowLeft, 1),
    ] {
        v.key(key, false);
        let (_, t) = frame(&mut v, &b);
        let (stamp, value) = b.entries[0].series[0].points[index];
        assert_eq!(t.bounds("1 小时剩余趋势"), heading);
        assert_eq!(t.bounds(&time(stamp))[1], 419.);
        assert!(
            t.0.iter()
                .any(|(b, label)| b[1] == 419. && *label == format!("{value}%"))
        );
    }
    let (_, keyboard) = frame(&mut v, &b);
    v.key(Key::Tab, false);
    v.move_pointer([118., 367.]);
    let (_, mouse) = frame(&mut v, &b);
    assert_eq!(keyboard.0, mouse.0);
    v.leave();
    let (_, normal) = frame(&mut v, &b);
    assert!(normal.0.iter().any(|(_, s)| s == "1 小时剩余趋势"));
}

#[test]
fn reset_column_survives_different_period_lengths_and_subminute_inspection() {
    for en in [true, false] {
        let mut b = quotas(2);
        b.entries[0].series[0].reset = Some(AT + 42);
        b.entries[0].series[1].label = "10 h".into();
        let mut v = View::new(None, en);
        let rows = frame(&mut v, &b).1;
        let first = reset_after(42, en);
        assert_eq!(
            rows.bounds(&first)[0],
            rows.bounds(&reset_after(300, en))[0]
        );
        click(&mut v, [245., 24.]);
        let timeline = frame(&mut v, &b).1;
        assert_eq!(timeline.bounds(&first)[1], 95.);
    }
}

#[test]
fn precision_and_long_labels_do_not_cover_reset_or_value() {
    for en in [true, false] {
        for count in [1, 2] {
            let mut b = quotas(count);
            let s = &mut b.entries[0].series[0];
            s.label = "Window with a particularly long name".into();
            s.value = Some("12.3456789012345678901234567".into());
            s.reset = Some(AT + 12345);
            let title = s.title(en);
            let mut v = View::new(None, en);
            let labels = frame(&mut v, &b).1;
            let [a, b, w, h] = labels.bounds(&title);
            let [c, d, u, v] = labels.bounds(&reset_after(12345, en));
            let [x, y, _, _] = labels.bounds("12.3456789012345678901234567%");
            assert!(a + w <= c || b + h <= d);
            assert!(a + w <= x || b + h <= y);
            assert!(c + u <= x || d + v <= y);
        }
    }
}

#[test]
fn balances_keep_currency_when_a_reading_is_unavailable() {
    let mut b = quotas(0);
    for (unit, value) in [("CNY", Some("1.23".into())), ("USD", None)] {
        b.entries[0].series.push(Series {
            key: format!("Balance/{unit}"),
            label: "Balance".into(),
            unit: unit.into(),
            value,
            ..Default::default()
        });
    }
    let mut v = View::new(None, false);
    let labels = frame(&mut v, &b).1;
    let cny = labels.bounds("CNY");
    let usd = labels.bounds("USD");
    assert_eq!(cny[0], usd[0]);
    assert!(cny[1] < usd[1]);
    for (text, unit) in [("1.23", cny), ("—", usd)] {
        let [x, y, w, h] = labels.bounds(text);
        assert!(x + w < unit[0] && (y..y + h).contains(&unit[1]));
    }
}

#[test]
fn masked_balances_never_prompt_for_more_samples_or_draw_a_curve() {
    let mut b = quotas(0);
    b.entries[0].series.push(Series {
        key: "private".into(),
        label: "Private".into(),
        ..Default::default()
    });
    for en in [true, false] {
        let mut v = View::new(None, en);
        let rows = frame(&mut v, &b).1;
        assert!(v.points.is_empty());
        assert!(v.controls.iter().all(|(_, hit)| *hit != Hit::Plot));
        assert!(
            rows.0
                .iter()
                .any(|(_, s)| s == tr(en)("趋势已隐藏", "Trend hidden"))
        );
        assert!(
            rows.0
                .iter()
                .all(|(_, s)| !s.contains("sample") && !s.contains("记录"))
        );
    }
}

#[test]
fn relay_tabs_use_site_numbers_but_never_share_account_targets() {
    let mut b = quotas(1);
    for id in [42, 43] {
        b.entries.push(Entry {
            id: u64::MAX - id,
            provider: "Custom",
            mark: "CT",
            series: vec![Series {
                key: format!("relay/{id}"),
                label: "Relay".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
    }
    let mut v = View::new(None, true);
    let rows = frame(&mut v, &b).1;
    assert!(rows.0.iter().all(|(_, s)| !s.contains("184467440")));
    assert!(rows.0.iter().any(|(_, s)| s == "Custom #42"));
    click(&mut v, [330., 490.]);
    assert_eq!(frame(&mut v, &b).0, Action::Details(42));
    click(&mut v, [220., 75.]);
    let rows = frame(&mut v, &b).1;
    assert_eq!(v.account, Some(u64::MAX - 42));
    assert_eq!(rows.bounds("#42")[1], 102.);
    click(&mut v, [330., 490.]);
    assert_eq!(frame(&mut v, &b).0, Action::Relay(42));
}

#[test]
fn reset_pages_open_the_exact_account_and_metric() {
    let mut b = quotas(12);
    b.entries.push(Entry {
        id: 9,
        provider: "Codex",
        mark: "CX",
        alias: "Personal".into(),
        ..Default::default()
    });
    let mut v = View::new(Some(9), true);
    frame(&mut v, &b);
    click(&mut v, [245., 24.]);
    frame(&mut v, &b);
    for i in [1, 2] {
        click(&mut v, [399., 492.]);
        frame(&mut v, &b);
        assert_eq!(v.page, Some(i));
    }
    click(&mut v, [40., 490.]);
    frame(&mut v, &b);
    assert_eq!(v.page, Some(1));
    click(&mut v, [177., 215.]);
    frame(&mut v, &b);
    assert_eq!((v.page, v.account, v.metric), (None, Some(42), 6));
    b.entries[0].series.reverse();
    frame(&mut v, &b);
    assert_eq!(v.metric, 5);
    click(&mut v, [320., 74.]);
    frame(&mut v, &b);
    assert_eq!((v.account, v.metric), (Some(9), 0));
    click(&mut v, [105., 315.]);
    assert_eq!(frame(&mut v, &b).0, Action::Details(9));
}

#[test]
fn no_fake_curve_on_error_or_single_sample() {
    let mut v = View::new(None, false);
    for len in 0..=2 {
        let mut b = quotas(1);
        b.entries[0].series[0].points.truncate(len);
        b.entries[0].history_error = len == 2;
        let (_, t) = frame(&mut v, &b);
        assert!(!v.controls.iter().any(|(_, hit)| *hit == Hit::Plot));
        assert!(
            t.0.iter()
                .any(|(_, s)| s.contains(["历史记录", "一个读数", "无法读取历史记录"][len]))
        );
    }
}

#[test]
fn taskbar_retargets_the_open_dashboard_and_discards_old_actions() {
    let mut board = quotas(2);
    board.entries.push(Entry {
        id: 7,
        provider: "DeepSeek",
        mark: "DS",
        ..Default::default()
    });
    let mut v = View::new(Some(42), false);
    frame(&mut v, &board);
    v.pending = Some(Hit::Tab(42));
    v.page = Some(0);
    assert!(v.switch_from_taskbar(7));
    frame(&mut v, &board);
    assert_eq!((v.account, v.metric, v.page), (Some(7), 0, None));
    assert!(!v.first_preferences(Some(42), false));
    assert!(!v.switch_from_taskbar(7));
    assert!(v.switch_from_taskbar(42));
    frame(&mut v, &board);
    assert_eq!(v.account, Some(42));
}

#[test]
fn cold_start_adopts_language_and_account_without_discarding_input() {
    let mut board = quotas(2);
    board.entries.push(Entry {
        id: 7,
        provider: "DeepSeek",
        mark: "DS",
        ..Default::default()
    });
    for ready_first in [true, false] {
        let mut v = View::new(None, false);
        if !ready_first {
            frame(&mut v, &board);
        }
        assert!(v.first_preferences(Some(7), true));
        let (_, copy) = frame(&mut v, &board);
        assert_eq!(v.account, Some(7));
        assert!(copy.0.iter().any(|(_, s)| s == "Settings"));
        assert!(!v.first_preferences(Some(7), true));
    }
    let mut v = View::new(None, false);
    frame(&mut v, &board);
    click(&mut v, [174., 217.]);
    frame(&mut v, &board);
    assert_eq!(v.metric, 1);
    assert!(v.first_preferences(Some(7), true));
    frame(&mut v, &board);
    assert_eq!((v.account, v.metric, v.en), (Some(42), 1, true));
}

#[test]
fn switching_among_visible_tabs_keeps_their_hit_areas() {
    let mut b = quotas(1);
    for id in 43..=46 {
        b.entries.push(Entry {
            id,
            provider: "DeepSeek",
            mark: "DS",
            alias: format!("Test {id}"),
            ..Default::default()
        });
    }
    let mut v = View::new(Some(44), false);
    frame(&mut v, &b);
    click(&mut v, [408., 73.]);
    frame(&mut v, &b);
    assert_eq!((v.account, v.first_tab), (Some(45), 1));
    let tabs = |v: &View| {
        v.controls
            .iter()
            .filter(|(_, h)| matches!(h, Hit::Tab(_)))
            .copied()
            .collect::<Vec<_>>()
    };
    let before = tabs(&v);
    click(&mut v, [116., 73.]);
    frame(&mut v, &b);
    assert_eq!(v.account, Some(43));
    assert_eq!(tabs(&v), before);
    click(&mut v, [32., 73.]);
    frame(&mut v, &b);
    assert_eq!((v.account, v.first_tab), (Some(42), 0));
    click(&mut v, [32., 73.]);
    frame(&mut v, &b);
    assert_eq!((v.account, v.first_tab), (Some(46), 2));
    assert_eq!(tabs(&v).len(), 3);
    b.entries.truncate(2);
    frame(&mut v, &b);
    assert_eq!((v.account, v.first_tab), (Some(42), 0));
}

#[test]
fn steppers_retain_keyboard_focus_while_destinations_change() {
    let mut b = quotas(12);
    b.entries.push(Entry {
        id: 7,
        provider: "Kimi",
        ..Default::default()
    });
    let mut v = View::new(None, false);
    frame(&mut v, &b);
    v.focus = Some(Hit::Next(7));
    for expected in [7, 42] {
        v.key(Key::Enter, false);
        frame(&mut v, &b);
        assert_eq!(v.account, Some(expected));
        assert!(matches!(v.focus, Some(Hit::Next(_))));
    }
    v.focus = Some(Hit::Cycle(42, 1));
    for expected in 1..5 {
        v.key(Key::Space, false);
        frame(&mut v, &b);
        assert_eq!(v.metric, expected);
        assert_eq!(v.focus, Some(Hit::Cycle(42, expected + 1)));
    }
    click(&mut v, [245., 24.]);
    frame(&mut v, &b);
    v.focus = Some(Hit::Page {
        target: 1,
        forward: true,
    });
    for expected in [1, 2] {
        v.key(Key::Enter, false);
        frame(&mut v, &b);
        assert_eq!(v.page, Some(expected));
    }
    assert_eq!(v.focus, None); // No forward control on the last page.
}

#[test]
fn subcent_balances_and_raw_percentages_remain_legible() {
    let mut series = Series {
        label: "Balance".into(),
        unit: "CNY".into(),
        ..Default::default()
    };
    assert_eq!(series.ticks(0.001, 0.003), ["0.001", "0.002", "0.003"]);
    assert_eq!(series.ticks(12.01, 15.91), ["12.01", "13.96", "15.91"]);
    assert_eq!(series.ticks(5., 5.), ["5.00", "5.00", "5.00"]);
    assert_eq!(series.ticks(-0.00000002, 0.)[0], "-2.00e-8");
    series.unit = "raw %".into();
    series.label = "Tokens".into();
    assert_eq!(series.ticks(10., 22.), ["10%", "16%", "22%"]);
    assert!(!series.trend_title(true).contains("Remaining"));
    assert!(!series.trend_title(false).contains("剩余"));
}

#[test]
fn keyboard_inspection_takes_priority_over_a_stationary_mouse() {
    let mut v = View::new(None, false);
    let b = quotas(2);
    frame(&mut v, &b);
    click(&mut v, [245., 24.]);
    frame(&mut v, &b);
    v.move_pointer([120., 221.]);
    v.focus = v.hit_at([120., 221.]);
    v.key(Key::Tab, false);
    let (_, copy) = frame(&mut v, &b);
    assert!(copy.0.iter().any(|(_, label)| label == "10 分钟后重置"));
    assert!(v.move_pointer([120., 220.]));
    let (_, copy) = frame(&mut v, &b);
    assert!(copy.0.iter().any(|(_, label)| label == "5 分钟后重置"));
}

#[test]
fn quota_labels_distinguish_unlimited_unknown_and_raw_percent() {
    let mut board = quotas(2);
    let e = &mut board.entries[0];
    e.series[0] = Series {
        label: "premium_interactions".into(),
        unit: "%".into(),
        unlimited: true,
        ..Default::default()
    };
    e.series[1] = Series {
        label: "TokensLimit".into(),
        unit: "raw %".into(),
        value: Some("52".into()),
        ..Default::default()
    };
    for (en, expected) in [
        (false, ["高级请求", "不限", "Token · 原始比例", "52%"]),
        (true, ["Premium", "Unlimited", "Tokens · Reported %", "52%"]),
    ] {
        let mut v = View::new(None, en);
        let (_, content) = frame(&mut v, &board);
        for label in expected {
            assert!(content.0.iter().any(|(_, s)| s == label), "missing {label}");
        }
        assert!(!content.0.iter().any(|(_, s)| s == "100%" || s == "0%"));
    }
}
