//! Recording part of the desktop, or one window, to a video file on its own thread.

use crate::audio::{Listener, Packet};
use crate::capture::{self, Bitmap};
use crate::mf::{Mf, VideoWriter, SECOND};
use crate::mixer::{Mixer, RATE};
use crate::pixels::{self, Rect};
use crate::webcam::{self, Face};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{Error, Interface, Result};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

/// What to record.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// Part of one screen, in desktop coordinates.
    Area(Rect),
    /// A window, wherever it moves. Holds the window handle, which other threads may use.
    Window(isize),
}

/// Everything a recording needs to know at the start.
pub struct Job {
    pub target: Target,
    /// Where the recording is kept until it is complete.
    pub work_file: PathBuf,
    pub result: PathBuf,
    pub fps: u32,
    /// Whether to record the computer's sound and the microphone. Both can change later.
    pub sound: [bool; 2],
}

/// What a recording has to say, from other threads.
pub enum Event {
    /// Sound is missing. The recording goes on without it.
    Problem(String),
    Done(std::result::Result<(PathBuf, Stats), String>),
}

/// The time in units of 100 nanoseconds, on the clock that sound devices use too.
pub fn clock() -> i64 {
    let (mut now, mut per_second) = (0, 1);
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut per_second);
    }
    (now as i128 * SECOND as i128 / per_second as i128) as i64
}

#[derive(Default)]
struct Shared {
    /// The switches for the computer's sound and the microphone.
    sound: Arc<[AtomicBool; 2]>,
    stop: AtomicBool,
    paused: AtomicBool,
    /// Milliseconds recorded so far.
    elapsed: AtomicU64,
}

pub struct Recorder {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}

/// Counts of what happened, for checking performance. Read only in the report of `--record`.
#[derive(Default, Debug)]
#[allow(dead_code)]
pub struct Stats {
    pub size: (i32, i32),
    pub method: &'static str,
    pub frames: u64,
    pub changed: u64,
    pub late: u64,
    /// Milliseconds spent getting and converting pictures, and handing them to the encoder.
    pub sound_track: bool,
    /// Seconds of sound from the computer and from the microphone.
    pub sound: [f64; 2],
    /// How long after it was heard, by the device's own account, sound arrived here. Milliseconds.
    pub sound_lag: [f64; 2],
}

impl Recorder {
    /// Starts recording. `Event::Done` comes at the end, however it ends.
    pub fn start(job: Job, tell: impl Fn(Event) + Send + Sync + 'static) -> Recorder {
        let tell = Arc::new(tell);
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        for (switch, on) in shared.sound.iter().zip(job.sound) {
            switch.store(on, Relaxed);
        }
        let thread = std::thread::spawn(move || {
            let teller = tell.clone();
            let r = record(&job, &theirs, move |p| teller(Event::Problem(p)));
            tell(Event::Done(r.map(|stats| (job.result, stats)).map_err(|e| e.message().to_string())));
        });
        Recorder { shared, thread }
    }
    pub fn stop(&self) {
        self.shared.stop.store(true, Relaxed);
    }
    pub fn pause(&self, on: bool) {
        self.shared.paused.store(on, Relaxed);
    }
    /// Turns the computer's sound and the microphone on or off.
    pub fn switch_sound(&self, sound: [bool; 2]) {
        for (switch, on) in self.shared.sound.iter().zip(sound) {
            switch.store(on, Relaxed);
        }
    }
    pub fn elapsed(&self) -> Duration {
        Duration::from_millis(self.shared.elapsed.load(Relaxed))
    }
    pub fn wait(self) {
        let _ = self.thread.join();
    }
}

/// Places sound on the video's clock and writes it, a little behind the picture so that sound
/// which arrives late still finds its place.
struct Sound {
    mixer: Mixer,
    packets: Receiver<Packet>,
    _listener: Listener,
    /// Sound from before this frame belongs to a pause.
    from: i64,
    heard: [i64; 2],
    lag: [(f64, u32); 2],
}

const SOUND_DELAY: i64 = SECOND / 4;

