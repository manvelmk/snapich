//! Listening to what the computer plays and to the microphone, with WASAPI.
//!
//! Runs on its own thread, so that a slow device, such as a Bluetooth headset that has to wake
//! up, cannot hold up the picture.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{Error, Result, HRESULT};
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

/// What Windows answers when there is no device.
const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// The computer's own sound.
pub const SYSTEM: usize = 0;
pub const MICROPHONE: usize = 1;

/// A piece of sound and when its first sample was heard, on the clock of `recorder::clock`.
pub struct Packet {
    pub track: usize,
    pub time: i64,
    /// How long ago its last sample was heard when it arrived.
    pub lag: i64,
    pub sound: Vec<[f32; 2]>,
}

/// Listens until `stop`. Each source is open only while its switch is on, so that Windows shows
/// the microphone as in use only when it is. Problems are told once each time they begin.
pub fn listen(switches: &[AtomicBool; 2], stop: &AtomicBool, to: Sender<Packet>, problem: impl Fn(String)) {
    let devices: Result<IMMDeviceEnumerator> = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    };
    let devices = match devices {
        Ok(d) => d,
        Err(e) => return problem(format!("The sound can't be recorded: {}", e.message())),
    };
    let mut sources: [Option<Source>; 2] = [None, None];
    let mut told = [false; 2];
    let mut check = Instant::now();
    while !stop.load(Relaxed) {
        // Now and then, look for new devices: headphones may have been plugged in.
        let look = Instant::now() >= check;
        if look {
            check = Instant::now() + Duration::from_secs(1);
        }
        for track in [SYSTEM, MICROPHONE] {
            let source = &mut sources[track];
            if !switches[track].load(Relaxed) {
                (*source, told[track]) = (None, false);
                continue;
            }
            if let Some(s) = source {
                let gone = s.read(track, &to).is_err();
                if gone || look && default_device(&devices, track).is_ok_and(|(_, id)| id != s.id) {
                    *source = None;
                }
            }
            if source.is_none() && (look || !told[track]) {
                match Source::open(&devices, track) {
                    Ok(s) => (*source, told[track]) = (Some(s), false),
                    Err(e) => {
                        if !std::mem::replace(&mut told[track], true) {
                            problem(explain(track, &e));
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn explain(track: usize, e: &Error) -> String {
    match (track, e.code()) {
        (MICROPHONE, E_ACCESSDENIED) => "Windows does not let Snapich use the microphone. Allow desktop apps in \
             Settings, Privacy & security, Microphone."
            .into(),
        (MICROPHONE, E_NOTFOUND) => "There is no microphone, so the recording has none.".into(),
        (MICROPHONE, _) => format!("The microphone can't be recorded: {}", e.message()),
        (_, E_NOTFOUND) => "This computer has nothing to play sound on, so its sound can't be recorded.".into(),
        _ => format!("The computer's sound can't be recorded: {}", e.message()),
    }
}

fn default_device(devices: &IMMDeviceEnumerator, track: usize) -> Result<(IMMDevice, String)> {
    unsafe {
        let flow = if track == SYSTEM { eRender } else { eCapture };
        let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
        let id = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok((device, text))
    }
}

struct Source {
    id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Source {
    fn open(devices: &IMMDeviceEnumerator, track: usize) -> Result<Source> {
        unsafe {
            let (device, id) = default_device(devices, track)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            const FLOAT: u16 = 3; // WAVE_FORMAT_IEEE_FLOAT
            let format = WAVEFORMATEX {
                wFormatTag: FLOAT,
                nChannels: 2,
                nSamplesPerSec: crate::mixer::RATE as u32,
                nAvgBytesPerSec: crate::mixer::RATE as u32 * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // Windows converts from whatever the device uses.
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if track == SYSTEM {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, crate::mf::SECOND, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Source { id, client, capture })
        }
    }

    /// Sends on everything that was heard since the last call.
    fn read(&self, track: usize, to: &Sender<Packet>) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))?;
                let has = |f: _AUDCLNT_BUFFERFLAGS| flags & f.0 as u32 != 0;
                let mut time = time as i64;
                let long = frames as i64 * crate::mf::SECOND / crate::mixer::RATE;
                let arrived = crate::recorder::clock() - long;
                // Some drivers give times that make no sense, which would put the sound in the wrong
                // place or nowhere at all.
                let odd = !(-crate::mf::SECOND / 10..2 * crate::mf::SECOND).contains(&(arrived - time));
                if has(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR) || odd {
                    time = arrived;
                }
                if !has(AUDCLNT_BUFFERFLAGS_SILENT) && !data.is_null() {
                    let sound = std::slice::from_raw_parts(data.cast::<[f32; 2]>(), frames as usize).to_vec();
                    let _ = to.send(Packet { track, time, lag: arrived - time, sound });
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// The thread that listens. Stops when dropped.
pub struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    pub fn start(
        switches: Arc<[AtomicBool; 2]>, to: Sender<Packet>, problem: impl Fn(String) + Send + 'static,
    ) -> Listener {
        let stop = Arc::new(AtomicBool::new(false));
        let theirs = stop.clone();
        let thread = std::thread::spawn(move || listen(&switches, &theirs, to, problem));
        Listener { stop, thread: Some(thread) }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = self.thread.take().map(|t| t.join());
    }
}
