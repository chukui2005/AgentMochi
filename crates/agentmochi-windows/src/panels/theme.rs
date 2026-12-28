use agentmochi_ui::egui::*;
pub use agentmochi_ui::palette::{BASE, CARD_RADIUS, CONTROL_RADIUS, FOCUS, INK, LINE, PAPER, SUB};
pub const SIDE: f32 = 184.;
pub const ROW: f32 = 40.; // 44 logical pixels including the gap
pub fn background(ui: &Ui) {
    let r = ui.max_rect();
    ui.painter().rect_filled(r, 0, BASE);
    ui.painter().vline(SIDE, r.y_range(), (1_f32, LINE));
}
pub fn area(ui: &mut Ui, name: &str, r: Rect, f: impl FnOnce(&mut Ui)) {
    ui.scope_builder(UiBuilder::new().id_salt(name).max_rect(r), |ui| {
        ui.set_clip_rect(r.expand(2.));
        f(ui);
    });
}
pub fn sidebar(ui: &mut Ui, title: &str, f: impl FnOnce(&mut Ui)) {
    let p = ui.painter();
    agentmochi_ui::brand(p, pos2(30., 32.), 22.);
    p.text(
        pos2(50., 32.),
        Align2::LEFT_CENTER,
        "AgentMochi",
        FontId::proportional(17.),
        INK,
    );
    p.text(
        pos2(22., 74.),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.),
        SUB,
    );
    area(
        ui,
        "sidebar",
        Rect::from_min_max(
            pos2(10., 94.),
            pos2(SIDE - 10., ui.max_rect().bottom() - 20.),
        ),
        |u| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(u, f);
        },
    );
}
pub fn header(ui: &Ui, title: &str, sub: &str) {
    let p = ui.painter();
    p.text(
        pos2(SIDE + 24., 16.),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(22.),
        INK,
    );
    p.text(
        pos2(SIDE + 24., 49.),
        Align2::LEFT_TOP,
        sub,
        FontId::proportional(13.),
        SUB,
    );
}
pub fn body(ui: &mut Ui, id: impl std::hash::Hash, f: impl FnOnce(&mut Ui)) {
    area(
        ui,
        "content",
        Rect::from_min_max(pos2(SIDE + 24., 82.), ui.max_rect().max - vec2(16., 72.)),
        |u| {
            ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false])
                .show(u, |u| {
                    u.set_width(u.available_width() - 9.);
                    f(u);
                });
        },
    );
}
pub fn group(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(PAPER)
        .corner_radius(CARD_RADIUS)
        .stroke((1_f32, LINE))
        .inner_margin(Margin::same(16))
        .show(ui, |u| {
            u.set_width(u.available_width());
            f(u);
        });
    ui.add_space(8.);
}
pub fn footer(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    let end = ui.max_rect().max;
    ui.painter().line_segment(
        [pos2(SIDE + 24., end.y - 64.), end - vec2(24., 64.)],
        (1_f32, LINE),
    );
    area(
        ui,
        "actions",
        Rect::from_min_max(pos2(SIDE + 24., end.y - 64.), end - vec2(24., 0.)),
        |u| {
            u.with_layout(Layout::right_to_left(Align::Center), f);
        },
    );
}
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let response = ui.add(
        Button::new(RichText::new(text).color(PAPER))
            .fill(FOCUS)
            .stroke(Stroke::NONE)
            .min_size(vec2(88., 32.))
            .corner_radius(CONTROL_RADIUS),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            CARD_RADIUS,
            (1_f32, FOCUS),
            StrokeKind::Inside,
        );
    }
    if response.hovered() || response.is_pointer_button_down_on() {
        ui.painter().rect_stroke(
            response.rect,
            CONTROL_RADIUS,
            (
                1_f32,
                if response.is_pointer_button_down_on() {
                    INK
                } else {
                    SUB
                },
            ),
            StrokeKind::Inside,
        );
    }
    response
}
pub fn toggle(ui: &mut Ui, text: &str, value: &mut bool) {
    let (id, r) = ui.allocate_space(vec2(ui.available_width(), ROW));
    let track = Rect::from_center_size(r.right_center() - vec2(19., 0.), vec2(38., 20.));
    let mut res = ui.interact(track, id, Sense::click());
    // Exclude the transparent corners, including a press that began outside the track.
    let inside = |pos: Pos2| {
        let d = (pos - track.center()).abs();
        (d.x - 9.).max(0.).hypot(d.y) <= 10.
    };
    let over = res.hovered() && ui.input(|i| i.pointer.hover_pos().is_some_and(inside));
    // egui clears press_origin on release. Preserve the down position even when
    // down, up and WM_MOUSELEAVE arrive in one paint.
    let (down, up) = ui.input(|i| {
        let mut points = (None, None);
        for event in &i.events {
            if let Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                ..
            } = event
            {
                if *pressed {
                    points.0 = Some(*pos)
                } else {
                    points.1 = Some(*pos)
                }
            }
        }
        points
    });
    let press = id.with("track-press");
    if let Some(pos) = down {
        ui.data_mut(|d| d.insert_temp(press, inside(pos)));
    }
    let activate = if res.clicked_by(PointerButton::Primary) {
        up.is_some_and(inside)
            && ui
                .data_mut(|d| d.remove_temp::<bool>(press))
                .unwrap_or_default()
    } else {
        res.clicked()
    };
    if activate {
        *value = !*value;
        res.mark_changed();
    }
    if res.gained_focus() {
        res.scroll_to_me(None);
    }
    let p = ui.painter();
    p.text(
        r.left_center(),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(14.),
        INK,
    );
    p.rect_filled(track, 10, if *value { FOCUS } else { SUB });
    if over {
        p.rect_filled(
            track,
            10,
            Color32::from_black_alpha(if res.is_pointer_button_down_on() {
                24
            } else {
                12
            }),
        );
    }
    p.circle_filled(
        track.center() + vec2(if *value { 9. } else { -9. }, 0.),
        7.,
        PAPER,
    );
    if res.has_focus() {
        p.rect_stroke(track.expand(3.), 13, (1_f32, FOCUS), StrokeKind::Inside);
    }
}

