//! Reading and writing MP4 files with Media Foundation, the video system built into Windows.
//!
//! Its libraries are loaded when first needed: "N" editions of Windows come without them, and
//! taking screenshots has to work there too.

use std::ffi::c_void;
use std::path::Path;
use crate::mixer::RATE;
use crate::webcam_model::{self, Picture};
use windows::core::{s, w, Error, Interface, Result, GUID, HRESULT, HSTRING, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// Media Foundation counts time in units of 100 nanoseconds.
pub use crate::cuts::SECOND;

type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateSized = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateWriter =
    unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateReader = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateFile = unsafe extern "system" fn(i32, i32, i32, PCWSTR, *mut *mut c_void) -> HRESULT;

/// Media Foundation, started for as long as this lives.
pub struct Mf {
    shutdown: unsafe extern "system" fn() -> HRESULT,
    media_type: Create,
    sample: Create,
    buffer: CreateSized,
    attributes: CreateAttributes,
    writer: CreateWriter,
    reader: CreateReader,
    file: CreateFile,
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
                file: f!(plat, "MFCreateFile", CreateFile),
            };
            startup(MF_VERSION, MFSTARTUP_FULL).ok()?;
            Ok(mf)
        }
    }

    pub fn attributes(&self) -> Result<IMFAttributes> {
        unsafe { created(|p| (self.attributes)(p, 4)) }
    }

    /// Opens a file for playing.
    pub fn file(&self, path: &Path) -> Result<IMFByteStream> {
        let path = HSTRING::from(path);
        let (read, exists, flags) = (MF_ACCESSMODE_READ.0, MF_OPENMODE_FAIL_IF_NOT_EXIST.0, MF_FILEFLAGS_NONE.0);
        unsafe { created(|p| (self.file)(read, exists, flags, PCWSTR(path.as_ptr()), p)) }
    }

    fn open_reader(&self, path: &Path) -> Result<IMFSourceReader> {
        let path = HSTRING::from(path);
        unsafe { created(|p| (self.reader)(PCWSTR(path.as_ptr()), std::ptr::null_mut(), p)) }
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
            let reader = self.open_reader(from)?;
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

/// Encodes frames and sound into an MP4.
pub struct VideoWriter<'a> {
    mf: &'a Mf,
    writer: IMFSinkWriter,
    video: u32,
    /// None if the file gets no sound track.
    audio: Option<u32>,
}

impl<'a> VideoWriter<'a> {
    /// With `safe`, the file stays readable up to the last moments if the program or the computer
    /// stops suddenly. Such a file is best turned into an ordinary one at the end.
    pub fn new(mf: &'a Mf, path: &Path, (w, h): (u32, u32), fps: u32, sound: bool, safe: bool) -> Result<Self> {
        unsafe {
            let container = if safe { &MFTranscodeContainerType_FMPEG4 } else { &MFTranscodeContainerType_MPEG4 };
            let writer = mf.open_writer(path, container)?;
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
            let mut audio = None;
            if sound {
                let aac = mf.audio_type(&MFAudioFormat_AAC, 1, 24_000)?; // 192 kbit/s
                let stream = writer.AddStream(&aac)?;
                let pcm = mf.audio_type(&MFAudioFormat_PCM, 4, RATE as u32 * 4)?;
                writer.SetInputMediaType(stream, &pcm, None)?;
                audio = Some(stream);
            }
            writer.BeginWriting()?;
            Ok(VideoWriter { mf, writer, video: stream, audio })
        }
    }

    pub fn write(&self, nv12: &[u8], time: i64, duration: i64) -> Result<()> {
        self.write_sample(self.video, nv12, time, duration)
    }

