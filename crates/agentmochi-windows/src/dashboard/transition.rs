//! Fade the previous, already rendered frame over the new one. The underlying
//! HWND always contains the final pixels, including when D3D is unavailable.
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            DirectComposition::*,
            Dxgi::{Common::*, IDXGIDevice, IDXGISurface},
        },
    },
    core::{Interface, Result},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

pub(super) struct Transition {
    device: IDCompositionDevice,
    target: IDCompositionTarget,
    context: ID3D11DeviceContext,
}
impl Transition {
    pub fn enabled() -> bool {
        let mut enabled = 0i32;
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut enabled as *mut i32).cast(),
                0,
            ) != 0
                && enabled != 0
        }
    }
    pub fn new(hwnd: windows_sys::Win32::Foundation::HWND) -> Result<Self> {
        unsafe {
            let (mut gpu, mut ctx) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut gpu),
                None,
                Some(&mut ctx),
            )?;
            let dxgi: IDXGIDevice = gpu.ok_or(E_FAIL)?.cast()?;
            let device: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = device.CreateTargetForHwnd(HWND(hwnd), true)?;
            Ok(Self {
                device,
                target,
                context: ctx.ok_or(E_FAIL)?,
            })
        }
    }
    pub fn fade(&self, w: u32, h: u32, bytes: &[u8]) -> Result<()> {
        if w == 0 || h == 0 || w > 16384 || h > 16384 || bytes.len() != w as usize * h as usize * 4
        {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            let surface = self.device.CreateSurface(
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            let mut offset = POINT::default();
            let region: IDXGISurface = surface.BeginDraw(None, &mut offset)?;
            let texture = region.cast::<ID3D11Texture2D>();
            if let Ok(tex) = &texture {
                let left = offset.x as u32;
                let top = offset.y as u32;
                let rect = D3D11_BOX {
                    left,
                    top,
                    right: left + w,
                    bottom: top + h,
                    front: 0,
                    back: 1,
                };
                self.context.UpdateSubresource(
                    tex,
                    0,
                    Some(&rect),
                    bytes.as_ptr().cast(),
                    w * 4,
                    0,
                );
            }
            surface.EndDraw()?;
            texture?;
            let visual = self.device.CreateVisual()?;
            visual.SetContent(&surface)?;
            let opacity = self.device.CreateAnimation()?;
            opacity.AddCubic(0., 1., -20., 100., 0.)?;
            opacity.End(0.1, 0.)?;
            let effect = self.device.CreateEffectGroup()?;
            effect.SetOpacity(&opacity)?;
            visual.SetEffect(&effect)?;
            self.target.SetRoot(&visual)?;
            self.device.Commit()
        }
    }
}
