//! Reading saved captures with the image decoders built into Windows.

use crate::library_model::{fit, mp4_seconds};
use std::path::Path;
use windows::core::{Error, Result};
use windows::core::HSTRING;
use windows::Win32::Foundation::{E_FAIL, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY};

/// Top-down 32-bit BGR pixels.
pub struct Decoded {
    pub w: u32,
    pub h: u32,
    pub bgr: Vec<u8>,
}

/// Decodes an image, scaled down to fit `max` if given. The thread must have initialized COM.
pub fn decode(path: &Path, max: Option<(u32, u32)>) -> Result<Decoded> {
    // Read first rather than letting the decoder keep the file open, which would block deleting it.
    decode_bytes(&std::fs::read(path).map_err(|e| Error::new(E_FAIL, e.to_string()))?, max)
}

/// Decodes an image file that is already in memory.
pub fn decode_bytes(bytes: &[u8], max: Option<(u32, u32)>) -> Result<Decoded> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder =
            factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 {
            return Err(Error::new(E_FAIL, "the image is empty"));
        }
        let (sw, sh) = max.map_or((w, h), |(mw, mh)| fit(w, h, mw, mh));
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGR,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bgr = vec![0; sw as usize * sh as usize * 4];
        converter.CopyPixels(std::ptr::null(), sw * 4, &mut bgr)?;
        Ok(Decoded { w: sw, h: sh, bgr })
    }
}

/// The length of a video in seconds.
pub fn length(path: &Path) -> Option<f64> {
    mp4_seconds(&mut std::fs::File::open(path).ok()?)
}

pub fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
}

/// A small version of a capture that fits `max`. For video this is the picture Explorer shows.
pub fn thumbnail(path: &Path, max: (u32, u32)) -> Result<Decoded> {
    if !is_video(path) {
        return decode(path, Some(max));
    }
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let bmp = item.GetImage(SIZE { cx: max.0 as i32, cy: max.1 as i32 }, SIIGBF_THUMBNAILONLY)?;
        let mut size = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some((&raw mut size).cast()));
        let (w, h) = (size.bmWidth, size.bmHeight.abs());
        let mut info = BITMAPINFO {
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
        let mut bgr = vec![0u8; w as usize * h as usize * 4];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, bmp, 0, h as u32, Some(bgr.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bmp.into());
        if rows == 0 {
            return Err(Error::new(E_FAIL, "the picture could not be read"));
        }
        Ok(Decoded { w: w as u32, h: h as u32, bgr })
    }
}