impl Sound {
    fn start(shared: &Shared, problem: impl Fn(String) + Send + 'static) -> Sound {
        let (sender, packets) = channel();
        let listener = Listener::start(shared.sound.clone(), sender, problem);
        Sound { mixer: Mixer::default(), packets, _listener: listener, from: 0, heard: [0; 2], lag: [(0.0, 0); 2] }
    }
    /// Takes in what was heard since the last call. `start` is when the video began, moved by
    /// the pauses, and `until` the frame where a pause began.
    fn collect(&mut self, start: i64, until: i64) {
        while let Ok(p) = self.packets.try_recv() {
            let lag = &mut self.lag[p.track];
            *lag = (lag.0 + p.lag as f64 / 10_000.0, lag.1 + 1);
            self.heard[p.track] += p.sound.len() as i64;
            self.mixer.add(p.track, frames(p.time - start), &p.sound, self.from, until);
        }
    }
    fn write(&mut self, writer: &VideoWriter, until: i64) -> Result<()> {
        let (at, sound) = self.mixer.mix(until);
        writer.write_sound(at, &sound)
    }
}

/// How many frames of sound fit in a time.
fn frames(time: i64) -> i64 {
    (time * RATE).div_euclid(SECOND)
}

fn record(job: &Job, shared: &Shared, problem: impl Fn(String) + Send + 'static) -> Result<Stats> {
    let Job { target, work_file, result, fps, .. } = job;
    let (target, fps) = (*target, *fps);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mf = Mf::start()?;
    // The selection screen has just been hidden. Wait until it is really gone.
    for _ in 0..3 {
        let _ = unsafe { DwmFlush() };
    }
    let mut source = Source::open(target)?;
    let (w, h) = source.size();
    let (vw, vh) = pixels::video_size(w, h);
    let mut stats = Stats { size: (vw, vh), method: source.method(), ..Default::default() };
    let writer = VideoWriter::new(&mf, work_file, (vw as u32, vh as u32), fps, true, true)?;

    let mut clean = Bitmap::new(w, h)?; // the picture without the mouse pointer
    let mut frame = Bitmap::new(vw, vh)?; // what goes into the video
    if let Target::Area(r) = target {
        let _ = capture::gdi_into(&mut clean, r.left, r.top); // in case nothing moves at first
    }
    let wait = Instant::now();
    while !source.update(&mut clean)? && wait.elapsed() < Duration::from_millis(300) {
        std::thread::sleep(Duration::from_millis(5));
    }
    webcam::wait_until_ready();
    let mut face: Option<(Face, Bitmap)> = None;
    let mut sound = Sound::start(shared, problem);
    let mut nv12 = Vec::new();
    let mut pointer = None;
    let step = SECOND / fps as i64;
    let tick = Duration::from_secs(1) / fps;
    let (mut start, mut next) = (clock(), Instant::now());
    let mut last = -1i64; // number of the last frame written
    let mut failure = None;

    while !shared.stop.load(Relaxed) && source.is_alive() {
        if shared.paused.load(Relaxed) {
            // The video continues where its last frame ended, as if there had been no pause.
            let at = (last + 1) * step;
            while shared.paused.load(Relaxed) && !shared.stop.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
                sound.collect(start, frames(at));
            }
            start = clock() - at;
            sound.from = frames(at);
            next = Instant::now();
            continue;
        }
        let new_picture = match source.update(&mut clean) {
            Ok(new) => new,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let now = source.pointer();
        let new_face = webcam::face();
        let moved = new_face.as_ref().map(|f| f.number) != face.as_ref().map(|(f, _)| f.number);
        if moved {
            face = new_face.and_then(|f| {
                let mut b = Bitmap::new(f.w, f.h).ok()?;
                b.pixels_mut().copy_from_slice(&f.pixels);
                Some((f, b))
            });
        }
        if new_picture || moved || now != pointer || nv12.is_empty() {
            pointer = now;
            compose(&clean, &mut frame, face.as_ref(), pointer);
            pixels::bgra_to_nv12(frame.pixels(), vw as usize, vh as usize, &mut nv12);
            stats.changed += 1;
        }

        // Frames sit on a steady grid. One that comes too late is skipped rather than squeezed in.
        let number = ((clock() - start) / step).max(last + 1);
        stats.late += (number - last - 1) as u64;
        sound.collect(start, i64::MAX);
        let written = writer
            .write(&nv12, number * step, step)
            .and_then(|_| sound.write(&writer, frames(number * step - SOUND_DELAY)));
        if let Err(e) = written {
            failure = Some(e); // such as a full disk
            break;
        }
        stats.frames += 1;
        last = number;
        shared.elapsed.store(((last + 1) * step / 10_000) as u64, Relaxed);

        next += tick;
        match next.checked_duration_since(Instant::now()) {
            Some(rest) => std::thread::sleep(rest),
            None => next = Instant::now(),
        }
    }
    // The last bit of sound is still on its way.
    let end = frames((last + 1) * step);
    if !shared.paused.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(60));
        sound.collect(start, end);
    }
    let failure = failure.or(sound.write(&writer, end).err()).or(writer.finish().err());
    stats.sound = sound.heard.map(|n| n as f64 / RATE as f64);
    stats.sound_lag = sound.lag.map(|(sum, n)| sum / n.max(1) as f64);
    drop(sound);
    drop(source);
    // Whatever went wrong, keep what there is. If this fails, the next start tries again.
    let saved = save(&mf, work_file, result);
    stats.sound_track = saved.as_ref().is_ok_and(|sound| *sound);
    match failure {
        None => saved.map(|_| stats),
        Some(e) if saved.is_ok() => {
            Err(Error::new(e.code(), format!("{} What was recorded until then is saved.", e.message())))
        }
        Some(e) => Err(e),
    }
}

