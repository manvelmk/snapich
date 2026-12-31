//! Plays a video with sound in a window, using the player built into Windows.

use crate::mf::{Mf, SECOND};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, Result, BSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW};

/// Windows sometimes keeps showing the old picture after a jump, so it is told again after this time.
const REPEAT: Duration = Duration::from_millis(120);

/// Passes on what happens, which arrives on other threads.
#[implement(IMFMediaEngineNotify)]
struct Events {
    window: isize,
    message: u32,
}

impl IMFMediaEngineNotify_Impl for Events_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        unsafe { PostMessageW(Some(HWND(self.window as *mut _)), self.message, WPARAM(event as usize), LPARAM(0)) }
    }
}

pub struct Player {
    engine: IMFMediaEngineEx,
    surface: HWND,
    /// Where to go once an earlier jump has arrived. Dragging asks for more than can be shown.
    wanted: Option<i64>,
    playing: bool,
    /// The place that is shown, unless it has played on from there.
    last: Option<i64>,
    /// How often to still ask for that place again, and since when it has been there.
    repeats: u32,
    arrived: Option<Instant>,
    // Dropped last, as it shuts Media Foundation down.
    _mf: Mf,
}

impl Player {
    /// Opens a video, which appears on `surface`. Events go to `window` as `message`.
    pub fn open(path: &Path, surface: HWND, window: HWND, message: u32) -> Result<Player> {
        unsafe {
            let mf = Mf::start()?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let events: IMFMediaEngineNotify = Events { window: window.0 as isize, message }.into();
            let a = mf.attributes()?;
            a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &events)?;
            a.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, surface.0 as u64)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &a)?.cast()?;
            let player = Player { engine, surface, wanted: None, playing: false, last: None, repeats: 0, arrived: None, _mf: mf };
            let file = player._mf.file(path)?;
            player.engine.SetSourceFromByteStream(&file, &BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(player)
        }
    }

    pub fn play(&mut self) {
        self.last = None;
        self.playing = true;
        unsafe { _ = self.engine.Play() }
    }

    pub fn pause(&mut self) {
        self.playing = false;
        unsafe { _ = self.engine.Pause() }
    }

    /// Shows the picture at a time, as soon as the one before is there.
    pub fn seek(&mut self, time: i64) {
        // Going to the same place twice can throw away the picture before it is shown.
        if self.last != Some(time) {
            self.last = Some(time).filter(|_| !self.playing);
            self.wanted = Some(time);
            self.go_on();
        }
    }

    /// Whether a jump is still under way. Starts the next one if there is one.
    pub fn go_on(&mut self) -> bool {
        unsafe {
            let ready = self.engine.GetReadyState() >= MF_MEDIA_ENGINE_READY_HAVE_METADATA.0 as u16;
            if !ready || self.engine.IsSeeking().as_bool() {
                self.arrived = None;
                return true;
            }
            let time = if let Some(time) = self.wanted.take() {
                self.repeats = 2;
                time
            } else if let Some(time) = self.last.filter(|_| self.repeats > 0) {
                if self.arrived.get_or_insert_with(Instant::now).elapsed() < REPEAT {
                    return true;
                }
                self.repeats -= 1;
                time
            } else {
                return false;
            };
            self.arrived = None;
            self.engine.SetCurrentTimeEx(time as f64 / SECOND as f64, MF_MEDIA_ENGINE_SEEK_MODE_NORMAL).is_ok()
        }
    }

    pub fn time(&self) -> i64 {
        (unsafe { self.engine.GetCurrentTime() } * SECOND as f64) as i64
    }

    pub fn size(&self, w: &mut i32, h: &mut i32) {
        let (mut x, mut y) = (0, 0);
        unsafe {
            let _ = self.engine.GetNativeVideoSize(Some(&mut x), Some(&mut y));
        }
        (*w, *h) = (x as i32, y as i32);
    }

    /// Fills the surface after its size has changed.
    pub fn resized(&self) {
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(self.surface, &mut r);
            let _ = self.engine.UpdateVideoStream(None, Some(&r), None);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