    /// Writes 16 bit stereo sound that starts at the given sample.
    pub fn write_sound(&self, at: i64, sound: &[i16]) -> Result<()> {
        let Some(audio) = self.audio.filter(|_| !sound.is_empty()) else { return Ok(()) };
        let bytes: Vec<u8> = sound.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.write_sample(audio, &bytes, at * SECOND / RATE, sound.len() as i64 / 2 * SECOND / RATE)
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

/// How the decoder lays out its pictures.
struct Layout {
    /// The size including invisible edges, which video needs to be a multiple of 16.
    rows: usize,
    stride: usize,
    /// The visible part: left, top, width and height.
    visible: [usize; 4],
}

/// Decodes an MP4 into pictures as NV12, and sound as 16 bit stereo at `RATE`.
pub struct VideoReader {
    reader: IMFSourceReader,
    layout: Layout,
    pub size: (u32, u32),
    pub fps: u32,
    pub has_sound: bool,
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

impl VideoReader {
    pub fn open(mf: &Mf, path: &Path, sound: bool) -> Result<VideoReader> {
        unsafe {
            let reader = mf.open_reader(path)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let rate = reader.GetNativeMediaType(VIDEO, 0)?.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1);
            let fps = ((rate >> 32) as f64 / (rate as u32).max(1) as f64).round().clamp(1.0, 240.0) as u32;
            let t: IMFMediaType = created(|p| (mf.media_type)(p))?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(VIDEO, None, &t)?;
            let has_sound = sound && reader.GetNativeMediaType(AUDIO, 0).is_ok();
            if has_sound {
                reader.SetStreamSelection(AUDIO, true)?;
                let pcm = mf.audio_type(&MFAudioFormat_PCM, 4, RATE as u32 * 4)?;
                reader.SetCurrentMediaType(AUDIO, None, &pcm).map_err(|e| {
                    Error::new(e.code(), "The sound of this video is in a format that Snapich can't read.")
                })?;
            }
            let layout = layout(&reader)?;
            let [_, _, w, h] = layout.visible.map(|v| v as u32);
            Ok(VideoReader { reader, layout, size: (w & !1, h & !1), fps, has_sound })
        }
    }

    /// Goes to the last complete picture at or before a time, which can be some seconds earlier.
    pub fn seek(&mut self, time: i64) -> Result<()> {
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time)) }
    }

    fn read(&mut self, stream: u32) -> Result<Option<(i64, IMFMediaBuffer)>> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe {
                self.reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 && stream == VIDEO {
                    self.layout = layout(&self.reader)?;
                }
                if let Some(s) = sample {
                    return Ok(Some((time, s.ConvertToContiguousBuffer()?)));
                }
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                return Ok(None);
            }
        }
    }

    /// Reads the next picture into `to`, at `size` and without gaps. Returns its time, or None at the end.
    pub fn picture(&mut self, to: &mut Vec<u8>) -> Result<Option<i64>> {
        let Some((time, buffer)) = self.next()? else { return Ok(None) };
        self.unpack(&buffer, to)?;
        Ok(Some(time))
    }

    /// The next picture as it comes, with its time, or None at the end.
    pub fn next(&mut self) -> Result<Option<(i64, IMFMediaBuffer)>> {
        self.read(VIDEO)
    }

    /// Copies a picture into `to`, at `size` and without gaps.
    pub fn unpack(&self, buffer: &IMFMediaBuffer, to: &mut Vec<u8>) -> Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let Layout { rows, visible: [left, top, ..], .. } = self.layout;
        to.resize(w * h * 3 / 2, 0);
        // Copies the brightness, then the colour at half height.
        let mut copy = |from: *const u8, stride: usize, room: usize| {
            if left + w > stride || stride * (rows + (top + h) / 2) > room {
                return Err(Error::new(E_FAIL, "The pictures of this video have an unknown layout."));
            }
            for y in 0..h * 3 / 2 {
                let row = if y < h { top + y } else { rows + top / 2 + (y - h) };
                unsafe { std::ptr::copy_nonoverlapping(from.add(row * stride + left), to[y * w..].as_mut_ptr(), w) };
            }
            Ok(())
        };
        unsafe {
            if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
                let (mut from, mut pitch) = (std::ptr::null_mut(), 0);
                flat.Lock2D(&mut from, &mut pitch)?;
                let result = if pitch > 0 { copy(from, pitch as usize, usize::MAX) } else { Err(E_UNEXPECTED.into()) };
                flat.Unlock2D()?;
                result?;
            } else {
                let (mut from, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut from, None, Some(&mut length))?;
                let result = copy(from, self.layout.stride, length as usize);
                buffer.Unlock()?;
                result?;
            }
        }
        Ok(())
    }

    /// The next bit of sound and its time, or None at the end.
    pub fn sound(&mut self) -> Result<Option<(i64, Vec<i16>)>> {
        let Some((time, buffer)) = self.read(AUDIO)? else { return Ok(None) };
        unsafe {
            let (mut from, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut from, None, Some(&mut length))?;
            let bytes = std::slice::from_raw_parts(from, length as usize & !3);
            let sound = bytes.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            buffer.Unlock()?;
            Ok(Some((time, sound)))
        }
    }
}

fn layout(reader: &IMFSourceReader) -> Result<Layout> {
    unsafe {
        let t = reader.GetCurrentMediaType(VIDEO)?;
        let size = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (w, h) = ((size >> 32) as usize, size as u32 as usize);
        let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w, |s| s as i32 as usize);
        // An offset is a fraction and a whole number, each of two bytes, then follows the size.
        let mut area = [0u8; 16];
        let visible = match t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None) {
            Ok(()) => {
                let offset = |i: usize| i16::from_le_bytes([area[i + 2], area[i + 3]]).max(0) as usize & !1;
                let length = |i: usize| u32::from_le_bytes(area[i..i + 4].try_into().unwrap()) as usize;
                [offset(0), offset(4), length(8).min(w), length(12).min(h)]
            }
            Err(_) => [0, 0, w, h],
        };
        Ok(Layout { rows: h, stride, visible })
    }
}