/// Turns a work file left behind by a crash into an ordinary recording.
pub fn recover(work_file: &Path, result: &Path) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    save(&Mf::start()?, work_file, result).map(|_| ())
}

/// Makes the final file. The work file goes away only once that has worked. Returns whether
/// there is a sound track.
fn save(mf: &Mf, work_file: &Path, result: &Path) -> Result<bool> {
    let saved = mf.rewrap(work_file, result);
    if saved.is_err() {
        let _ = std::fs::remove_file(result); // incomplete
    }
    // A file this small was cut off before its first picture, so there is nothing to save.
    let empty = std::fs::metadata(work_file).is_ok_and(|m| m.len() < 10_000);
    if saved.is_ok() || empty {
        let _ = std::fs::remove_file(work_file);
    }
    saved
}

/// The mouse pointer's shape and position in the picture.
type Pointer = (isize, i32, i32);

fn compose(clean: &Bitmap, frame: &mut Bitmap, face: Option<&(Face, Bitmap)>, pointer: Option<Pointer>) {
    unsafe {
        if frame.w <= clean.w && frame.h <= clean.h && clean.w - frame.w < 2 && clean.h - frame.h < 2 {
            let _ = BitBlt(frame.dc, 0, 0, frame.w, frame.h, Some(clean.dc), 0, 0, SRCCOPY);
            draw_face(frame.dc, face, |v| v);
            draw_pointer(frame.dc, pointer);
        } else {
            // Too large for the encoder, or tiny. The pointer is left at its own size.
            SetStretchBltMode(frame.dc, HALFTONE);
            let _ = StretchBlt(frame.dc, 0, 0, frame.w, frame.h, Some(clean.dc), 0, 0, clean.w, clean.h, SRCCOPY);
            draw_face(frame.dc, face, |v| (v as i64 * frame.w as i64 / clean.w as i64) as i32);
            let scaled = pointer.map(|(c, x, y)| (c, x * frame.w / clean.w, y * frame.h / clean.h));
            draw_pointer(frame.dc, scaled);
        }
    }
}

fn draw_face(dc: HDC, face: Option<&(Face, Bitmap)>, scaled: impl Fn(i32) -> i32) {
    let Some((f, picture)) = face else { return };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
    let [x, y, w, h] = [f.x, f.y, f.w, f.h].map(scaled);
    unsafe {
        let _ = GdiAlphaBlend(dc, x, y, w, h, picture.dc, 0, 0, f.w, f.h, blend);
    }
}

fn draw_pointer(dc: HDC, pointer: Option<Pointer>) {
    let Some((cursor, x, y)) = pointer else { return };
    unsafe {
        let icon = HICON(cursor as *mut _);
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info).is_err() {
            return;
        }
        let _ = DeleteObject(info.hbmMask.into());
        let _ = DeleteObject(info.hbmColor.into());
        let (x, y) = (x - info.xHotspot as i32, y - info.yHotspot as i32);
        let _ = DrawIconEx(dc, x, y, icon, 0, 0, 0, None, DI_NORMAL);
    }
}

