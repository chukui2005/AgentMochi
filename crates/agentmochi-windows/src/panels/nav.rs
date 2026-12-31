//! Fixed navigation geometry. Marks are painted in the row, never separate controls.
use super::theme::{CONTROL_RADIUS, FOCUS, INK, LINE, SUB};
use agentmochi_core::summary::provider_mark;
use agentmochi_ui::{dashboard::draw_mark, egui::*};

#[derive(Clone, Copy)]
pub enum Symbol {
    General,
    Taskbar,
    Alerts,
    Sprites,
    Add,
    Connect,
    Relay,
    Calendar,
    Stats,
    Updates { ready: bool },
    Service(&'static str),
}
impl Symbol {
    fn draw(self, p: &Painter, center: Pos2) {
        if let Self::Service(mark) = self {
            draw_mark(
                p,
                Rect::from_center_size(center, vec2(18., 18.)),
                mark,
                crate::icon::logo,
            );
            return;
        }
        let pt = |x: f32, y: f32| center + vec2(x, y);
        let stroke = Stroke::new(1.45_f32, INK);
        let path = |points: &[[f32; 2]]| {
            p.add(Shape::line(
                points.iter().map(|&[x, y]| pt(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::General => {
                for (x, y) in [(-2.5, -4.), (2.5, 4.)] {
                    p.line_segment([pt(-8., y), pt(x - 2.5, y)], stroke);
                    p.circle_stroke(pt(x, y), 2.5, stroke);
                    p.line_segment([pt(x + 2.5, y), pt(8., y)], stroke);
                }
            }
            Self::Taskbar => {
                p.rect_stroke(
                    Rect::from_center_size(center, vec2(17., 14.)),
                    2.,
                    stroke,
                    StrokeKind::Middle,
                );
                p.line_segment([pt(-8., 2.5), pt(8., 2.5)], stroke);
                p.line_segment([pt(-5.5, 4.8), pt(-2.5, 4.8)], stroke);
            }
            Self::Alerts => {
                path(&[
                    [0., -7.],
                    [-2., -6.6],
                    [-4., -5.],
                    [-5., -3.],
                    [-5.5, 1.],
                    [-7., 3.],
                    [-7., 4.],
                    [7., 4.],
                    [7., 3.],
                    [5.5, 1.],
                    [5., -3.],
                    [4., -5.],
                    [2., -6.6],
                    [0., -7.],
                ]);
                path(&[[-2., 6.], [-1.25, 7.25], [0., 7.7], [1.25, 7.25], [2., 6.]]);
                p.line_segment([pt(0., -8.5), pt(0., -7.)], stroke);
            }
            Self::Sprites => {
                path(&[
                    [-1.5, -6.],
                    [0.5, -1.],
                    [5., 1.],
                    [0.5, 3.],
                    [-1.5, 8.],
                    [-3.5, 3.],
                    [-8., 1.],
                    [-3.5, -1.],
                    [-1.5, -6.],
                ]);
                p.line_segment([pt(5., -8.), pt(5., -2.)], stroke);
                p.line_segment([pt(2., -5.), pt(8., -5.)], stroke);
            }
            Self::Updates { ready } => {
                path(&[[0., -8.], [0., 3.]]);
                path(&[[-4., -1.], [0., 3.], [4., -1.]]);
                path(&[
                    [-7.5, 3.],
                    [-7.5, 6.],
                    [-6.5, 7.],
                    [6.5, 7.],
                    [7.5, 6.],
                    [7.5, 3.],
                ]);
                if ready {
                    p.circle_filled(pt(7., -6.), 3.5, Color32::from_rgb(211, 43, 54));
                }
            }
            Self::Stats => {
                path(&[[-8., -7.], [-8., 7.], [8., 7.]]);
                for (x, y) in [(-4., -1.), (0.5, -7.), (5., -4.)] {
                    p.line_segment([pt(x, 4.), pt(x, y)], stroke);
                }
            }
            Self::Calendar => {
                p.rect_stroke(
                    Rect::from_center_size(pt(0., 1.), vec2(15., 13.)),
                    2.,
                    stroke,
                    StrokeKind::Middle,
                );
                for x in [-4., 4.] {
                    p.line_segment([pt(x, -8.), pt(x, -4.)], stroke);
                }
                path(&[[-7., -1.], [7., -1.]]);
                path(&[[-3., 3.], [-1., 5.], [3., 1.]]);
            }
            Self::Relay => {
                for y in [-4., 4.] {
                    p.rect_stroke(
                        Rect::from_center_size(pt(0., y), vec2(15., 5.5)),
                        1.5,
                        stroke,
                        StrokeKind::Middle,
                    );
                    p.circle_filled(pt(-4., y), 1., INK);
                }
            }
            Self::Connect => {
                path(&[
                    [-4., 1.],
                    [-4., -2.],
                    [1., -7.],
                    [5., -7.],
                    [7., -5.],
                    [7., -1.],
                    [4., 2.],
                ]);
                path(&[
                    [4., -1.],
                    [4., 2.],
                    [-1., 7.],
                    [-5., 7.],
                    [-7., 5.],
                    [-7., 1.],
                    [-4., -2.],
                ]);
                path(&[[-2., 2.], [2., -2.]]);
            }
            Self::Add => {
                p.circle_stroke(pt(-2.5, -4.), 3.25, stroke);
                path(&[
                    [-8.5, 7.],
                    [-8., 4.],
                    [-6., 2.5],
                    [-3., 2.],
                    [-1., 2.],
                    [1., 2.5],
                    [2., 4.],
                    [2.5, 7.],
                ]);
                p.line_segment([pt(2.5, -0.5), pt(9., -0.5)], stroke);
                p.line_segment([pt(5.75, -3.75), pt(5.75, 2.75)], stroke);
            }
            Self::Service(_) => unreachable!(),
        }
    }
}

fn item(ui: &mut Ui, on: bool, height: f32, label: &str) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, label)
    });
    let p = ui.painter();
    if response.hovered() || response.is_pointer_button_down_on() {
        p.rect_filled(r, CONTROL_RADIUS, LINE);
    }
    if on {
        p.rect_filled(
            Rect::from_center_size(r.left_center() + vec2(3., 0.), vec2(2., 18.)),
            1,
            FOCUS,
        );
    }
    if response.has_focus() {
        p.rect_stroke(r, CONTROL_RADIUS, (1_f32, FOCUS), StrokeKind::Inside);
    }
    if response.gained_focus() {
        response.scroll_to_me(None)
    }
    response
}

fn line(p: &Painter, r: Rect, text: &str, size: f32, ink: Color32) {
    let mut job = text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), ink);
    job.wrap.max_rows = 1;
    job.wrap.max_width = r.width();
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.with_clip_rect(r).galley(
        r.left_center() - vec2(0., galley.size().y * 0.5),
        galley,
        ink,
    );
}
pub fn nav(ui: &mut Ui, title: &str, on: bool, symbol: Option<Symbol>) -> bool {
    let response = item(ui, on, 34., title);
    let mut r = response.rect;
    if let Some(icon) = symbol {
        icon.draw(ui.painter(), r.left_center() + vec2(23., 0.));
        r.min.x += 42.;
    } else {
        r.min.x += 14.;
    }
    r.max.x -= 5.;
    line(ui.painter(), r, title, 14., INK);
    response.clicked()
}

