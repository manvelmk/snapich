//! Pictures of the screen, taken with GDI.

use windows::core::Result;
use windows::Win32::Graphics::Gdi::*;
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

/// Captures into a bitmap that is there already, at its size.
pub fn gdi_into(img: &Bitmap, x: i32, y: i32) -> Result<()> {
    unsafe {
        let screen = GetDC(None);
        let r = BitBlt(img.dc, 0, 0, img.w, img.h, Some(screen), x, y, SRCCOPY);
        ReleaseDC(None, screen);
        let _ = GdiFlush();
        r
    }
}