enum Source {
    Duplication(Duplication),
    Gdi(Rect),
    Window(Box<WindowSource>),
}

impl Source {
    fn open(target: Target) -> Result<Source> {
        match target {
            // Copying with GDI is slower but always there, for example when the screen hangs off
            // a different graphics chip or is rotated.
            Target::Area(r) => Ok(Duplication::open(r).map_or(Source::Gdi(r), Source::Duplication)),
            Target::Window(h) => WindowSource::open(HWND(h as *mut _)).map(|w| Source::Window(Box::new(w))),
        }
    }
    fn method(&self) -> &'static str {
        match self {
            Source::Duplication(_) => "Desktop Duplication",
            Source::Gdi(_) => "GDI",
            Source::Window(_) => "Windows Graphics Capture",
        }
    }
    fn size(&self) -> (i32, i32) {
        match self {
            Source::Duplication(d) => (d.area.width(), d.area.height()),
            Source::Gdi(r) => (r.width(), r.height()),
            Source::Window(w) => (w.size.Width, w.size.Height),
        }
    }
    fn is_alive(&self) -> bool {
        match self {
            Source::Window(w) => unsafe { IsWindow(Some(w.hwnd)) }.as_bool(),
            _ => true,
        }
    }
    /// Puts the newest picture into `to`. False if nothing has changed since the last one.
    fn update(&mut self, to: &mut Bitmap) -> Result<bool> {
        match self {
            Source::Duplication(d) => Ok(d.update(to)),
            Source::Gdi(r) => {
                // Fails while Windows shows its lock screen; the picture then stands still.
                Ok(capture::gdi_into(to, r.left, r.top).is_ok())
            }
            Source::Window(w) => w.update(to),
        }
    }
    /// Where to draw the pointer, unless the method already includes it.
    fn pointer(&self) -> Option<Pointer> {
        let area = match self {
            Source::Duplication(d) => d.area,
            Source::Gdi(r) => *r,
            Source::Window(_) => return None,
        };
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe { GetCursorInfo(&mut info) }.ok()?;
        let (x, y) = (info.ptScreenPos.x - area.left, info.ptScreenPos.y - area.top);
        let near = x > -256 && y > -256 && x < area.width() + 256 && y < area.height() + 256;
        (info.flags == CURSOR_SHOWING && near).then_some((info.hCursor.0 as isize, x, y))
    }
}

/// A texture the processor can read, reused from frame to frame.
struct Staging {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    w: i32,
    h: i32,
}

impl Staging {
    fn new(device: ID3D11Device, context: ID3D11DeviceContext, w: i32, h: i32) -> Result<Staging> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: h as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&d, None, Some(&mut texture))? };
        Ok(Staging { device, context, texture: texture.unwrap(), w, h })
    }

    /// Copies the `w` x `h` pixels at `x`, `y` of a texture to the top left of the bitmap.
    fn read(&self, from: &ID3D11Texture2D, x: i32, y: i32, w: i32, h: i32, to: &mut Bitmap) -> Result<()> {
        let (w, h) = (w.min(self.w).min(to.w), h.min(self.h).min(to.h));
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let part = D3D11_BOX {
            left: x as u32,
            top: y as u32,
            front: 0,
            right: (x + w) as u32,
            bottom: (y + h) as u32,
            back: 1,
        };
        let stride = to.w as usize;
        unsafe {
            self.context.CopySubresourceRegion(&self.texture, 0, 0, 0, 0, from, 0, Some(&part));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.texture, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for (y, row) in to.pixels_mut().chunks_exact_mut(stride).take(h as usize).enumerate() {
                let src = (m.pData as *const u8).add(y * m.RowPitch as usize).cast::<u32>();
                std::ptr::copy_nonoverlapping(src, row.as_mut_ptr(), w as usize);
            }
            self.context.Unmap(&self.texture, 0);
        }
        Ok(())
    }
}

fn device(adapter: Option<&IDXGIAdapter>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
    unsafe {
        D3D11CreateDevice(
            adapter, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION,
            Some(&mut device), None, Some(&mut context),
        )?;
    }
    Ok((device.unwrap(), context.unwrap()))
}

