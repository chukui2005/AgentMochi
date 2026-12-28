//! The taskbar tip is a passive, click-through layered window. Its bitmap is
//! measured and rendered once per change. No font, DC, timer or renderer stays
//! alive while the pointer is parked on the ring.
use super::*;
use crate::interact::TipLine;
use agentmochi_ui::palette;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DT_CALCRECT, DT_RIGHT, DeleteDC, FW_NORMAL,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE;

#[derive(PartialEq, Eq)]
struct Frame {
    anchor: Rect,
    screen: Rect,
    dpi: u32,
    lines: Vec<TipLine>,
}

pub(super) struct Tooltip {
    pub(super) hwnd: HWND,
    shown: RefCell<Option<Frame>>,
}

impl Tooltip {
    pub(super) fn create() -> Option<Rc<Self>> {
        let module = unsafe { GetModuleHandleW(null()) };
        if module.is_null() {
            return None;
        }
        let class_name = wide(TIP_CLASS_NAME);
        let window_name = wide(TIP_WINDOW_TITLE);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tip_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: module,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        let _ = unsafe { RegisterClassExW(&class) };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class_name.as_ptr(),
                window_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        Some(Rc::new(Self {
            hwnd,
            shown: RefCell::new(None),
        }))
    }

    pub(super) fn show(&self, anchor: Rect, lines: Vec<TipLine>, dpi: u32, screen: Rect) {
        let frame = Frame {
            anchor,
            screen,
            dpi,
            lines,
        };
        if self.shown.borrow().as_ref() == Some(&frame) {
            return;
        }
        if frame.lines.is_empty() || !frame.present(self.hwnd) {
            self.hide();
            return;
        }
        self.shown.replace(Some(frame));
        unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
    }

    pub(super) fn hide(&self) {
        if self.shown.take().is_some() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub(super) fn destroy(&self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

unsafe extern "system" fn tip_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_CLOSE => 0,
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn position(anchor: Rect, (w, h): (i32, i32), screen: Rect) -> Rect {
    // The transparent shadow margin also separates the card from the taskbar.
    let x = (anchor.left + (anchor.width() - w) / 2)
        .clamp(screen.left, (screen.right - w).max(screen.left));
    let y = if anchor.top - h >= screen.top {
        anchor.top - h
    } else {
        anchor
            .bottom
            .clamp(screen.top, (screen.bottom - h).max(screen.top))
    };
    Rect::new(x, y, x + w, y + h)
}

struct Fonts {
    body: HFONT,
    strong: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for font in [self.body, self.strong] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}

const TEXT_FLAGS: u32 = DT_NOPREFIX | DT_SINGLELINE;

fn measure(dc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut rect = RECT::default();
    let text = wide(text);
    unsafe {
        let old = SelectObject(dc, font);
        DrawTextW(dc, text.as_ptr(), -1, &mut rect, TEXT_FLAGS | DT_CALCRECT);
        SelectObject(dc, old);
    }
    rect.right + 1
}

struct Layout {
    width: i32,
    height: i32,
    shadow: i32,
    gap: i32,
    left: i32,
    top: i32,
    line: i32,
    divider: i32,
    columns: [i32; 3],
}

impl Layout {
    fn new(dpi: u32, lines: &[TipLine], width: impl Fn(bool, &str) -> i32) -> Self {
        let shadow = scale(6, dpi);
        let gap = scale(14, dpi);
        let left = shadow + scale(12, dpi);
        let top = shadow + scale(if lines.len() == 1 { 5 } else { 8 }, dpi);
        let line = scale(if lines.len() == 1 { 20 } else { 22 }, dpi);
        let mut columns = [0; 3];
        let mut widest = 0;
        for l in lines {
            let measured = [
                width(l.heading && lines.len() > 1, &l.label),
                width(true, &l.value),
                width(false, &l.note),
            ];
            if l.heading {
                widest = widest.max(total_width(measured, gap));
            } else {
                for (c, w) in columns.iter_mut().zip(measured) {
                    *c = (*c).max(w);
                }
            }
        }
        let width = widest.max(total_width(columns, gap)) + left * 2;
        // Separate a single account from its readings. Merged account lists
        // and one-line balances have no subheader.
        let divider = if lines.first().is_some_and(|l| l.heading)
            && lines
                .get(1)
                .is_some_and(|l| !l.heading && !l.value.is_empty())
        {
            scale(8, dpi)
        } else {
            0
        };
        Self {
            width,
            height: top * 2 + line * lines.len() as i32 + divider,
            divider,
            shadow,
            gap,
            left,
            top,
            line,
            columns,
        }
    }
    fn row_y(&self, i: i32) -> i32 {
        self.top + self.line * i + if i > 0 { self.divider } else { 0 }
    }

    fn reading_columns(&self, w: i32) -> [(i32, i32); 3] {
        let left = self.left;
        let end = (w - left).max(left);
        let [label, value, note] = self.columns;
        // Keep numeric columns aligned even when one row has no reset time.
        // On narrow work areas truncate the note before the current reading.
        let label_end = (left + label).min((end - self.gap - value).max(left));
        let value_start = if label_end > left {
            label_end + self.gap
        } else {
            left
        }
        .min(end);
        let value_end = if note > 0 {
            (value_start + value).min(end)
        } else {
            end
        };
        [
            (left, label_end),
            (value_start, value_end),
            ((value_end + self.gap).min(end), end),
        ]
    }
}

fn total_width(columns: [i32; 3], gap: i32) -> i32 {
    let count = columns.iter().filter(|&&w| w > 0).count() as i32;
    columns.iter().sum::<i32>() + gap * (count - 1).max(0)
}

fn color(v: u32) -> u32 {
    rgb(v >> 16, v >> 8 & 255, v & 255)
}

impl Frame {
    fn present(&self, hwnd: HWND) -> bool {
        let height = scale(13, self.dpi);
        let fonts = unsafe {
            Fonts {
                body: create_font(height, FW_NORMAL),
                strong: create_font(height, FW_SEMIBOLD),
            }
        };
        if fonts.body.is_null() || fonts.strong.is_null() {
            return false;
        }
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return false;
        }
        let layout = Layout::new(self.dpi, &self.lines, |bold, text| {
            measure(dc, if bold { fonts.strong } else { fonts.body }, text)
        });
        unsafe { DeleteDC(dc) };
        let w = layout.width.min(self.screen.width());
        let h = layout.height.min(self.screen.height());
        let pos = position(self.anchor, (w, h), self.screen);
        if unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                pos.left,
                pos.top,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSIZE,
            )
        } == 0
        {
            return false;
        }
        let contrast = crate::glass::contrast();
        crate::character_window::present_gdi(
            hwnd,
            w,
            h,
            |dc| self.draw(dc, &fonts, &layout, w, contrast),
            |pixels| {
                finish(
                    pixels,
                    w,
                    h,
                    layout.shadow,
                    scale(palette::CARD_RADIUS.into(), self.dpi),
                    contrast,
                )
            },
        )
    }

