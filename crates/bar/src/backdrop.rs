//! Live picture of an animated wallpaper (Wallpaper Engine, Lively...), for the glass to blur and
//! refract. Only the desktop's own window is captured, never the screen or another program's window,
//! and the picture stays on the graphics card.
//!
//! Windows sends a frame when the wallpaper changes: a paused one costs nothing.

use windows::core::{factory, w, Interface, Result};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, PostMessageW};

/// At most about 30 pictures per second: a blurred wallpaper does not need more.
const INTERVAL: TimeSpan = TimeSpan { Duration: 330_000 };

pub struct Backdrop {
    context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// The part behind the bar.
    pub strip: ID3D11Texture2D,
    /// Where that part is in the desktop's window.
    part: D3D11_BOX,
}

impl Backdrop {
    /// `area` is in screen px. `listener` gets `message` when there is a new picture.
    pub fn start(d3d: &ID3D11Device, area: RECT, listener: HWND, message: u32) -> Result<Self> {
        unsafe {
            let desktop = FindWindowW(w!("Progman"), None)?;
            let mut r = RECT::default();
            GetWindowRect(desktop, &mut r)?;

            let device: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&d3d.cast::<IDXGIDevice>()?)?.cast()?;
            let item: GraphicsCaptureItem =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(desktop)?;
            let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, format, 1, item.Size()?)?;
            let window = listener.0 as isize;
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(0), LPARAM(0));
                Ok(())
            }))?;
            let session = pool.CreateCaptureSession(&item)?;
            // Without this Windows frames the whole desktop in yellow: better no picture at all.
            session.SetIsBorderRequired(false)?;
            session.SetIsCursorCaptureEnabled(false)?;
            // Not in every Windows 11; without it frames just come more often.
            let _ = session.SetMinUpdateInterval(INTERVAL);

            let desc = D3D11_TEXTURE2D_DESC {
                Width: (area.right - area.left) as u32,
                Height: (area.bottom - area.top) as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut strip = None;
            d3d.CreateTexture2D(&desc, None, Some(&mut strip))?;
            let part = D3D11_BOX {
                left: (area.left - r.left).max(0) as u32,
                top: (area.top - r.top).max(0) as u32,
                front: 0,
                right: (area.right - r.left).max(0) as u32,
                bottom: (area.bottom - r.top).max(0) as u32,
                back: 1,
            };
            session.StartCapture()?;
            let strip = strip.expect("CreateTexture2D succeeded");
            Ok(Self { context: d3d.GetImmediateContext()?, pool, session, strip, part })
        }
    }

    /// Copy the newest picture into `strip`. `false` when there is none.
    pub fn take(&self) -> bool {
        let mut got = false;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            let copy = || -> Result<()> {
                unsafe {
                    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                    let picture: ID3D11Texture2D = access.GetInterface()?;
                    let part = Some(&self.part as *const _);
                    self.context.CopySubresourceRegion(&self.strip, 0, 0, 0, 0, &picture, 0, part);
                }
                Ok(())
            };
            got |= copy().is_ok();
            // The pool holds a single picture: it must be given back to receive the next one.
            let _ = frame.Close();
        }
        got
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