/// Explain the actual taskbar drawings. Cache two small, static examples only
/// while the settings surface exists. No polling or access to user data.
pub fn ring_legend(ui: &mut Ui, en: bool) {
    use crate::RingStyle;
    use agentmochi_core::summary::{Cell, Tone};
    let tr = |zh, eng| if en { eng } else { zh };
    ui.label(RichText::new(tr("用量环示例", "Ring examples")).color(INK));
    ui.add_space(4.);
    group(ui, |ui| {
        for (mark, style, percent, service, label, example) in [
            (
                "CL",
                RingStyle::Standard,
                Some(64),
                "Claude Code",
                tr("单周期 · 外环表示剩余额度", "One limit · remaining quota"),
                tr("剩余 64%", "64% left"),
            ),
            (
                "CX",
                RingStyle::Split([(75, Tone::Green), (42, Tone::Green)]),
                None,
                "Codex",
                tr("双周期 · 上短下长", "Two limits · shorter period on top"),
                tr("上环 75%   下环 42%", "Top 75%   Bottom 42%"),
            ),
            (
                "DS",
                RingStyle::Balance,
                None,
                "DeepSeek",
                tr("仅余额 · 外环不表示比例", "Balance only · no percentage"),
                tr("悬停查看金额", "Hover for balance"),
            ),
        ] {
            let id = Id::new(("ring-preview", mark));
            let cached = ui.ctx().data_mut(|d| d.get_temp::<TextureHandle>(id));
            let texture = cached.unwrap_or_else(|| {
                let cell = Cell {
                    mark: mark.into(),
                    text: String::new(),
                    percent,
                    tone: Tone::Green,
                };
                let mut bytes = crate::icon::styled(Some(&cell), 64, true, style);
                for pixel in bytes.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let image = ColorImage::from_rgba_premultiplied([64, 64], &bytes);
                let t = ui.ctx().load_texture(mark, image, TextureOptions::LINEAR);
                ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
                t
            });
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW + 4.), Sense::hover());
            let p = ui.painter();
            let left = r.left_center();
            p.image(
                texture.id(),
                Rect::from_center_size(left + vec2(16., 0.), vec2(30., 30.)),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
            p.text(
                left + vec2(46., -10.),
                Align2::LEFT_CENTER,
                service,
                FontId::proportional(14.),
                INK,
            );
            p.text(
                left + vec2(46., 10.),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.),
                SUB,
            );
            p.text(
                r.right_center(),
                Align2::RIGHT_CENTER,
                example,
                FontId::proportional(14.),
                INK,
            );
        }
    });
}

pub fn account_icon(ui: &mut Ui, mark: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(58., 58.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, CARD_RADIUS, BASE);
    agentmochi_ui::dashboard::draw_mark(p, r.shrink(11.), mark, crate::icon::logo);
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::surface::Surface;

    #[test]
    fn switch_hit_shape_hover_and_keyboard() {
        let mut surface = Surface::default();
        let mut value = false;
        let mut frame = |events: Vec<Event>| {
            surface.input.events = events;
            surface.frame(200, 40, 1., |ui| {
                background(ui);
                toggle(ui, "Example", &mut value);
            });
            (value, surface.pixels.clone())
        };
        let point = pos2(181., 20.);
        let click = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(vec![]);
        let (_, base) = frame(vec![]);
        for pos in [
            pos2(12., 20.),
            pos2(120., 20.),
            pos2(161., 20.),
            pos2(181., 9.),
            pos2(163., 11.),
        ] {
            let (on, pixels) = frame(vec![Event::PointerMoved(pos)]);
            assert!(!on && pixels == base);
            assert!(!frame(vec![click(pos, true)]).0);
            assert!(!frame(vec![click(pos, false)]).0);
        }
        let (_, hover) = frame(vec![Event::PointerMoved(point)]);
        assert_ne!(hover, base);
        for (a, b) in hover.iter().zip(&base) {
            assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 12));
        }
        assert!(!frame(vec![click(point, true)]).0);
        assert!(frame(vec![click(point, false)]).0);
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerGone, key(Key::Tab)]);
        frame(vec![]);
        assert!(!frame(vec![key(Key::Space)]).0);
    }
}
