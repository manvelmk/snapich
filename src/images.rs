//! Reading saved captures with the image decoders built into Windows.

use crate::library_model::fit;
use std::path::Path;
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// Top-down 32-bit BGR pixels.
pub struct Decoded {
    pub w: u32,
    pub h: u32,
    pub bgr: Vec<u8>,
}

/// Decodes an image, scaled down to fit `max` if given. The thread must have initialized COM.
pub fn decode(path: &Path, max: Option<(u32, u32)>) -> Result<Decoded> {
    // Read first rather than letting the decoder keep the file open, which would block deleting it.
    let bytes = std::fs::read(path).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(&bytes)?;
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