    fn draw(&self, dc: HDC, fonts: &Fonts, layout: &Layout, w: i32, contrast: bool) {
        let ink = color(palette::TEXT);
        let detail = if contrast {
            ink
        } else {
            color(palette::SECONDARY)
        };
        unsafe { fill_solid(dc, Rect::new(0, 0, w, layout.height), color(palette::CARD)) };
        if layout.divider > 0 && w > 2 * layout.left {
            let y = layout.row_y(1) - layout.divider / 2;
            unsafe {
                fill_solid(
                    dc,
                    Rect::new(layout.left, y, w - layout.left, y + 1),
                    if contrast {
                        ink
                    } else {
                        color(palette::BORDER)
                    },
                );
            }
        }
        for (i, l) in self.lines.iter().enumerate() {
            let y = layout.row_y(i as i32);
            let draw = |x, right, text: &str, font, fg, align| {
                if x < right && !text.is_empty() {
                    unsafe {
                        draw_text(
                            dc,
                            font,
                            Rect::new(x, y, right, y + layout.line),
                            text,
                            fg,
                            TEXT_FLAGS | DT_VCENTER | DT_END_ELLIPSIS | align,
                        )
                    }
                }
            };
            let left = layout.left;
            let mut end = w - left;
            if l.heading {
                if !l.note.is_empty() {
                    let start = end - measure(dc, fonts.body, &l.note);
                    draw(start.max(left), end, &l.note, fonts.body, detail, DT_RIGHT);
                    end = start - layout.gap;
                }
                if !l.value.is_empty() {
                    let start = end - measure(dc, fonts.strong, &l.value);
                    draw(start.max(left), end, &l.value, fonts.strong, ink, DT_RIGHT);
                    end = start - layout.gap;
                }
                let font = if self.lines.len() > 1 {
                    fonts.strong
                } else {
                    fonts.body
                };
                draw(left, end, &l.label, font, ink, DT_LEFT);
            } else {
                let [(a, b), (c, d), (e, f)] = layout.reading_columns(w);
                draw(a, b, &l.label, fonts.body, detail, DT_LEFT);
                draw(c, d, &l.value, fonts.strong, ink, DT_RIGHT);
                draw(e, f, &l.note, fonts.body, detail, DT_RIGHT);
            }
        }
    }
}

