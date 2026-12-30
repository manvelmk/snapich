//! Writing MP4 files with Media Foundation, the video system built into Windows.
//!
//! Its libraries are loaded when first needed: "N" editions of Windows come without them, and
//! taking screenshots has to work there too.

use std::ffi::c_void;
use std::path::Path;
use crate::mixer::RATE;
use windows::core::{s, w, Error, Interface, Result, GUID, HRESULT, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// Media Foundation counts time in units of 100 nanoseconds.
pub const SECOND: i64 = 10_000_000;

type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateSized = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateWriter =
    unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateReader = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT;

/// Media Foundation, started for as long as this lives.
pub struct Mf {
    shutdown: unsafe extern "system" fn() -> HRESULT,
    media_type: Create,
    sample: Create,
    buffer: CreateSized,
    attributes: CreateAttributes,
    writer: CreateWriter,
    reader: CreateReader,
}

unsafe fn created<T: Interface>(f: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut p = std::ptr::null_mut();
    f(&mut p).ok()?;
    if p.is_null() {
        return Err(E_POINTER.into());
    }
    Ok(unsafe { T::from_raw(p) })
}

impl Mf {
    pub fn start() -> Result<Mf> {
        let missing = |_| {
            Error::new(E_FAIL, "Windows' Media Feature Pack is missing. Install it from Settings, Optional features.")
        };
        unsafe {
            let plat = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(missing)?;
            let rw = LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(missing)?;
            let get = |lib, name: PCSTR| GetProcAddress(lib, name).ok_or_else(Error::from_thread);
            // Each is cast to the signature documented for the function of that name.
            macro_rules! f {
                ($lib:expr, $name:literal, $t:ty) => {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(get($lib, s!($name))?)
                };
            }
            let startup = f!(plat, "MFStartup", unsafe extern "system" fn(u32, u32) -> HRESULT);
            let mf = Mf {
                shutdown: f!(plat, "MFShutdown", unsafe extern "system" fn() -> HRESULT),
                media_type: f!(plat, "MFCreateMediaType", Create),
                sample: f!(plat, "MFCreateSample", Create),
                buffer: f!(plat, "MFCreateMemoryBuffer", CreateSized),
                attributes: f!(plat, "MFCreateAttributes", CreateAttributes),
                writer: f!(rw, "MFCreateSinkWriterFromURL", CreateWriter),
                reader: f!(rw, "MFCreateSourceReaderFromURL", CreateReader),
            };
            startup(MF_VERSION, MFSTARTUP_FULL).ok()?;
            Ok(mf)
        }
    }

    fn attributes(&self) -> Result<IMFAttributes> {
        unsafe { created(|p| (self.attributes)(p, 4)) }
    }

    fn open_writer(&self, path: &Path, container: &GUID) -> Result<IMFSinkWriter> {
        unsafe {
            let a = self.attributes()?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, container)?;
            let path = HSTRING::from(path);
            created(|p| (self.writer)(PCWSTR(path.as_ptr()), std::ptr::null_mut(), a.as_raw(), p))
        }
    }

    fn video_type(&self, format: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
        let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
        unsafe {
            let t: IMFMediaType = created(|p| (self.media_type)(p))?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, format)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            // Matches the conversion in `pixels::bgra_to_nv12`.
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(t)
        }
    }

    fn audio_type(&self, format: &GUID, block: u32, bytes_per_second: u32) -> Result<IMFMediaType> {
        unsafe {
            let t: IMFMediaType = created(|p| (self.media_type)(p))?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, format)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
            Ok(t)
        }
    }

    /// Copies a recording into an ordinary MP4 without encoding it again. Also reads recordings
    /// that were cut off by a crash. Returns whether there is a sound track.
    pub fn rewrap(&self, from: &Path, to: &Path) -> Result<bool> {
        unsafe {
            let from = HSTRING::from(from);
            let reader: IMFSourceReader =
                created(|p| (self.reader)(PCWSTR(from.as_ptr()), std::ptr::null_mut(), p))?;
            let writer = self.open_writer(to, &MFTranscodeContainerType_MPEG4)?;
            // For each stream: its number in the new file, and how far it has been copied.
            let mut streams = Vec::new();
            for i in 0.. {
                let Ok(t) = reader.GetNativeMediaType(i, 0) else { break };
                reader.SetStreamSelection(i, true)?;
                reader.SetCurrentMediaType(i, None, &t)?;
                let out = writer.AddStream(&t)?;
                writer.SetInputMediaType(out, &t, None)?;
                streams.push((out, Some(0i64)));
            }
            writer.BeginWriting()?;
            let mut frames = 0;
            // Always continue with the stream that is furthest behind, so that sound and picture
            // are stored next to each other.
            while let Some((i, _)) =
                streams.iter().enumerate().filter_map(|(i, s)| Some((i, s.1?))).min_by_key(|s| s.1)
            {
                let (mut flags, mut time, mut sample) = (0, 0, None);
                let read = reader.ReadSample(i as u32, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample));
                let over = (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32;
                if let Some(s) = sample {
                    writer.WriteSample(streams[i].0, &s)?;
                    frames += (i == 0) as u64;
                    streams[i].1 = Some(time);
                }
                // An error is the cut-off end of a broken recording: keep what came before.
                if read.is_err() || flags & over != 0 {
                    streams[i].1 = None;
                }
            }
            if frames == 0 {
                return Err(Error::new(E_FAIL, "the recording has no pictures in it"));
            }
            writer.Finalize()?;
            Ok(streams.len() > 1)
        }
    }
}

