use super::*;
use crate::surface::Surface;
use egui::{
    Align2, Color32, ColorImage, FontId, Id, Mesh, Painter, Pos2, Rect, Shape, TextureHandle,
    TextureOptions, pos2, vec2,
};

pub type MaskLoader = fn(&str) -> Option<&'static [u8; 96 * 96]>;

pub fn draw_mark(p: &Painter, r: Rect, mark: &str, mask: MaskLoader) {
    let ink = palette::INK;
    let Some(alpha) = mask(mark) else {
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            mark,
            FontId::proportional((r.height() * 0.52).min(18.)),
            ink,
        );
        return;
    };
    let id = Id::new(("logo", mark));
    let handle = p
        .ctx()
        .data_mut(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            let bitmap = ColorImage::new(
                [96, 96],
                alpha
                    .iter()
                    .copied()
                    .map(Color32::from_white_alpha)
                    .collect(),
            );
            let t = p.ctx().load_texture(mark, bitmap, TextureOptions::LINEAR);
            p.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
            t
        });
    p.image(
        handle.id(),
        r,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        ink,
    );
}

fn rect([x, y, w, h]: Bounds) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
struct Software<'a> {
    painter: &'a Painter,
    mask: MaskLoader,
}
impl Paint for Software<'_> {
    fn tint(&mut self, b: Bounds, r: f32, color: u32, opacity: f32) {
        self.painter
            .rect_filled(rect(b), r, palette::color(color).gamma_multiply(opacity));
    }
    fn line(&mut self, a: Point, b: Point, width: f32, color: u32) {
        self.painter
            .line_segment([a.into(), b.into()], (width, palette::color(color)));
    }
    fn width(&mut self, t: &str, size: f32, _bold: bool) -> f32 {
        self.painter
            .layout_no_wrap(t.into(), FontId::proportional(size), palette::INK)
            .size()
            .x
    }
    fn text(&mut self, b: Bounds, t: &str, size: f32, color: u32, align: i8, _bold: bool) {
        let r = rect(b);
        let ink = palette::color(color);
        let mut job =
            egui::text::LayoutJob::simple_singleline(t.into(), FontId::proportional(size), ink);
        job.wrap.max_rows = 1;
        job.wrap.max_width = r.width();
        job.wrap.break_anywhere = true;
        let galley = self.painter.layout_job(job);
        let anchor = match align {
            LEFT => Align2::LEFT_CENTER,
            RIGHT => Align2::RIGHT_CENTER,
            _ => Align2::CENTER_CENTER,
        };
        let pt = anchor.align_size_within_rect(galley.size(), r).min;
        self.painter.with_clip_rect(r).galley(pt, galley, ink);
    }
    fn mark(&mut self, b: Bounds, mark: &'static str) {
        draw_mark(self.painter, rect(b), mark, self.mask)
    }
    fn area(&mut self, points: &[Point], top: f32, bottom: f32) {
        let mut mesh = Mesh::default();
        for (i, &[x, y]) in points.iter().enumerate() {
            let opacity = ((bottom - y) / (bottom - top)).clamp(0., 1.);
            mesh.colored_vertex(pos2(x, y), palette::LINE.gamma_multiply(opacity));
            mesh.colored_vertex(pos2(x, bottom), Color32::TRANSPARENT);
            if i > 0 {
                let j = i as u32 * 2;
                mesh.add_triangle(j - 2, j - 1, j);
                mesh.add_triangle(j, j - 1, j + 1);
            }
        }
        self.painter.add(Shape::mesh(mesh));
    }
}
impl View {
    pub fn software(
        &mut self,
        surface: &mut Surface,
        board: Option<&Board>,
        at: i64,
        size: [usize; 2],
        scale: f32,
        mask: MaskLoader,
    ) {
        surface.frame(size[0], size[1], scale, |ui| {
            self.draw(
                &mut Software {
                    painter: ui.painter(),
                    mask,
                },
                board,
                at,
                false,
            )
        });
    }
}