// Round only the edges; preserve GDI's glyph coverage against the white paper.
// Composite a one-pixel outline and a faint shadow into premultiplied BGRA.
fn finish(pixels: &mut [u8], w: i32, h: i32, pad: i32, radius: i32, contrast: bool) {
    let border = if contrast {
        palette::TEXT
    } else {
        palette::BORDER
    }
    .to_le_bytes();
    let shadow = palette::TEXT.to_le_bytes();
    let inset = pad + radius;
    for (y, row) in pixels.chunks_exact_mut(w as usize * 4).enumerate() {
        let dy = (inset - y.min(h as usize - 1 - y) as i32).max(0) as f32;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = (inset - x.min(w as usize - 1 - x) as i32).max(0) as f32;
            let d =
                ((dx - 0.5).max(0.).powi(2) + (dy - 0.5).max(0.).powi(2)).sqrt() - radius as f32;
            if d <= -1.5 {
                p[3] = 255;
                continue;
            }
            let coverage = (0.5 - d).clamp(0., 1.);
            let edge = (-0.5 - d).clamp(0., 1.);
            let shade = if contrast {
                0.
            } else {
                0.13 * (1. - d.max(0.) / pad as f32).max(0.).powi(2) * (1. - coverage)
            };
            for c in 0..3 {
                let solid = border[c] as f32 * (1. - edge) + p[c] as f32 * edge;
                p[c] = (coverage * solid + shade * shadow[c] as f32).round() as u8;
            }
            p[3] = ((coverage + shade) * 255.).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_columns_scale_without_consuming_the_heading_or_screen_edge() {
        let lines = [
            TipLine {
                heading: true,
                label: "Claude Code".into(),
                ..Default::default()
            },
            TipLine {
                heading: false,
                label: "5h".into(),
                value: "0% left".into(),
                note: "Resets in 20m".into(),
            },
            TipLine {
                heading: false,
                label: "7d".into(),
                value: "100% left".into(),
                note: "Resets in 3d".into(),
            },
        ];
        for dpi in [96, 120, 144, 192] {
            let char_width = scale(7, dpi);
            let layout = Layout::new(dpi, &lines, |_, s| s.len() as i32 * char_width);
            assert_eq!(
                layout.columns,
                [2 * char_width, 9 * char_width, 13 * char_width]
            );
            assert_eq!(
                layout.width,
                layout.left * 2 + 24 * char_width + layout.gap * 2
            );
            assert_eq!(
                layout.height,
                2 * layout.top + 3 * layout.line + scale(8, dpi)
            );
            for w in [layout.width, layout.width / 2, layout.width / 3] {
                let [(a, b), (c, d), (e, f)] = layout.reading_columns(w);
                assert!(a <= b && b <= c && c <= d && d <= e && e <= f);
                assert_eq!(d - c, layout.columns[1].min(w - 2 * layout.left));
                assert_eq!(f, w - layout.left);
            }
            let empty = Layout::new(
                dpi,
                &[TipLine {
                    heading: true,
                    label: "AgentMochi".into(),
                    ..Default::default()
                }],
                |_, s| s.len() as i32 * char_width,
            );
            assert_eq!(empty.width, empty.left * 2 + 10 * char_width);
            assert_eq!(empty.divider, 0);
            let screen = Rect::new(0, 0, 1920, 1080);
            let size = (layout.width, layout.height);
            let above = position(Rect::new(952, 1008, 988, 1080), size, screen);
            assert_eq!(above.bottom, 1008);
            assert!((above.left + above.right - 1940).abs() <= 1);
            let below = position(Rect::new(0, 0, 36, 72), size, screen);
            assert_eq!((below.left, below.top), (0, 72));
            let edge = position(Rect::new(1890, 1008, 1920, 1080), size, screen);
            assert_eq!(edge.right, 1920);
            assert!(screen.contains(edge));
        }
    }

    #[test]
    fn light_paper_is_opaque_inside_with_a_transparent_perimeter() {
        for contrast in [false, true] {
            let mut pixels = vec![255u8; 4 * 100 * 42];
            finish(&mut pixels, 100, 42, 6, 8, contrast);
            let p = pixels.as_chunks::<4>().0;
            assert_eq!(p[0], [0; 4]);
            assert_eq!(p[21 * 100 + 50], [255; 4]);
            assert_eq!(p[6 * 100 + 50][3], 255);
            assert_eq!(
                p[6 * 100 + 50][0],
                if contrast {
                    palette::TEXT
                } else {
                    palette::BORDER
                } as u8
            );
            assert!(p.iter().all(|q| q[..3].iter().all(|&v| v <= q[3])));
            assert_eq!(p[4 * 100 + 50][3] > 0, !contrast);
        }
    }

    #[test]
    #[ignore = "Uses Windows fonts and a hidden layered window. No pointer or taskbar required."]
    fn desktop_hover_card_text_and_edges_at_four_scales() {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        let tip = Tooltip::create().unwrap();
        let sample = |heading, label: &str, value: &str, note: &str| TipLine {
            heading,
            label: label.into(),
            value: value.into(),
            note: note.into(),
        };
        let cases = [
            ("empty", vec![sample(true, "AgentMochi", "", "")]),
            (
                "balance",
                vec![sample(true, "DeepSeek", "余额  ¥63.82", "")],
            ),
            ("stale", vec![sample(true, "DeepSeek", "", "数据已过期")]),
            (
                "windows",
                vec![
                    sample(true, "Claude Code", "", ""),
                    sample(false, "5 小时", "剩余 72%", "2 小时 15 分钟后重置"),
                    sample(false, "7 天", "剩余 49%", "3 天 6 小时后重置"),
                ],
            ),
            (
                "warning",
                vec![
                    sample(true, "Claude Code", "", "警告"),
                    sample(false, "5 小时", "剩余 15%", "2 小时 15 分钟后重置"),
                    sample(false, "7 天", "剩余 49%", "3 天 6 小时后重置"),
                ],
            ),
            (
                "english",
                vec![
                    sample(true, "Claude Code", "", "warning"),
                    sample(false, "5h", "15% left", "Resets in 2h 15m"),
                    sample(false, "7d", "49% left", "Resets in 3d 6h"),
                ],
            ),
        ];
        let dir = std::env::var_os("MOCHI_TEST_FRAMES").map(std::path::PathBuf::from);
        for dpi in [96, 120, 144, 192] {
            let height = scale(13, dpi);
            let fonts = unsafe {
                Fonts {
                    body: create_font(height, FW_NORMAL),
                    strong: create_font(height, FW_SEMIBOLD),
                }
            };
            let dc = unsafe { CreateCompatibleDC(null_mut()) };
            assert!(!dc.is_null() && !fonts.body.is_null() && !fonts.strong.is_null());
            for (name, lines) in &cases {
                let frame = Frame {
                    anchor: Rect::new(1160, 720, 1200, 760),
                    screen: Rect::new(0, 0, 1280, 768),
                    dpi,
                    lines: lines.clone(),
                };
                let l = Layout::new(dpi, lines, |bold, s| {
                    measure(dc, if bold { fonts.strong } else { fonts.body }, s)
                });
                let (w, h) = (l.width, l.height);
                assert!(w < scale(360, dpi) && w > 2 * l.left);
                assert!(crate::character_window::present_gdi(
                    tip.hwnd,
                    w,
                    h,
                    |dc| frame.draw(dc, &fonts, &l, w, false),
                    |data| {
                        finish(
                            data,
                            w,
                            h,
                            l.shadow,
                            scale(palette::CARD_RADIUS.into(), dpi),
                            false,
                        );
                        let rows = data.as_chunks::<4>().0;
                        let at = |x: i32, y: i32| rows[(y * w + x) as usize];
                        assert_eq!(at(0, 0), [0; 4]);
                        for n in 0..lines.len() as i32 {
                            let y = l.row_y(n);
                            let text = |left: i32, right: i32| {
                                (y..y + l.line).any(|v| (left..right).any(|x| at(x, v)[2] < 160))
                            };
                            assert!(text(l.left, w - l.left));
                            if n != 0 {
                                let [a, b, _] = l.columns;
                                let x = l.left + a + l.gap;
                                assert!(
                                    text(l.left, l.left + a)
                                        && text(x, x + b)
                                        && text(x + b + l.gap, w - l.left)
                                );
                            }
                        }
                        if let Some(dir) = &dir {
                            std::fs::write(dir.join(format!("tip-{name}-{dpi}-{w}-{h}.raw")), data)
                                .unwrap();
                        }
                    }
                ));
                assert_eq!(unsafe { IsWindowVisible(tip.hwnd) }, 0);
            }
            unsafe { DeleteDC(dc) };
        }
        tip.destroy();
    }
}