pub fn account_nav(ui: &mut Ui, row: &crate::Detail, label: &str, on: bool, en: bool) -> bool {
    let acct = &row.account;
    let status = match (acct.enabled, row.urgent, en) {
        (false, _, false) => "已停用",
        (false, _, true) => "Disabled",
        (true, true, false) => "告急",
        (true, true, true) => "Urgent",
        _ => crate::settings_window::service_name(acct.provider),
    };
    let response = item(ui, on, 46., label);
    let r = response.rect;
    let p = ui.painter();
    Symbol::Service(provider_mark(acct.provider)).draw(p, r.left_center() + vec2(23., 0.));
    let left = r.left_top() + vec2(42., 3.);
    let w = r.width() - 47.;
    line(
        p,
        Rect::from_min_size(left, vec2(w, 20.)),
        row.public_alias(),
        14.,
        INK,
    );
    line(
        p,
        Rect::from_min_size(left + vec2(0., 21.), vec2(w, 17.)),
        &format!("#{}  {status}", acct.id),
        12.,
        SUB,
    );
    response.clicked()
}

fn chevron(ui: &Ui, r: Rect, v: &style::WidgetVisuals, open: bool) {
    let h = if open { -2. } else { 2. };
    let c = r.center();
    ui.painter().add(Shape::line(
        vec![c + vec2(-4., -h), c + vec2(0., h), c + vec2(4., -h)],
        (1.5_f32, v.fg_stroke.color),
    ));
}
pub fn picker(id: impl std::hash::Hash, width: f32, height: f32) -> ComboBox {
    ComboBox::from_id_salt(id)
        .width(width)
        .height(height)
        .icon(chevron)
}
pub fn service_picker(
    ui: &mut Ui,
    combo: ComboBox,
    current: Option<agentmochi_core::model::Provider>,
    empty: &str,
    menu: impl FnOnce(&mut Ui),
) {
    let Some(provider) = current else {
        combo.selected_text(empty).show_ui(ui, menu);
        return;
    };
    let mut label = text::LayoutJob::simple_singleline(
        crate::settings_window::service_name(provider).into(),
        FontId::proportional(14.),
        INK,
    );
    label.sections[0].leading_space = 25.;
    let b = combo.selected_text(label).show_ui(ui, menu);
    Symbol::Service(provider_mark(provider))
        .draw(ui.painter(), b.response.rect.left_center() + vec2(19., 0.));
}
