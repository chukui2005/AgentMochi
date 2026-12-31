//! Thin adapter for the shared dashboard. Local failures switch the whole
//! frame to software, except missing service art which uses its short mark.
use crate::native::{self, Canvas};
use agentmochi_ui::{
    Board,
    dashboard::{Bounds, Paint, Point, View},
    palette,
};
use windows::core::Result;

struct Direct<'a> {
    canvas: &'a Canvas,
    status: Result<()>,
}
impl Paint for Direct<'_> {
    fn tint(&mut self, b: Bounds, radius: f32, color: u32, opacity: f32) {
        if opacity == 1. {
            self.canvas.fill(b, radius, color)
        } else {
            self.canvas.tint(b, radius, color, opacity)
        }
    }
    fn line(&mut self, a: Point, b: Point, width: f32, color: u32) {
        self.canvas.line(a, b, width, color)
    }
    fn text(&mut self, b: Bounds, t: &str, size: f32, color: u32, align: i8, bold: bool) {
        if self.status.is_ok() {
            self.status = self.canvas.text(b, t, size, color, align, bold)
        }
    }
    fn width(&mut self, t: &str, size: f32, bold: bool) -> f32 {
        self.canvas.width(t, size, bold).unwrap_or_else(|error| {
            self.status = Err(error);
            0.
        })
    }
    fn mark(&mut self, b: Bounds, mark: &'static str) {
        if let Some(mask) = crate::icon::logo(mark)
            && self.canvas.mark(b, mask).is_ok()
        {
            return;
        }
        self.text(b, mark, b[3] * 0.52, palette::TEXT, 0, true);
    }
    fn area(&mut self, points: &[Point], top: f32, bottom: f32) {
        if self.status.is_ok() {
            self.status = self.canvas.area(points, top, bottom)
        }
    }
}
#[derive(Default)]
pub(super) struct Renderer {
    pub(super) surface: Option<native::Raster>,
    pub pixels: Vec<u8>,
}
impl Renderer {
    pub fn render(
        &mut self,
        view: &mut View,
        board: Option<&Board>,
        at: i64,
        size: [u32; 2],
        scale: f32,
        glass: bool,
    ) -> Result<()> {
        let surface = match self.surface.as_mut() {
            Some(s) if s.matches(size, scale) => s,
            _ => self.surface.insert(native::Raster::new(size, scale)?),
        };
        surface.draw(&mut self.pixels, |canvas| {
            let mut direct = Direct {
                canvas,
                status: Ok(()),
            };
            view.draw(&mut direct, board, at, glass);
            direct.status
        })
    }
}

