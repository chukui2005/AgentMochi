//! Set the alert location without having to catch a five-second animation.
use crate::{
    alert_position::{self, Display},
    panels::{group, picker},
};
use agentmochi_core::settings::AlertPosition;
use agentmochi_ui::{
    brand,
    egui::{
        Align, Button, CursorIcon, EventFilter, Key, Layout, Modifiers, Pos2, Rect, RichText,
        Sense, StrokeKind, Ui, UiBuilder, WidgetInfo, WidgetType, vec2,
    },
    palette::{BASE, CONTROL_RADIUS, FOCUS, LINE, SUB},
};
use std::time::{Duration, Instant};

const END: u16 = AlertPosition::END;
const MID: u16 = END / 2;
const STEP: i16 = 25;

#[derive(Default)]
pub(super) struct Editor {
    screens: Vec<Display>,
    updated: Option<Instant>,
}

impl Editor {
    pub fn draw(&mut self, ui: &mut Ui, en: bool, position: &mut AlertPosition) -> bool {
        // Redraws during pointer movement should not repeatedly enumerate monitors.
        if self
            .updated
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            self.screens = alert_position::displays();
            self.updated = Some(Instant::now());
        }
        let tr = |zh, eng| if en { eng } else { zh };
        let mut preview = false;
        group(ui, |ui| {
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), 84.));
            let map = Rect::from_min_max(row.right_top() - vec2(158., 0.), row.max);
            let controls = Rect::from_min_max(row.min, map.left_bottom() - vec2(20., 0.));
            edit_map(ui, map, position, en);
            ui.scope_builder(UiBuilder::new().max_rect(controls), |u| {
                u.horizontal(|u| {
                    u.label(tr("提醒位置", "Alert position"));
                    u.with_layout(Layout::right_to_left(Align::Center), |u| {
                        let primary = self.screens.iter().find(|s| s.primary).map(|s| s.id);
                        let item = |id| screen_label(id, Some(id) == primary, en);
                        picker("alert-monitor", 164., 162.)
                            .selected_text(item(position.display))
                            .show_ui(u, |u| {
                                for id in
                                    std::iter::once(0).chain(self.screens.iter().map(|s| s.id))
                                {
                                    u.selectable_value(&mut position.display, id, item(id));
                                }
                            });
                    });
                });
                let location = location_label(*position, en);
                let instruction = tr("拖动标记或按方向键微调", "Drag or use the arrow keys");
                u.label(
                    RichText::new(format!("{location}  ·  {instruction}"))
                        .size(13.)
                        .color(SUB),
                );
                u.horizontal(|u| {
                    preview = u
                        .add(Button::new(tr("预览文字", "Preview text")).min_size(vec2(80., 28.)))
                        .clicked();
                    if u.add_enabled(
                        *position != AlertPosition::default(),
                        Button::new(tr("恢复默认", "Reset")).min_size(vec2(80., 28.)),
                    )
                    .clicked()
                    {
                        *position = AlertPosition::default();
                    }
                });
            });
            if position.display != 0 && !self.screens.iter().any(|s| s.id == position.display) {
                ui.label(RichText::new(tr("此显示器未连接，暂用主显示器。重新连接后自动恢复。", "Display disconnected. Alerts will use the primary display until it returns.")).color(SUB).size(13.));
            }
        });
        preview
    }
}

fn screen_label(id: u32, primary: bool, en: bool) -> String {
    if id == 0 {
        return if en {
            "Follow primary"
        } else {
            "跟随主显示器"
        }
        .into();
    }
    let mut label = if en {
        format!("Display {id}")
    } else {
        format!("显示器 {id}")
    };
    if primary {
        label.push_str(if en { " (primary)" } else { "（主屏）" });
    }
    label
}

fn location_label(p: AlertPosition, en: bool) -> String {
    let (zh, eng) = match (p.x, p.y) {
        (0, 0) => ("左上角", "Top left"),
        (MID, 0) => ("顶部居中", "Top center"),
        (END, 0) => ("右上角", "Top right"),
        (0, MID) => ("左侧居中", "Left center"),
        (MID, MID) => ("正中", "Center"),
        (END, MID) => ("右侧居中", "Right center"),
        (0, END) => ("左下角", "Bottom left"),
        (MID, END) => ("底部居中", "Bottom center"),
        (END, END) => ("右下角", "Bottom right"),
        _ => return format!("{}% × {}%", (p.x + 5) / 10, (p.y + 5) / 10),
    };
    if en { eng } else { zh }.into()
}

fn snapped(pixel: f32, length: f32) -> u16 {
    let value = (pixel / length).clamp(0., 1.);
    for target in [0, MID, END] {
        if (pixel - length * f32::from(target) / f32::from(END)).abs() <= 5. {
            return target;
        }
    }
    (value * f32::from(END)).round() as u16
}

fn edit_map(ui: &mut Ui, map: Rect, position: &mut AlertPosition, en: bool) {
    let id = ui.make_persistent_id("alert-map");
    let mut response = ui
        .interact(map, id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Grab);
    let old = *position;
    let track = map.shrink(15.);
    if (response.clicked() || response.dragged() || response.drag_stopped())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        response.request_focus();
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        position.x = snapped(pointer.x - track.left(), track.width());
        position.y = snapped(pointer.y - track.top(), track.height());
    }
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
        ui.input_mut(|i| {
            let mut axis = |v: &mut u16, dec, inc| {
                let dir = i16::from(i.consume_key(Modifiers::NONE, inc))
                    - i16::from(i.consume_key(Modifiers::NONE, dec));
                *v = v.saturating_add_signed(dir * STEP).min(END);
            };
            axis(&mut position.x, Key::ArrowLeft, Key::ArrowRight);
            axis(&mut position.y, Key::ArrowUp, Key::ArrowDown);
        });
    }
    if *position != old {
        response.mark_changed();
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Other,
            ui.is_enabled(),
            location_label(*position, en),
        )
    });
    let border = if response.has_focus() {
        FOCUS
    } else if response.hovered() {
        SUB
    } else {
        LINE
    };
    let p = ui.painter();
    p.rect(map, CONTROL_RADIUS, BASE, (1., border), StrokeKind::Inside);
    let offset = |n| f32::from(n) / f32::from(END);
    for x in [0., 0.5, 1.] {
        for y in [0., 0.5, 1.] {
            p.circle_filled(track.lerp_inside(vec2(x, y)), 1.75, LINE);
        }
    }
    let center: Pos2 = track.lerp_inside(vec2(offset(position.x), offset(position.y)));
    brand(p, center, 21.);
}
