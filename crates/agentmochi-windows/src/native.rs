//! The open popup owns one Direct2D surface. Tray icons still use one-off surfaces.
use std::ptr::null;
use windows::{
    Win32::{
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Imaging::*,
        },
        System::Com::*,
    },
    core::{HSTRING, Result},
};
type Point = windows_numerics::Vector2;
pub type Box2 = [f32; 4];
fn rect([x, y, w, h]: Box2) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn color(v: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |s: u32| ((v >> s) & 255) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a,
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
pub struct Canvas {
    target: ID2D1RenderTarget,
    write: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
}
/// A WIC target can be reused after EndDraw. Keep the COM guard last so
/// the target and bitmap are released before the apartment is uninitialized.
pub struct Raster {
    size: [u32; 2],
    scale: f32,
    canvas: Canvas,
    bitmap: IWICBitmap,
    _apartment: Option<Apartment>,
}
impl Raster {
    pub fn new([w, h]: [u32; 2], scale: f32) -> Result<Self> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // An MTA already initialized by the host is also suitable for WIC.
            let _guard = hr.is_ok().then(|| Apartment);
            if hr != windows::Win32::Foundation::RPC_E_CHANGED_MODE {
                hr.ok()?
            }
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap =
                wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateWicBitmapRenderTarget(
                &bitmap,
                &D2D1_RENDER_TARGET_PROPERTIES {
                    dpiX: 96. * scale,
                    dpiY: 96. * scale,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    ..Default::default()
                },
            )?;
            let canvas = Canvas {
                brush: target.CreateSolidColorBrush(&color(0, 1.), None)?,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target,
            };
            canvas
                .target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Self {
                size: [w, h],
                scale,
                canvas,
                bitmap,
                _apartment: _guard,
            })
        }
    }
    pub fn matches(&self, size: [u32; 2], scale: f32) -> bool {
        self.size == size && self.scale == scale
    }
    pub fn draw(
        &mut self,
        out: &mut Vec<u8>,
        draw: impl FnOnce(&Canvas) -> Result<()>,
    ) -> Result<()> {
        let canvas = &self.canvas;
        let [w, h] = self.size;
        unsafe {
            canvas.target.BeginDraw();
            canvas.target.Clear(Some(&color(0, 0.)));
            let result = draw(canvas);
            canvas.target.EndDraw(None, None)?;
            result?;
            out.resize(w as usize * h as usize * 4, 0);
            self.bitmap.CopyPixels(null(), w * 4, out)
        }
    }
}
pub fn paint(
    w: u32,
    h: u32,
    scale: f32,
    draw: impl FnOnce(&Canvas) -> Result<()>,
) -> Result<Vec<u8>> {
    let mut pixels = vec![];
    Raster::new([w, h], scale)?.draw(&mut pixels, draw)?;
    Ok(pixels)
}
impl Canvas {
    fn ink(&self, c: u32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(c, 1.)) }
        &self.brush
    }
    pub fn tint(&self, b: Box2, r: f32, c: u32, alpha: f32) {
        unsafe {
            self.brush.SetColor(&color(c, alpha));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(b),
                    radiusX: r,
                    radiusY: r,
                },
                &self.brush,
            );
        }
    }
    pub fn fill(&self, b: Box2, r: f32, c: u32) {
        unsafe {
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(b),
                    radiusX: r,
                    radiusY: r,
                },
                self.ink(c),
            )
        }
    }
    pub fn line(&self, a: [f32; 2], b: [f32; 2], w: f32, c: u32) {
        unsafe {
            self.target.DrawLine(
                Point { X: a[0], Y: a[1] },
                Point { X: b[0], Y: b[1] },
                self.ink(c),
                w,
                None,
            )
        }
    }
    fn ramp(&self, b: Box2, c: u32, d: u32) -> Result<ID2D1LinearGradientBrush> {
        unsafe {
            let stops = self.target.CreateGradientStopCollection(
                &[
                    D2D1_GRADIENT_STOP {
                        position: 0.,
                        color: color(c, 1.),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.,
                        color: color(d, 1.),
                    },
                ],
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Point { X: b[0], Y: b[1] },
                    endPoint: Point {
                        X: b[0] + b[2] * 0.3,
                        Y: b[1] + b[3],
                    },
                },
                None,
                &stops,
            )
        }
    }
    pub fn area(&self, points: &[[f32; 2]], top: f32, floor: f32) -> Result<()> {
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return Ok(());
        };
        unsafe {
            let path = self.target.GetFactory()?.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(
                Point {
                    X: first[0],
                    Y: floor,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            for &[x, y] in points {
                sink.AddLine(Point { X: x, Y: y });
            }
            sink.AddLine(Point {
                X: last[0],
                Y: floor,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let brush = self.ramp(
                [0., top, 0., floor - top],
                agentmochi_ui::palette::BORDER,
                agentmochi_ui::palette::CARD,
            )?;
            self.target.FillGeometry(&path, &brush, None);
            Ok(())
        }
    }
    fn format(&self, size: f32, bold: bool) -> Result<IDWriteTextFormat> {
        unsafe {
            self.write.CreateTextFormat(
                &HSTRING::from("Segoe UI"),
                None,
                if bold {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &HSTRING::from("zh-CN"),
            )
        }
    }

    pub fn width(&self, t: &str, size: f32, bold: bool) -> Result<f32> {
        unsafe {
            let fmt = self.format(size, bold)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let layout = self.write.CreateTextLayout(
                &t.encode_utf16().collect::<Vec<_>>(),
                &fmt,
                4096.,
                128.,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(metrics.widthIncludingTrailingWhitespace)
        }
    }
    pub fn mark(&self, b: Box2, mask: &[u8; 96 * 96]) -> Result<()> {
        self.colored_mark(b, mask, agentmochi_ui::palette::TEXT)
    }
    pub fn colored_mark(&self, [x, y, w, _]: Box2, mask: &[u8; 96 * 96], ink: u32) -> Result<()> {
        unsafe {
            let mut dpi = 0.;
            let mut dpi_y = 0.;
            self.target.GetDpi(&mut dpi, &mut dpi_y);
            let scale = dpi / 96.;
            let side = ((w * scale).round() as usize).clamp(1, 96);
            // Average each footprint before drawing at native scale. Linear
            // sampling alone drops thin strokes from the 96-pixel tray masks.
            let mut pixels = Vec::with_capacity(side * side);
            for row in 0..side {
                let top = row * 96 / side;
                let end = (row + 1) * 96 / side;
                for col in 0..side {
                    let start = col * 96 / side;
                    let right = (col + 1) * 96 / side;
                    let mut sum = 0u32;
                    for yy in top..end {
                        sum += mask[yy * 96 + start..yy * 96 + right]
                            .iter()
                            .map(|v| *v as u32)
                            .sum::<u32>();
                    }
                    let a = sum / ((end - top) * (right - start)) as u32;
                    let channel = |shift: u32| ((((ink >> shift) & 255) * a + 127) / 255) as u8;
                    pixels.push([channel(0), channel(8), channel(16), a as u8]);
                }
            }
            let size = D2D_SIZE_U {
                width: side as u32,
                height: side as u32,
            };
            let bitmap = self.target.CreateBitmap(
                size,
                Some(pixels.as_ptr().cast()),
                4 * side as u32,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: self.target.GetPixelFormat(),
                    dpiX: 96.,
                    dpiY: 96.,
                },
            )?;
            let s = side as f32 / scale;
            let dest = rect([
                (x * scale).round() / scale,
                (y * scale).round() / scale,
                s,
                s,
            ]);
            self.target.DrawBitmap(
                &bitmap,
                Some(&dest),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
            );
            Ok(())
        }
    }
    pub fn text(
        &self,
        b: Box2,
        t: impl AsRef<str>,
        size: f32,
        c: u32,
        align: i8,
        bold: bool,
    ) -> Result<()> {
        unsafe {
            let fmt = self.format(size, bold)?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            fmt.SetTextAlignment(match align {
                0 => DWRITE_TEXT_ALIGNMENT_CENTER,
                1 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if t.as_ref().chars().count() as f32 * size > b[2] {
                let sign = self.write.CreateEllipsisTrimmingSign(&fmt)?;
                fmt.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    },
                    &sign,
                )?;
            }
            self.target.DrawText(
                &t.as_ref().encode_utf16().collect::<Vec<_>>(),
                &fmt,
                &rect(b),
                self.ink(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_surface_and_error() {
        let p = paint(32, 32, 1., |c| {
            c.fill([0., 0., 32., 32.], 16., agentmochi_ui::palette::BLUE);
            Ok(())
        })
        .unwrap();
        assert!(
            p.as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3].iter().all(|x| *x <= p[3]))
        );
        assert_eq!(p[3], 0);
        assert!(
            p.as_chunks::<4>()
                .0
                .iter()
                .any(|p| (1..255).contains(&p[3]))
        );
        assert!(
            paint(16, 16, 1., |_| Err(
                windows::Win32::Foundation::E_FAIL.into()
            ))
            .is_err()
        );
    }
}
