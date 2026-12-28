//! Demand-driven software surface for the two tool windows.
use super::*;
use crate::palette as pal;
pub struct Surface {
    ctx: Context,
    renderer: EguiSoftwareRender,
    pub input: RawInput,
    pub pixels: Vec<[u8; 4]>,
}
impl Default for Surface {
    fn default() -> Self {
        let ctx = context();
        ctx.set_theme(Theme::Light);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.global_style_mut(|s| {
            s.animation_time = 0.;
            s.interaction.interact_radius = 0.; // Desktop controls use their visible bounds.
            s.spacing.item_spacing = vec2(8., 4.);
            s.spacing.button_padding = vec2(10., 5.);
            s.spacing.interact_size.y = 32.;
            for t in [TextStyle::Body, TextStyle::Button, TextStyle::Monospace] {
                s.text_styles.insert(t, FontId::proportional(14.));
            }
            let v = &mut s.visuals;
            v.override_text_color = Some(pal::INK);
            v.extreme_bg_color = pal::PAPER;
            v.window_fill = pal::PAPER;
            v.window_stroke = Stroke::new(1_f32, pal::LINE);
            v.menu_corner_radius = pal::CARD_RADIUS.into();
            v.faint_bg_color = pal::BASE;
            // TextEdit uses the weak color for the search prompt and field hints.
            v.weak_text_color = Some(pal::SUB);
            v.selection.bg_fill = pal::LINE;
            v.selection.stroke = Stroke::new(1.5_f32, pal::FOCUS);
            v.text_cursor.stroke = v.selection.stroke;
            for (w, fill, border) in [
                (&mut v.widgets.noninteractive, pal::PAPER, pal::LINE),
                (&mut v.widgets.inactive, pal::PAPER, pal::LINE),
                (&mut v.widgets.hovered, pal::BASE, pal::FAINT),
                (&mut v.widgets.active, pal::LINE, pal::FOCUS),
                (&mut v.widgets.open, pal::LINE, pal::FAINT),
            ] {
                w.corner_radius = pal::CONTROL_RADIUS.into();
                w.expansion = 0.;
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1_f32, border);
                w.fg_stroke = Stroke::new(1_f32, pal::INK);
            }
        });
        Self {
            ctx,
            renderer: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
            input: Default::default(),
            pixels: vec![],
        }
    }
}
impl Surface {
    pub fn dismiss_popup(&self) -> bool {
        if !Popup::is_any_open(&self.ctx) {
            return false;
        }
        Popup::close_all(&self.ctx);
        true
    }
    pub fn frame(
        &mut self,
        w: usize,
        h: usize,
        scale: f32,
        mut draw: impl FnMut(&mut Ui),
    ) -> (std::time::Duration, Option<String>) {
        self.input.screen_rect = Some(rect(0., 0., w as f32 / scale, h as f32 / scale));
        self.input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let output = self.ctx.run_ui(self.input.take(), |ui| draw(ui));
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.pixels.resize(w * h, [0; 4]);
        self.pixels.fill([0; 4]);
        self.renderer.render(
            &mut BufferMutRef::new(&mut self.pixels, w, h),
            &jobs,
            &output.textures_delta,
            output.pixels_per_point,
        );
        let copy = output
            .platform_output
            .commands
            .into_iter()
            .find_map(|cmd| match cmd {
                OutputCommand::CopyText(s) => Some(s),
                _ => None,
            });
        (
            output.viewport_output[&ViewportId::ROOT].repaint_delay,
            copy,
        )
    }
}
#[test]
fn translucent_frames_do_not_accumulate() {
    let mut surface = Surface::default();
    for a in [173, 173, 255] {
        surface.frame(96, 96, 1.5, |ui| {
            ui.painter().rect_filled(
                ui.max_rect(),
                0.,
                C::from_rgba_unmultiplied(240, 240, 240, a),
            );
        });
        assert_eq!(surface.pixels[1000][3], a);
    }
}
