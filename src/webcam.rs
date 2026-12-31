//! The webcam. During a recording its picture floats on the screen, where it can be moved and
//! resized. The recorder leaves that window out and draws the picture in itself at the same
//! place, so that it is also there when only one window is recorded.

use crate::capture::Bitmap;
use crate::pixels::Rect;
use crate::webcam_model::{resized, stamp, Picture, Place};
use crate::{app, desktop};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, Result, HRESULT};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The camera has stopped working.
const WM_LOST: u32 = WM_APP + 1;
/// How near to the edge the mouse resizes instead of moves.
const EDGE: i32 = 12;
const MARGIN: i32 = 24;
const NO_CAMERA: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// The webcam as it goes into the video. Its place is counted from the top left of what is recorded.
#[derive(Clone)]
pub struct Face {
    pub pixels: Arc<Vec<u32>>,
    pub w: i32,
    pub h: i32,
    pub x: i32,
    pub y: i32,
    /// Different for every change.
    pub number: u64,
}

/// The newest picture from the camera.
static PICTURE: Mutex<Option<Arc<Picture>>> = Mutex::new(None);
static FACE: Mutex<Option<Face>> = Mutex::new(None);
/// The window that shows the camera, for its thread. Zero if there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The webcam is on, but there is no picture yet.
static STARTING: AtomicBool = AtomicBool::new(false);

struct Camera {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

struct View {
    hwnd: HWND,
    /// Where the webcam may be, in desktop coordinates.
    area: Rect,
    /// The top left corner of what is recorded.
    origin: (i32, i32),
    /// The window that is recorded, which can move.
    window: Option<HWND>,
    margin: i32,
    /// Where the webcam is, once the shape of its pictures is known.
    rect: Option<Rect>,
    place: Place,
    camera: (i32, i32),
    /// The picture that is on the screen.
    shown: Option<Arc<Picture>>,
    drag: Option<Drag>,
    number: u64,
}

#[derive(Clone, Copy)]
enum Drag {
    /// From the mouse to the top left corner.
    Move(i32, i32),
    /// From the mouse to the edge, both seen from the middle.
    Size(i32),
}

thread_local! {
    static CAMERA: RefCell<Option<Camera>> = const { RefCell::new(None) };
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut View) -> T) -> Option<T> {
    // Not while it is in use further up, which happens when Windows calls back.
    VIEW.with(|v| v.try_borrow_mut().ok().and_then(|mut v| v.as_mut().map(f)))
}

// ---- For the recorder ----

/// The webcam as it is now, if it is on.
pub fn face() -> Option<Face> {
    FACE.lock().unwrap().clone()
}

/// Cameras need a moment to start. Waits for the first picture, but not for long.
pub fn wait_until_ready() {
    let since = Instant::now();
    while STARTING.load(Relaxed) && since.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ---- Starting and stopping ----

/// Turns the camera on. Problems are told once its picture is wanted on the screen.
pub fn start(name: &str) {
    CAMERA.with_borrow_mut(|c| {
        if c.as_ref().is_some_and(|c| !c.thread.is_finished() && !c.stop.load(Relaxed)) {
            return;
        }
        let before = c.take();
        let stop = Arc::new(AtomicBool::new(false));
        let (theirs, name) = (stop.clone(), name.to_string());
        let thread = std::thread::spawn(move || {
            // A camera can only be opened again once it has been closed.
            if let Some(c) = before {
                let _ = c.thread.join();
            }
            let result = source::run(&name, &theirs, |p| {
                if !theirs.load(Relaxed) {
                    *PICTURE.lock().unwrap() = Some(Arc::new(p));
                }
            });
            if let (Err(e), false) = (result, theirs.load(Relaxed)) {
                // Its window may only be about to open.
                let since = Instant::now();
                while WINDOW.load(Relaxed) == 0 && since.elapsed() < Duration::from_secs(60) && !theirs.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                lost(e.code());
            }
        });
        *c = Some(Camera { stop, thread });
    });
}

fn lost(why: HRESULT) {
    let hwnd = WINDOW.load(Relaxed);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_LOST, WPARAM(0), LPARAM(why.0 as isize));
        }
    }
}

/// Shows the webcam for a recording. It stays inside `area`, which moves along with `window`.
/// `origin` is the top left corner of what is recorded.
pub fn show(area: Rect, origin: (i32, i32), window: Option<HWND>, place: Place) -> Result<()> {
    hide();
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("SnapichWebcam"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName, w!("Snapich webcam"), WS_POPUP, area.left, area.top, 1, 1,
            None, None, Some(instance), None,
        )?;
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let margin = MARGIN * desktop::dpi_at((area.left, area.top)) / 96;
        VIEW.set(Some(View { hwnd, area, origin, window, margin, rect: None, place, camera: (16, 9), shown: None, drag: None, number: 0 }));
        STARTING.store(true, Relaxed);
        WINDOW.store(hwnd.0 as isize, Relaxed);
        // Looks for new pictures. Unlike posted messages, a timer never holds up the mouse.
        SetTimer(Some(hwnd), 1, 15, None);
        Ok(())
    }
}

