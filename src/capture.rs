//! Screen capture. The app uses GDI; the other methods are here to be measured against it.

use std::time::{Duration, Instant};
use windows::core::{Error, Interface, Result};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A top-down 32-bit bitmap that GDI can draw with and we can read directly.
pub struct Bitmap {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
}

impl Bitmap {
    pub fn new(w: i32, h: i32) -> Result<Bitmap> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bmp.into());
            Ok(Bitmap { dc, bmp, old, bits: bits.cast(), w, h })
        }
    }
    pub fn bytes(&self) -> &[u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, self.w as usize * self.h as usize * 4)
        }
    }
    pub fn pixels(&self) -> &[u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits.cast(), self.w as usize * self.h as usize)
        }
    }
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits.cast(), self.w as usize * self.h as usize)
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Position and size of the whole desktop across all monitors.
pub fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// Captures a desktop area with GDI. No border, works on every Windows version.
pub fn gdi(x: i32, y: i32, w: i32, h: i32) -> Result<Bitmap> {
    unsafe {
        let img = Bitmap::new(w, h)?;
        let screen = GetDC(None);
        let r = BitBlt(img.dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY);
        ReleaseDC(None, screen);
        r?;
        let _ = GdiFlush();
        Ok(img)
    }
}

/// How long the picture takes when the memory for it is already there: the floor for GDI.
pub fn gdi_into(img: &Bitmap, x: i32, y: i32) -> Result<()> {
    unsafe {
        let screen = GetDC(None);
        let r = BitBlt(img.dc, 0, 0, img.w, img.h, Some(screen), x, y, SRCCOPY);
        ReleaseDC(None, screen);
        let _ = GdiFlush();
        r
    }
}

/// A D3D device on the graphics adapter that drives the first active monitor.
pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutput1,
    monitor: HMONITOR,
    pub adapter: String,
}

/// What a GPU capture produced: its size, and whether any pixel was not black.
pub struct GpuFrame {
    pub w: u32,
    pub h: u32,
    pub has_content: bool,
}

impl Gpu {
    pub fn new() -> Result<Gpu> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut i = 0;
            loop {
                let adapter = factory.EnumAdapters1(i)?; // errors once adapters run out
                i += 1;
                let Ok(output) = adapter.EnumOutputs(0) else { continue };
                let name = adapter.GetDesc1()?.Description;
                let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                let (mut device, mut context) = (None, None);
                D3D11CreateDevice(
                    &adapter.cast::<IDXGIAdapter>()?,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
                return Ok(Gpu {
                    device: device.unwrap(),
                    context: context.unwrap(),
                    monitor: output.GetDesc()?.Monitor,
                    output: output.cast()?,
                    adapter: String::from_utf16_lossy(&name[..len]),
                });
            }
        }
    }

    /// Copies a GPU texture into memory we can read, as a real capture would have to.
    fn read_back(&self, tex: &ID3D11Texture2D) -> Result<GpuFrame> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            d.MiscFlags = 0;
            d.MipLevels = 1;
            d.ArraySize = 1;
            let mut staging = None;
            self.device.CreateTexture2D(&d, None, Some(&mut staging))?;
            let staging = staging.unwrap();
            self.context.CopyResource(&staging, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut out = vec![0u8; (d.Width * d.Height * 4) as usize];
            for (y, row) in out.chunks_exact_mut(d.Width as usize * 4).enumerate() {
                let src = (m.pData as *const u8).add(y * m.RowPitch as usize);
                std::ptr::copy_nonoverlapping(src, row.as_mut_ptr(), row.len());
            }
            self.context.Unmap(&staging, 0);
            let has_content = out.chunks_exact(4).any(|p| p[0] | p[1] | p[2] != 0);
            Ok(GpuFrame { w: d.Width, h: d.Height, has_content })
        }
    }

    /// Desktop Duplication: one monitor, no border, Windows 8 and later.
    pub fn duplication(&self) -> Result<GpuFrame> {
        unsafe {
            let dup = self.output.DuplicateOutput(&self.device)?;
            let end = Instant::now() + Duration::from_millis(500);
            loop {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut res = None;
                match dup.AcquireNextFrame(100, &mut info, &mut res) {
                    // A zero present time means only the mouse moved: no picture yet.
                    Ok(()) if info.LastPresentTime == 0 && Instant::now() < end => {
                        dup.ReleaseFrame()?;
                    }
                    Ok(()) => {
                        let frame = self.read_back(&res.unwrap().cast()?);
                        let _ = dup.ReleaseFrame();
                        return frame;
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT && Instant::now() < end => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }

    /// Windows Graphics Capture: one monitor, may flash a yellow border.
    pub fn graphics_capture(&self) -> Result<GpuFrame> {
        unsafe {
            let interop =
                windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForMonitor(self.monitor)?;
            let dxgi: IDXGIDevice = self.device.cast()?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                1,
                item.Size()?,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            session.StartCapture()?;
            let end = Instant::now() + Duration::from_millis(1000);
            let result = loop {
                if let Ok(frame) = pool.TryGetNextFrame() {
                    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                    break self.read_back(&access.GetInterface::<ID3D11Texture2D>()?);
                }
                if Instant::now() > end {
                    break Err(Error::new(DXGI_ERROR_WAIT_TIMEOUT, "no frame arrived"));
                }
                std::thread::sleep(Duration::from_micros(200));
            };
            let _ = session.Close();
            let _ = pool.Close();
            result
        }
    }
}