#[cfg(test)]
fn render(
    view: &mut View,
    board: Option<&Board>,
    at: i64,
    size: [u32; 2],
    scale: f32,
    glass: bool,
) -> Result<Vec<u8>> {
    let mut renderer = Renderer::default();
    renderer.render(view, board, at, size, scale, glass)?;
    Ok(renderer.pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentmochi_ui::{Action, Entry, Series, surface::Surface};

    fn board() -> Board {
        let at = 1_790_000_000;
        let quota = |label: &str, value: &str, reset: i64| Series {
            key: format!("quota/current/{label}"),
            label: label.into(),
            unit: "%".into(),
            value: Some(value.into()),
            reset: Some(reset),
            ..Default::default()
        };
        let mut short = quota("5 h", "75", at + 3900);
        short.points = vec![
            (at - 720, 91.),
            (at - 562, 89.),
            (at - 536, 84.),
            (at - 220, 80.),
            (at, 75.),
        ];
        short.recent = vec![agentmochi_ui::RecentUsage {
            points_per_hour: "80".into(),
            valid_through: at + 360,
            exhaustion: Some(at + 3375),
        }];
        Board {
            update_ready: false,
            entries: vec![
                Entry {
                    id: 1,
                    provider: "DeepSeek",
                    mark: "DS",
                    alias: "Example".into(),
                    updated: Some(at),
                    series: vec![Series {
                        label: "Balance".into(),
                        unit: "CNY".into(),
                        value: Some("123.45".into()),
                        points: vec![(at - 4332, 122.56), (at, 123.45)],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                Entry {
                    id: 2,
                    provider: "Kimi",
                    mark: "KM",
                    alias: "个人".into(),
                    ..Default::default()
                },
                Entry {
                    id: 3,
                    provider: "Claude Code",
                    mark: "CL",
                    alias: "工作".into(),
                    updated: Some(at),
                    series: vec![short, quota("7 d", "42", at + 72000)],
                    ..Default::default()
                },
            ],
        }
    }
    fn click(v: &mut View, p: Point) {
        v.mouse(true, p);
        v.mouse(false, p);
    }
    fn save(name: &str, [w, h]: [u32; 2], bytes: &[u8]) {
        if let Some(dir) = std::env::var_os("MOCHI_TEST_FRAMES") {
            std::fs::write(
                std::path::PathBuf::from(dir).join(format!("{name}-{w}-{h}.raw")),
                bytes,
            )
            .unwrap();
        }
    }

    // Windows Server changed two antialias samples on the account glyph at 200%.
    // Compare all channels outside that text line exactly, including the plot.
    // Layout, labels and hit boxes are also compared independently in ui tests.
    fn restored_frame(old: &[u8], new: &[u8], width: u32, scale: f32) -> bool {
        if old.len() != new.len() || !old.len().is_multiple_of(4) {
            return false;
        }
        let mut edges = 0;
        for (idx, (a, b)) in old
            .as_chunks::<4>()
            .0
            .iter()
            .zip(new.as_chunks::<4>().0)
            .enumerate()
        {
            if a == b {
                continue;
            }
            let x = (idx % width as usize) as f32 / scale;
            let y = (idx / width as usize) as f32 / scale;
            edges += 1;
            if edges > 2
                || a[3] != b[3]
                || !(32.0..238.0).contains(&x)
                || !(102.0..138.0).contains(&y)
                || a[..3].iter().zip(&b[..3]).any(|(l, r)| l.abs_diff(*r) > 64)
            {
                return false;
            }
        }
        true
    }

    #[test]
    fn raster_comparison_rejects_stale_plot_alpha_and_label_changes() {
        let mut a = vec![255; 880 * 526 * 4];
        let offset = |x: usize, y: usize| (880 * y + x) * 4;
        let p = offset(149, 241);
        a[p..p + 3].copy_from_slice(&[152, 141, 135]);
        let mut b = a.clone();
        b[p..p + 3].copy_from_slice(&[128, 114, 107]);
        let q = offset(151, 235);
        b[q..q + 3].copy_from_slice(&[204, 199, 196]);
        assert!(restored_frame(&a, &b, 880, 2.));
        b[p + 4] = 250;
        assert!(!restored_frame(&a, &b, 880, 2.));
        b = a.clone();
        b[p + 3] = 254;
        assert!(!restored_frame(&a, &b, 880, 2.));
        b = a.clone();
        b[offset(188, 340)] = 254;
        assert!(!restored_frame(&a, &b, 880, 1.));
        b = a.clone();
        b[p] = 0;
        assert!(!restored_frame(&a, &b, 880, 2.));
    }

    #[test]
    fn scales_and_switches_without_stale_account_data() {
        let mut board = board();
        let at = 1_790_000_000;
        for en in [false, true] {
            for scale in [1_f32, 1.25, 1.5, 2.] {
                let mut v = View::new(Some(3), en);
                let size = [(440. * scale) as u32, (526. * scale).ceil() as u32];
                // Exercise the actual popup lifecycle on one reusable render target.
                let mut renderer = Renderer::default();
                let mut draw = |v: &mut View, board: &Board| {
                    let action = v.update(Some(board));
                    renderer
                        .render(v, Some(board), at, size, scale, false)
                        .unwrap();
                    (action, renderer.pixels.clone())
                };
                let _ = draw(&mut v, &board);
                let (_, main) = draw(&mut v, &board);
                let restored = |pixels: Vec<u8>| {
                    assert!(
                        restored_frame(&main, &pixels, size[0], scale),
                        "changed pixels after redraw, scale={scale}, en={en}"
                    );
                };
                let prefix = if en { "en" } else { "zh" };
                let shot = |name: &str, bytes: &[u8]| {
                    save(&format!("{name}-{prefix}-{}", size[0]), size, bytes)
                };
                shot("native", &main);
                let recent = std::mem::take(&mut board.entries[2].series[0].recent);
                let (_, baseline) = draw(&mut v, &board);
                shot("without-rate", &baseline);
                assert_ne!(main, baseline, "recent use must be visible");
                board.entries[2].series[0].recent = recent;
                assert!(main.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
                let glass = render(&mut v, Some(&board), at, size, scale, true).unwrap();
                assert!(
                    glass
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| (100..200).contains(&p[3]))
                );
                assert!(
                    glass
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|p| p[..3].iter().all(|x| *x <= p[3]))
                );
                assert!(v.move_pointer([180., 360.]));
                let (_, hover) = draw(&mut v, &board);
                shot("inspect", &hover);
                assert!(hover != main);
                assert!(!v.move_pointer([181., 361.]));
                v.leave();
                restored(draw(&mut v, &board).1);
                click(&mut v, [326., 221.]);
                assert!(draw(&mut v, &board).1 != main);
                click(&mut v, [110., 75.]);
                let (_, balance) = draw(&mut v, &board);
                assert!(balance != main);
                shot("money", &balance);
                click(&mut v, [220., 76.]);
                let (_, empty) = draw(&mut v, &board);
                assert!(balance != empty);
                click(&mut v, [95., 310.]);
                assert_eq!(draw(&mut v, &board).0, Action::Details(2));
                click(&mut v, [282., 24.]);
                let (_, timeline) = draw(&mut v, &board);
                shot("events", &timeline);
                click(&mut v, [200., 223.]);
                restored(draw(&mut v, &board).1);
                let mut soft = Surface::default();
                let dims = size.map(|v| v as usize);
                v.software(&mut soft, Some(&board), at, dims, scale, crate::icon::logo);
                shot("fallback", soft.pixels.as_flattened());
                let before = soft.pixels.clone();
                assert!(v.move_pointer([170., 347.]));
                v.software(&mut soft, Some(&board), at, dims, scale, crate::icon::logo);
                assert!(soft.pixels != before);
                v.leave();
                v.software(&mut soft, Some(&board), at, dims, scale, crate::icon::logo);
                assert!(soft.pixels == before);
                draw(&mut v, &Board::default());
                click(&mut v, [90., 170.]);
                assert_eq!(draw(&mut v, &Board::default()).0, Action::AddAccount);
            }
        }
    }

    #[test]
    fn reusable_surface_matches_a_fresh_frame_after_inspection_and_resize() {
        let b = board();
        let mut view = View::new(Some(3), false);
        view.update(Some(&b));
        let at = 1_790_000_000;
        let mut renderer = Renderer::default();
        for (size, scale, glass) in [
            ([440, 526], 1., false),
            ([660, 789], 1.5, true),
            ([440, 526], 1., true),
        ] {
            let expected = render(&mut view, Some(&b), at, size, scale, glass).unwrap();
            renderer
                .render(&mut view, Some(&b), at, size, scale, glass)
                .unwrap();
            let storage = renderer.pixels.as_ptr();
            assert!(restored_frame(&expected, &renderer.pixels, size[0], scale));
            for x in [95., 160., 245., 392.] {
                view.move_pointer([x, 335.]);
                renderer
                    .render(&mut view, Some(&b), at, size, scale, glass)
                    .unwrap();
                assert_eq!(storage, renderer.pixels.as_ptr());
                assert!(renderer.pixels != expected);
                view.leave();
                renderer
                    .render(&mut view, Some(&b), at, size, scale, glass)
                    .unwrap();
                assert!(restored_frame(&expected, &renderer.pixels, size[0], scale));
            }
        }
    }

    #[test]
    fn unlimited_and_metered_quotas_render_without_fake_rails() {
        let mut b = board();
        let e = &mut b.entries[2];
        e.provider = "GitHub Copilot";
        e.mark = agentmochi_core::summary::provider_mark(
            agentmochi_core::model::Provider::GithubCopilot,
        );
        e.series = vec![
            Series {
                label: "premium_interactions".into(),
                unit: "%".into(),
                unlimited: true,
                ..Default::default()
            },
            Series {
                label: "completions".into(),
                unit: "%".into(),
                value: Some("27.5".into()),
                reset: Some(1_790_038_000),
                ..Default::default()
            },
        ];
        for en in [false, true] {
            let mut view = View::new(Some(3), en);
            view.update(Some(&b));
            let size = [440, 526];
            let d = render(&mut view, Some(&b), 1_790_000_000, size, 1., false).unwrap();
            save(if en { "limits-en" } else { "limits-zh" }, size, &d);
            // The first row has no percentage rail. The second has one.
            let rgb = |y: usize| &d[(440 * y + 38) * 4..(440 * y + 38) * 4 + 3];
            assert_eq!(rgb(183), [255, 255, 255]);
            assert_ne!(rgb(243), [255, 255, 255]);
        }
    }

    #[test]
    fn stale_long_and_duplicate_accounts_at_desktop_scales() {
        let mut board = board();
        let at = 1_790_000_000;
        let e = &mut board.entries[2];
        e.alias = "An unusually long account name 工作账号 ".repeat(2);
        e.stale = true;
        e.series[1].reset = Some(at);
        e.series[0].value = Some("0".into());
        board.entries[0].provider = "Claude Code";
        board.entries[0].mark = "CL";
        board.entries[1].urgent = true;
        for en in [false, true] {
            let mut v = View::new(Some(3), en);
            v.update(Some(&board));
            let dim = [440, 526];
            let d = render(&mut v, Some(&board), at, dim, 1., false).unwrap();
            save(if en { "edge-en" } else { "edge-zh" }, dim, &d);
            click(&mut v, [120., 74.]);
            v.update(Some(&board));
            let b = render(&mut v, Some(&board), at, dim, 1., false).unwrap();
            assert_ne!(b, d);
        }
    }
}