/// Whether it is there, or about to be.
pub fn is_shown() -> bool {
    WINDOW.load(Relaxed) != 0
}

fn hide() {
    WINDOW.store(0, Relaxed);
    STARTING.store(false, Relaxed);
    if let Some(v) = VIEW.take() {
        unsafe {
            let _ = DestroyWindow(v.hwnd);
        }
    }
    *FACE.lock().unwrap() = None;
}

/// Turns the camera off and takes its picture away.
pub fn stop() {
    hide();
    CAMERA.with_borrow(|c| c.iter().for_each(|c| c.stop.store(true, Relaxed)));
    *PICTURE.lock().unwrap() = None;
}

/// The names of all cameras.
pub fn names() -> Vec<String> {
    source::names()
}

fn explain(code: HRESULT) -> String {
    match code {
        E_ACCESSDENIED => "Windows does not let Snapich use the webcam. Allow desktop apps in Settings, Privacy & security, Camera.".into(),
        NO_CAMERA => "There is no webcam, so the recording has none.".into(),
        c => format!("The webcam can't be used. Another program may be using it. ({:#010x})", c.0),
    }
}

// ---- The picture on the screen ----

/// Shows the newest picture if it is a new one, or if the recorded window has moved.
fn look(v: &mut View) -> Result<()> {
    let newest = PICTURE.lock().unwrap().clone();
    let new = newest.as_ref().map(Arc::as_ptr) != v.shown.as_ref().map(Arc::as_ptr);
    let moved = v.window.and_then(desktop::window_rect).is_some_and(|now| now != v.area);
    if v.number % 8 == 0 {
        stay_on_top(v);
    }
    if new || moved { draw(v) } else { Ok(()) }
}