/// Desktop Duplication: one screen, without a border.
struct Duplication {
    area: Rect,
    /// The screen's position on the desktop.
    screen: Rect,
    output: IDXGIOutput1,
    duplication: Option<IDXGIOutputDuplication>,
    /// No picture has been read since the duplication began.
    fresh: bool,
    staging: Staging,
}

impl Duplication {
    fn open(area: Rect) -> Result<Duplication> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for a in 0.. {
                let adapter = factory.EnumAdapters1(a)?; // an error once there are no more
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let d = output.GetDesc()?;
                    let r = d.DesktopCoordinates;
                    let screen = Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
                    if screen.intersect(&area) != area {
                        continue;
                    }
                    if !matches!(d.Rotation, DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED) {
                        return Err(DXGI_ERROR_UNSUPPORTED.into());
                    }
                    let (device, context) = device(Some(&adapter.cast()?))?;
                    let output: IDXGIOutput1 = output.cast()?;
                    let duplication = Some(output.DuplicateOutput(&device)?);
                    let staging = Staging::new(device, context, area.width(), area.height())?;
                    return Ok(Duplication { area, screen, output, duplication, fresh: true, staging });
                }
            }
            unreachable!()
        }
    }

    fn update(&mut self, to: &mut Bitmap) -> bool {
        unsafe {
            if self.duplication.is_none() {
                // Lost when the resolution changes or Windows shows a password prompt.
                self.duplication = self.output.DuplicateOutput(&self.staging.device).ok();
                self.fresh = true;
            }
            let Some(duplication) = &self.duplication else { return false };
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match duplication.AcquireNextFrame(0, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return false,
                Err(_) => {
                    self.duplication = None;
                    return false;
                }
            }
            // A zero time means that only the pointer has moved.
            let copied = (info.LastPresentTime != 0 || self.fresh)
                && resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok()).is_some_and(|t| {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    t.GetDesc(&mut d);
                    let (x, y) = (self.area.left - self.screen.left, self.area.top - self.screen.top);
                    let (w, h) = (d.Width as i32 - x, d.Height as i32 - y);
                    self.staging.read(&t, x, y, w, h, to).is_ok()
                });
            let _ = duplication.ReleaseFrame();
            self.fresh &= !copied;
            copied
        }
    }
}

/// Windows Graphics Capture: follows a window, even behind others.
struct WindowSource {
    hwnd: HWND,
    size: SizeInt32,
    /// The size frames currently have, which changes with the window's.
    current: SizeInt32,
    device: IDirect3DDevice,
    staging: Staging,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
}

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

impl WindowSource {
    fn open(hwnd: HWND) -> Result<WindowSource> {
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(hwnd)?;
            let size = item.Size()?;
            let (d3d, context) = device(None).or_else(|_| software_device())?;
            let device: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&d3d.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, 2, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            // Windows 11 can leave out the yellow border. Windows 10 can't, and says so here.
            if let Ok(ask) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless) {
                let _ = ask.join();
            }
            let _ = session.SetIsBorderRequired(false);
            // The window's own menus and tooltips, on recent versions of Windows 11.
            let _ = session.SetIncludeSecondaryWindows(true);
            session.StartCapture()?;
            let staging = Staging::new(d3d, context, size.Width, size.Height)?;
            Ok(WindowSource { hwnd, size, current: size, device, staging, pool, session })
        }
    }

    fn update(&mut self, to: &mut Bitmap) -> Result<bool> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(false) };
        let size = frame.ContentSize()?;
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        // The video keeps its size. A window made smaller leaves black, a larger one is cut off.
        let (w, h) = (size.Width.min(self.current.Width), size.Height.min(self.current.Height));
        if w < to.w || h < to.h {
            to.pixels_mut().fill(0);
        }
        self.staging.read(&texture, 0, 0, w, h, to)?;
        if size != self.current && size.Width > 0 && size.Height > 0 {
            self.current = size;
            drop(frame);
            self.pool.Recreate(&self.device, FORMAT, 2, size)?;
        }
        Ok(true)
    }
}

impl Drop for WindowSource {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn software_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    let (mut device, mut context) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None,
            D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context),
        )?;
    }
    Ok((device.ok_or_else(Error::from_thread)?, context.unwrap()))
}
