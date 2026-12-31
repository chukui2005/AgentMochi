//! Keep the native system menu and move loop. Only paint the two actions
//! supported by this fixed-size window, in the same row as the page title.
use super::{FOCUS, INK, LINE};
use agentmochi_ui::egui::*;

const WIDTH: f32 = 46.;
const HEIGHT: f32 = 36.;
pub(super) const BUTTONS_WIDTH: f32 = 2. * WIDTH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Minimize,
    Close,
}

pub(super) fn can_drag(width: f32, pt: Pos2) -> bool {
    (0.0..width).contains(&pt.x)
        && (0.0..46.0).contains(&pt.y)
        && (pt.x < width - BUTTONS_WIDTH || pt.y >= HEIGHT)
}

pub(super) fn buttons(ui: &mut Ui, en: bool) -> Option<Action> {
    let mut result = None;
    let right = ui.max_rect().right();
    for (action, label, offset) in [
        (Action::Minimize, if en { "Minimize" } else { "最小化" }, 2.),
        (Action::Close, if en { "Close" } else { "关闭" }, 1.),
    ] {
        let r = Rect::from_min_size(pos2(right - offset * WIDTH, 0.), vec2(WIDTH, HEIGHT));
        let response = ui.interact(r, ui.id().with(("caption", offset as u8)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let p = ui.painter();
        let pressed = response.is_pointer_button_down_on();
        if response.hovered() || pressed {
            p.rect_filled(
                r,
                0,
                if pressed {
                    LINE
                } else {
                    Color32::from_gray(236)
                },
            );
        }
        if response.has_focus() && ui.input(|i| !i.pointer.any_down()) {
            p.rect_stroke(r.shrink(3.), 4, (1.5, FOCUS), StrokeKind::Inside);
        }
        let c = r.center();
        let stroke = Stroke::new(1.15_f32, INK);
        match action {
            Action::Minimize => {
                p.hline(c.x - 5.0..=c.x + 5.0, c.y, stroke);
            }
            Action::Close => {
                for dy in [-5., 5.] {
                    let d = vec2(5., dy);
                    p.line_segment([c - d, c + d], stroke);
                }
            }
        }
        if response.clicked() {
            result = Some(action);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::surface::Surface;

    #[test]
    fn drag_region_excludes_both_controls_search_and_body() {
        for p in [pos2(30., 32.), pos2(211., 30.), pos2(731., 10.)] {
            assert!(can_drag(824., p));
        }
        for p in [
            pos2(732., 10.),
            pos2(810., 23.),
            pos2(90., 56.),
            pos2(500., 90.),
        ] {
            assert!(!can_drag(824., p));
        }
    }

    #[test]
    fn caption_buttons_have_independent_mouse_and_keyboard_targets() {
        for (x, expected) in [
            (740., Some(Action::Minimize)),
            (800., Some(Action::Close)),
            (720., None),
        ] {
            let mut s = Surface::default();
            let mut draw = |events: Vec<Event>| {
                s.input.events = events;
                let mut a = None;
                s.frame(1236, 90, 1.5, |ui| a = buttons(ui, false));
                a
            };
            let pos = pos2(x, 18.);
            let click = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            assert_eq!(draw(vec![]), None);
            assert_eq!(draw(vec![Event::PointerMoved(pos), click(true)]), None);
            assert_eq!(draw(vec![click(false)]), expected);
        }
        let mut s = Surface::default();
        let mut action = None;
        s.frame(824, 60, 1., |ui| {
            buttons(ui, true);
            let id = ui.id().with(("caption", 1u8));
            ui.memory_mut(|m| m.request_focus(id));
        });
        s.input.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        s.frame(824, 60, 1., |ui| action = buttons(ui, true));
        assert_eq!(action, Some(Action::Close));
    }
}