/// Other windows can be "always on top" too, and would hide it. Our own may, such as the bar.
fn stay_on_top(v: &View) {
    let Some(r) = v.rect else { return };
    unsafe {
        let above = WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
        let mut owner = 0;
        GetWindowThreadProcessId(above, Some(&mut owner));
        if owner != GetCurrentProcessId() {
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(v.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
        }
    }
}

/// Shows the newest picture and passes it on to the recorder.
fn draw(v: &mut View) -> Result<()> {
    let Some(picture) = PICTURE.lock().unwrap().clone() else { return Ok(()) };
    v.camera = (picture.w, picture.h);
    v.shown = Some(picture.clone());
    // Follows the recorded window, except while that is minimized.
    if let Some(now) = v.window.and_then(desktop::window_rect) {
        let (dx, dy) = (now.left - v.area.left, now.top - v.area.top);
        v.rect = v.rect.map(|r| r.offset(dx, dy));
        v.area = now;
        v.origin = (now.left, now.top);
    }
    let r = v.rect.unwrap_or_else(|| v.place.rect(v.area, v.margin, v.camera)).inside(&v.area);
    v.rect = Some(r);
    let pixels = Arc::new(stamp(&picture, r.width(), r.height(), v.place.round));
    let mut b = Bitmap::new(r.width(), r.height())?;
    b.pixels_mut().copy_from_slice(&pixels);
    unsafe {
        let (at, size) = (POINT { x: r.left, y: r.top }, SIZE { cx: r.width(), cy: r.height() });
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let _ = UpdateLayeredWindow(
            v.hwnd, None, Some(&at), Some(&size), Some(b.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
        );
        if v.number == 0 {
            let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
        }
    }
    v.number += 1;
    let (x, y) = (r.left - v.origin.0, r.top - v.origin.1);
    *FACE.lock().unwrap() = Some(Face { pixels, w: r.width(), h: r.height(), x, y, number: v.number });
    STARTING.store(false, Relaxed);
    Ok(())
}

/// Half the height that would put the edge under the mouse, and whether the mouse is at the edge.
fn edge(v: &View, p: (i32, i32)) -> (i32, bool) {
    let Some(r) = v.rect else { return (0, false) };
    let (dx, dy) = ((2 * p.0 - r.left - r.right).abs() as f64 / 2.0, (2 * p.1 - r.top - r.bottom).abs() as f64 / 2.0);
    let half = if v.place.round { dx.hypot(dy) } else { dy.max(dx * r.height() as f64 / r.width() as f64) };
    let near = EDGE * desktop::dpi_at(p) / 96;
    (half as i32, half as i32 > r.height() / 2 - near)
}

fn resize(v: &mut View, height: i32) {
    let widest = if v.place.round { v.area.width() } else { v.area.width() * v.camera.1 / v.camera.0.max(1) };
    let limit = v.area.height().min(widest);
    if let Some(r) = v.rect {
        v.rect = Some(resized(r, height.min(limit), v.place.round, v.camera));
        let _ = draw(v);
    }
}

/// Where the mouse was at the time of the message that is being handled.
fn mouse() -> (i32, i32) {
    let p = unsafe { GetMessagePos() };
    (p as i16 as i32, (p >> 16) as i16 as i32)
}

/// Remembers where the webcam is for the next recording.
fn remember(v: &mut View) -> Option<Place> {
    v.place = Place::of(v.rect?, v.area, v.margin, v.place.round);
    Some(v.place)
}

fn store() {
    if let Some(place) = with(remember).flatten() {
        app::webcam_placed(place);
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => _ = with(|v| _ = look(v)),
        WM_LOST => {
            stop();
            app::webcam_lost(&explain(HRESULT(lp.0 as i32)));
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => unsafe {
            let at_edge = with(|v| matches!(v.drag, Some(Drag::Size(_))) || v.drag.is_none() && edge(v, desktop::cursor()).1);
            SetCursor(LoadCursorW(None, if at_edge == Some(true) { IDC_SIZENWSE } else { IDC_SIZEALL }).ok());
            return LRESULT(1);
        },
        WM_LBUTTONDOWN => {
            let p = mouse();
            with(|v| {
                let Some(r) = v.rect else { return };
                let (half, at_edge) = edge(v, p);
                v.drag = Some(if at_edge { Drag::Size(r.height() / 2 - half) } else { Drag::Move(r.left - p.0, r.top - p.1) });
            });
            unsafe { SetCapture(hwnd) };
        }
        WM_MOUSEMOVE => {
            let p = mouse();
            with(|v| match (v.drag, v.rect) {
                (Some(Drag::Move(dx, dy)), Some(r)) => {
                    v.rect = Some(r.offset(p.0 + dx - r.left, p.1 + dy - r.top));
                    let _ = draw(v);
                }
                (Some(Drag::Size(off)), _) => {
                    let half = edge(v, p).0 + off;
                    resize(v, half * 2);
                }
                _ => {}
            });
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            if with(|v| v.drag.take().is_some()) == Some(true) {
                unsafe { _ = ReleaseCapture() };
                store();
            }
        }
        WM_MOUSEWHEEL => {
            let turns = (wp.0 >> 16) as i16 as f64 / 120.0;
            with(|v| {
                let height = v.rect.map_or(0, |r| r.height());
                resize(v, (height as f64 * 1.1f64.powf(turns)).round() as i32);
            });
            store();
        }
        WM_LBUTTONDBLCLK => {
            with(|v| {
                v.place.round = !v.place.round;
                resize(v, v.rect.map_or(0, |r| r.height()));
            });
            store();
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

// ---- The camera ----

#[cfg(not(feature = "test-camera"))]
mod source {
    use super::*;
    use crate::mf::{Mf, Reader};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    pub fn names() -> Vec<String> {
        let cameras = Mf::start().and_then(|mf| mf.cameras());
        cameras.unwrap_or_default().into_iter().map(|c| c.0).collect()
    }

    /// Passes on every picture until it is told to stop.
    pub fn run(name: &str, stop: &AtomicBool, mut show: impl FnMut(Picture)) -> Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mf = Mf::start()?;
        let mut cameras = mf.cameras()?;
        if cameras.is_empty() {
            return Err(NO_CAMERA.into());
        }
        // The first one, if the chosen one is not there.
        let camera = cameras.swap_remove(cameras.iter().position(|c| c.0 == name).unwrap_or(0));
        let mut camera = Reader::open(&mf, &camera.1)?;
        while !stop.load(Relaxed) {
            show(camera.picture()?);
        }
        Ok(())
    }
}

/// Stands in for a camera in tests: red on the left, green on the right, and a white line
/// that moves down.
#[cfg(feature = "test-camera")]
mod source {
    use super::*;

    pub fn names() -> Vec<String> {
        vec!["Test camera".into(), "Another camera".into()]
    }

    pub fn run(name: &str, stop: &AtomicBool, mut show: impl FnMut(Picture)) -> Result<()> {
        std::thread::sleep(Duration::from_millis(700));
        if name == "Another camera" {
            return Err(E_ACCESSDENIED.into());
        }
        for i in 0.. {
            if stop.load(Relaxed) {
                break;
            }
            let color = |x: i32, y: i32| if (y - i * 8).rem_euclid(720) < 16 { 0xffffff } else if x < 640 { 0xc81e1e } else { 0x1ea01e };
            let pixels = (0..720).flat_map(|y| (0..1280).map(move |x| color(x, y))).collect();
            show(Picture { pixels, w: 1280, h: 720 });
            std::thread::sleep(Duration::from_millis(33));
        }
        Ok(())
    }
}