impl Drop for Mf {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

/// Encodes frames into a fragmented MP4, which stays readable up to the last fragment if the
/// program or the computer stops suddenly.
pub struct VideoWriter<'a> {
    mf: &'a Mf,
    writer: IMFSinkWriter,
    video: u32,
    audio: u32,
}

impl<'a> VideoWriter<'a> {
    pub fn new(mf: &'a Mf, path: &Path, w: u32, h: u32, fps: u32) -> Result<Self> {
        unsafe {
            let writer = mf.open_writer(path, &MFTranscodeContainerType_FMPEG4)?;
            let out = mf.video_type(&MFVideoFormat_H264, w, h, fps)?;
            // Generous for screen content, where blurred text is what people notice.
            let bits = (w as u64 * h as u64 * fps as u64 * 8 / 100).clamp(2_000_000, 40_000_000);
            out.SetUINT32(&MF_MT_AVG_BITRATE, bits as u32)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let stream = writer.AddStream(&out)?;
            let input = mf.video_type(&MFVideoFormat_NV12, w, h, fps)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            let config = mf.attributes()?;
            // Still pictures then take almost no space. Encoders that can't do it use their default.
            config.SetUINT32(
                &CODECAPI_AVEncCommonRateControlMode,
                eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32,
            )?;
            config.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bits as u32)?;
            // Frames that refer to later ones would start the picture a frame after the sound.
            config.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            writer
                .SetInputMediaType(stream, &input, &config)
                .or_else(|_| writer.SetInputMediaType(stream, &input, None))?;
            let aac = mf.audio_type(&MFAudioFormat_AAC, 1, 24_000)?; // 192 kbit/s
            let audio = writer.AddStream(&aac)?;
            let pcm = mf.audio_type(&MFAudioFormat_PCM, 4, RATE as u32 * 4)?;
            writer.SetInputMediaType(audio, &pcm, None)?;
            writer.BeginWriting()?;
            Ok(VideoWriter { mf, writer, video: stream, audio })
        }
    }

    pub fn write(&self, nv12: &[u8], time: i64, duration: i64) -> Result<()> {
        self.write_sample(self.video, nv12, time, duration)
    }

    /// Writes 16 bit stereo sound that starts at the given sample.
    pub fn write_sound(&self, at: i64, sound: &[i16]) -> Result<()> {
        if sound.is_empty() {
            return Ok(());
        }
        let bytes: Vec<u8> = sound.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.write_sample(self.audio, &bytes, at * SECOND / RATE, sound.len() as i64 / 2 * SECOND / RATE)
    }

    fn write_sample(&self, stream: u32, data: &[u8], time: i64, duration: i64) -> Result<()> {
        unsafe {
            let buffer: IMFMediaBuffer = created(|p| (self.mf.buffer)(data.len() as u32, p))?;
            let mut to = std::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
            let sample: IMFSample = created(|p| (self.mf.sample)(p))?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(stream, &sample)
        }
    }

    pub fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize() }
    }
}