/// A camera and what it calls itself.
pub type Found = (String, IMFActivate);

impl Mf {
    /// Every camera that is connected.
    pub fn cameras(&self) -> Result<Vec<Found>> {
        type Find = unsafe extern "system" fn(*mut c_void, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT;
        unsafe {
            let lib = LoadLibraryExW(w!("mf.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let find = GetProcAddress(lib, s!("MFEnumDeviceSources")).ok_or_else(Error::from_thread)?;
            let find = std::mem::transmute::<unsafe extern "system" fn() -> isize, Find>(find);
            let a = self.attributes()?;
            a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
            let (mut list, mut count) = (std::ptr::null_mut(), 0);
            find(a.as_raw(), &mut list, &mut count).ok()?;
            if list.is_null() {
                return Ok(Vec::new());
            }
            let found = (0..count as usize).filter_map(|i| list.add(i).read()).map(|camera| {
                let (mut name, mut len) = (PWSTR::null(), 0);
                let known = camera.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut name, &mut len);
                let text = if known.is_ok() { name.to_string().unwrap_or_default() } else { String::new() };
                CoTaskMemFree(Some(name.0 as *const _));
                (if text.trim().is_empty() { "Webcam".into() } else { text.trim().to_string() }, camera)
            });
            let found = found.collect();
            CoTaskMemFree(Some(list as *const _));
            Ok(found)
        }
    }
}

/// Reads pictures from a camera, and turns the camera off when it goes away.
pub struct Reader {
    reader: IMFSourceReader,
    camera: IMFActivate,
}

impl Reader {
    pub fn open(mf: &Mf, camera: &IMFActivate) -> Result<Reader> {
        type Create = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
        unsafe {
            let source: IMFMediaSource = camera.ActivateObject()?;
            let lib = LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let create = GetProcAddress(lib, s!("MFCreateSourceReaderFromMediaSource")).ok_or_else(Error::from_thread)?;
            let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create);
            let a = mf.attributes()?;
            // Converts whatever the camera sends into plain pixels.
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let reader: Result<IMFSourceReader> = created(|p| create(source.as_raw(), a.as_raw(), p));
            // From here on, dropping it closes the camera.
            let camera = Reader { reader: reader.inspect_err(|_| _ = camera.ShutdownObject())?, camera: camera.clone() };
            let reader = &camera.reader;
            let types: Vec<_> = (0..).map_while(|i| reader.GetNativeMediaType(VIDEO, i).ok()).collect();
            let formats: Vec<_> = types.iter().map(|t| {
                let size = t.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                let rate = t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(1);
                // Compressed video arrives late, so it only counts if there is nothing else.
                let slow = t.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|f| [MFVideoFormat_H264, MFVideoFormat_HEVC].contains(&f));
                let fps = if slow { 0 } else { (rate >> 32) as u32 / (rate as u32).max(1) };
                ((size >> 32) as u32, size as u32, fps)
            }).collect();
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            if let Some(i) = webcam_model::choose_format(&formats) {
                reader.SetCurrentMediaType(VIDEO, None, &types[i])?;
            }
            let t: IMFMediaType = created(|p| (mf.media_type)(p))?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &t)?;
            Ok(camera)
        }
    }

    /// Waits for the next picture.
    pub fn picture(&mut self) -> Result<Picture> {
        unsafe {
            let sample = loop {
                let (mut flags, mut sample) = (0, None);
                self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if let Some(s) = sample {
                    break s;
                }
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                    return Err(E_FAIL.into()); // such as one that was unplugged
                }
            };
            let t = self.reader.GetCurrentMediaType(VIDEO)?;
            let size = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            let mut pixels = vec![0u32; w * h];
            // Rows can be stored from the bottom up, and then the distance between them is negative.
            let mut copy = |top: *const u8, pitch: isize| {
                for (y, row) in pixels.chunks_exact_mut(w.max(1)).enumerate() {
                    std::ptr::copy_nonoverlapping(top.offset(y as isize * pitch).cast(), row.as_mut_ptr(), w);
                }
            };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut from, mut pitch, mut length) = (std::ptr::null_mut(), 0, 0);
            if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
                flat.Lock2D(&mut from, &mut pitch)?;
                if pitch.unsigned_abs() as usize >= w * 4 {
                    copy(from, pitch as isize);
                }
                flat.Unlock2D()?;
            } else {
                buffer.Lock(&mut from, None, Some(&mut length))?;
                let pitch = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w as isize * 4, |s| s as i32 as isize);
                if pitch.unsigned_abs() >= w * 4 && pitch.unsigned_abs() * h <= length as usize {
                    copy(if pitch < 0 { from.offset(-pitch * (h as isize - 1)) } else { from }, pitch);
                }
                buffer.Unlock()?;
            }
            Ok(Picture { pixels, w: w as i32, h: h as i32 })
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            let _ = self.camera.ShutdownObject();
        }
    }
}
