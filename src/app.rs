//! The tray icon, the hotkeys and what happens to a finished capture. One hidden window, created
//! at startup, does all of it and doubles as the selection screen, so showing that is quick.

use crate::recorder::{Event, Job, Recorder, Target};
use crate::mf::SECOND;
use crate::notice::Saved;
use crate::overlay::{self, Picked, Picture};
use crate::settings::{Format, Hotkey, Settings, ALT, CTRL, SHIFT};
use crate::{
    capture, desktop, editor, images, library, library_model, notice, output, pixels, record_bar, recorder, settings_window, startup, trim, video_editor, webcam,
};
use crate::webcam_model::Place;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{w, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_SAVE_FAILED: u32 = WM_APP + 2;
const WM_SAVED: u32 = WM_APP + 3;
const WM_RECORDED: u32 = WM_APP + 4;
const WM_RECOVERED: u32 = WM_APP + 5;
const WM_PROBLEM: u32 = WM_APP + 6;
const HOTKEY_CAPTURE: i32 = 1;
const HOTKEY_FULL_SCREEN: i32 = 2;
const CMD_CAPTURE: usize = 1;
const CMD_FULL_SCREEN: usize = 5;
const CMD_SETTINGS: usize = 6;
const CMD_LIBRARY: usize = 7;
const CMD_RECORD: usize = 8;
const CMD_EDIT: usize = 9;
const CMD_FOLDER: usize = 2;
const CMD_QUIT: usize = 4;

thread_local! {
    static SETTINGS: RefCell<Settings> = RefCell::new(Settings::default());
    static SAVES: RefCell<Vec<JoinHandle<()>>> = const { RefCell::new(Vec::new()) };
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
    static MAIN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

struct Recording {
    recorder: Recorder,
    paused: bool,
    stopping: bool,
    /// For the webcam: where it may be, the top left corner of what is recorded, and the window if it is one.
    area: pixels::Rect,
    origin: (i32, i32),
    window: Option<HWND>,
}

/// What the recording bar shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Progress {
    Recording(Duration),
    Paused(Duration),
    Saving,
}

pub fn main() {
    if let Err(e) = run() {
        message(&format!("Snapich could not start.\n\n{e}"), MB_ICONERROR);
    }
}

/// Opening a different Snapich, such as a newer one, takes the place of the one that is running,
/// which first saves what it is working on. False if it is this same program, or won't close.
fn replace_other_version() -> bool {
    unsafe {
        let Ok(window) = FindWindowW(w!("SnapichWindow"), None) else { return false };
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let Ok(other) = OpenProcess(access, false, id) else { return false };
        let (mut path, mut len) = ([0u16; 1024], 1024);
        let known = QueryFullProcessImageNameW(other, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let path = String::from_utf16_lossy(&path[..len as usize]);
        let ours = std::env::current_exe().unwrap_or_default().display().to_string();
        let closed = known.is_ok()
            && path.to_lowercase() != ours.to_lowercase()
            && PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
            && WaitForSingleObject(other, 20_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(other);
        closed
    }
}

pub fn message(text: &str, icon: MESSAGEBOX_STYLE) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Snapich"), icon);
    }
}

fn run() -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // for the folder picker
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        stay_responsive();
        let _mutex = CreateMutexW(None, false, w!("Local\\SnapichSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let normal_start = std::env::args().nth(1).is_none_or(|a| a == "--background");
            if !normal_start || !replace_other_version() {
                message("Snapich is already running. Look for its icon near the clock.", MB_ICONINFORMATION);
                return Ok(());
            }
        }

        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: w!("SnapichWindow"),
            ..Default::default()
        };
        RegisterClassW(&class);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("Snapich"),
            WS_POPUP,
            0, 0, 0, 0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        MAIN.set(hwnd);
        let off = BOOL::from(true);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            size_of::<BOOL>() as u32,
        );

        let args: Vec<String> = std::env::args().collect();
        if let Some(text) = settings_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            SETTINGS.set(Settings::parse(&text));
        }
        let settings = SETTINGS.with_borrow(|s| s.clone());
        // `snapich.exe --recover broken.mp4 fixed.mp4` saves a recording that was cut off.
        if args.len() == 4 && args[1] == "--recover" {
            if let Err(e) = recorder::recover(args[2].as_ref(), args[3].as_ref()) {
                let _ = std::fs::write(format!("{}.txt", args[3]), format!("{e:?}"));
            }
            return Ok(());
        }
        // `snapich.exe --trim video.mp4 name 0-1.5 3-4` saves two parts of a video as name.mp4, in the same folder.
        if args.len() >= 5 && args[1] == "--trim" {
            trim_and_exit(&args);
            return Ok(());
        }
        // `snapich.exe --record video.mp4 5` records the main screen for five seconds and exits.
        // With a window title as a fourth word, it records that window.
        if args.len() >= 4 && args[1] == "--record" {
            record_and_exit(&args);
            return Ok(());
        }

        add_tray_icon(hwnd);
        match register_hotkeys(hwnd, &settings) {
            Ok(()) if args.iter().any(|a| a == startup::ARGUMENT) => {}
            Ok(()) => notify(hwnd, &format!("{} is ready. Press {} to capture.", env!("CARGO_PKG_VERSION"), hotkey_name(settings.select))),
            Err(e) => notify(hwnd, &format!("{e} Choose another in Settings, or right click the Snapich icon to capture.")),
        }

        recover_recordings(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if settings_window::handles(&msg) || library::handles(&msg) || editor::handles(&msg) || video_editor::handles(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        finish_work();
        Ok(())
    }
}

/// Windows slows down programs that sit in the background, which is where this one lives.
/// It uses no processor time while idle, so ask to run at full speed when the hotkey comes.
fn stay_responsive() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        let me = GetCurrentProcess();
        let size = size_of_val(&state) as u32;
        let _ = SetProcessInformation(me, ProcessPowerThrottling, (&raw const state).cast(), size);
        let _ = SetPriorityClass(me, ABOVE_NORMAL_PRIORITY_CLASS);
    }
}

/// Ends a recording and lets everything that is still being written finish.
fn finish_work() {
    editor::save_now();
    video_editor::stop();
    if let Some(r) = RECORDING.take() {
        r.recorder.stop();
        r.recorder.wait();
    }
    webcam::stop();
    for t in SAVES.take() {
        let _ = t.join();
    }
}

/// Saves recordings that a crash or power cut interrupted.
fn recover_recordings(hwnd: HWND) {
    let Ok(dir) = output::work_dir() else { return };
    let files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    if files.is_empty() {
        return;
    }
    let (Ok(to), target) = (captures_dir(), hwnd.0 as isize) else { return };
    std::thread::spawn(move || {
        let mut saved = 0;
        for file in files {
            let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            saved += recorder::recover(&file, &output::free_path(&to, &name, "mp4")).is_ok() as usize;
        }
        if saved > 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(target as *mut _)), WM_RECOVERED, WPARAM(saved), LPARAM(0));
            }
        }
    });
}

/// The name for a new capture, without its extension.
fn new_name(window: Option<HWND>) -> String {
    library_model::capture_name(&window.map(desktop::title).unwrap_or_default(), &output::timestamp())
}

fn start_recording(hwnd: HWND, target: Target, window: Option<HWND>) {
    let screen_or_window = match target {
        Target::Area(r) => r,
        Target::Window(h) => desktop::window_rect(HWND(h as *mut _)).unwrap_or(desktop::screen_at(desktop::cursor())),
    };
    let name = new_name(window);
    let (dir, work) = match (captures_dir(), output::work_dir()) {
        (Ok(d), Ok(w)) => (d, w),
        (Err(e), _) | (_, Err(e)) => {
            webcam::stop();
            return notify(hwnd, &format!("Could not start recording: {e}"));
        }
    };
    let whole = matches!(target, Target::Area(r) if r == desktop::screen_at((r.left, r.top)));
    let outline = matches!(target, Target::Area(_)) && !whole;
    // First, so that the bar stays above it. The bar can turn it on later too.
    let window = match target {
        Target::Window(h) => Some(HWND(h as *mut _)),
        _ => None,
    };
    let area = if whole { desktop::work_area_at((screen_or_window.left, screen_or_window.top)) } else { screen_or_window };
    let origin = (screen_or_window.left, screen_or_window.top);
    show_webcam(area, origin, window);
    // Up before the recording starts, so that it is not in the first pictures on older Windows.
    if let Err(e) = record_bar::open(screen_or_window, outline) {
        webcam::stop();
        return notify(hwnd, &format!("Could not start recording: {e}"));
    }
    let (fps, sound) = SETTINGS.with_borrow(|s| (s.fps, s.sound));
    let to = hwnd.0 as isize;
    let job = Job {
        target,
        work_file: output::free_path(&work, &name, "mp4"),
        result: output::free_path(&dir, &name, "mp4"),
        fps,
        sound,
    };
    let recorder = Recorder::start(job, move |event| {
        // The window's thread takes the box back.
        let (msg, data) = match event {
            Event::Done(r) => (WM_RECORDED, Box::into_raw(Box::new(r.map(|(path, stats)| (path, stats.sound_track)))) as isize),
            Event::Problem(p) => (WM_PROBLEM, Box::into_raw(Box::new(p)) as isize),
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(to as *mut _)), msg, WPARAM(0), LPARAM(data));
        }
    });
    RECORDING.set(Some(Recording { recorder, paused: false, stopping: false, area, origin, window }));
}

fn is_recording() -> bool {
    RECORDING.with_borrow(|r| r.is_some())
}

pub fn progress() -> Progress {
    RECORDING.with_borrow(|r| match r {
        Some(r) if !r.stopping && r.paused => Progress::Paused(r.recorder.elapsed()),
        Some(r) if !r.stopping => Progress::Recording(r.recorder.elapsed()),
        _ => Progress::Saving,
    })
}

pub fn pause_or_resume() {
    RECORDING.with_borrow_mut(|r| {
        if let Some(r) = r {
            r.paused = !r.paused;
            r.recorder.pause(r.paused);
        }
    });
    record_bar::refresh();
}

/// Whether the computer's sound or the microphone is recorded.
pub fn records(track: usize) -> bool {
    SETTINGS.with_borrow(|s| s.sound[track])
}

/// Turns the computer's sound or the microphone on or off, now and for later recordings.
pub fn switch_sound(track: usize) {
    SETTINGS.with_borrow_mut(|s| {
        s.sound[track] = !s.sound[track];
        let _ = store(s); // if that fails, it still counts until the app closes
    });
    apply_sound();
}

pub fn webcam_is_on() -> bool {
    SETTINGS.with_borrow(|s| s.webcam)
}

/// Turns the webcam on or off, now and for later recordings.
pub fn switch_webcam() {
    // One that failed is still on in the settings, and can be tried again.
    let on = if is_recording() { webcam::is_shown() } else { webcam_is_on() };
    SETTINGS.with_borrow_mut(|s| {
        s.webcam = !on;
        let _ = store(s);
    });
    apply_webcam();
}

fn apply_webcam() {
    match RECORDING.with_borrow(|r| r.as_ref().map(|r| (r.area, r.origin, r.window))) {
        _ if !webcam_is_on() => webcam::stop(),
        Some((area, origin, window)) => show_webcam(area, origin, window),
        None if overlay::is_open() => prepare_webcam(true),
        None => {}
    }
    record_bar::refresh();
}

/// Turns the camera on while an area is being chosen, since it needs a moment, or off again.
pub fn prepare_webcam(on: bool) {
    if on && webcam_is_on() {
        webcam::start(&SETTINGS.with_borrow(|s| s.camera.clone()));
    } else if !is_recording() {
        webcam::stop();
    }
}

fn show_webcam(area: pixels::Rect, origin: (i32, i32), window: Option<HWND>) {
    if webcam_is_on() {
        let (camera, place) = SETTINGS.with_borrow(|s| (s.camera.clone(), s.webcam_place));
        webcam::start(&camera);
        let _ = webcam::show(area, origin, window, place); // a recording without it is better than none
    }
}

/// The webcam has been moved or changed, which is kept for later recordings.
pub fn webcam_placed(place: Place) {
    SETTINGS.with_borrow_mut(|s| {
        s.webcam_place = place;
        let _ = store(s);
    });
}

pub fn webcam_place() -> Place {
    SETTINGS.with_borrow(|s| s.webcam_place)
}

/// The recording goes on without it.
pub fn webcam_lost(why: &str) {
    record_bar::refresh();
    notify(MAIN.get(), why);
}

fn apply_sound() {
    RECORDING.with_borrow(|r| {
        if let Some(r) = r {
            SETTINGS.with_borrow(|s| r.recorder.switch_sound(s.sound));
        }
    });
    record_bar::refresh();
}

pub fn stop_recording() {
    RECORDING.with_borrow_mut(|r| {
        if let Some(r) = r {
            r.stopping = true;
            r.recorder.stop();
        }
    });
    record_bar::refresh();
}

fn recording_done(hwnd: HWND, result: std::result::Result<(PathBuf, bool), String>) {
    if let Some(r) = RECORDING.take() {
        r.recorder.wait();
    }
    webcam::stop();
    record_bar::close();
    match result {
        Ok((path, has_sound)) => {
            let file = library_model::file_drop(&[path.display().to_string()]);
            let copied = output::copy(hwnd, &[(output::CF_HDROP, file)]).is_ok();
            if !has_sound {
                notify(hwnd, "Recording saved, but something went wrong with the sound. Click here to see it in the library.");
            }
            let target = hwnd.0 as isize;
            std::thread::spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let room = (notice::PICTURE.0 as u32, notice::PICTURE.1 as u32);
                let small = images::thumbnail(&path, room).map_or((vec![0x404040; 16 * 9], 16, 9), |t| {
                    (t.bgr.chunks(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])).collect(), t.w as i32, t.h as i32)
                });
                let saved = Box::into_raw(Box::new(Saved { path, edit: false, copied, small }));
                let _ = PostMessageW(Some(HWND(target as *mut _)), WM_SAVED, WPARAM(0), LPARAM(saved as isize));
            });
        }
        Err(e) => notify(hwnd, &format!("The recording stopped: {e}")),
    }
    library::changed();
}

/// Records without any windows of our own, and writes a report next to the video.
/// A fifth word "mic" adds the microphone.
fn record_and_exit(args: &[String]) {
    let file = PathBuf::from(&args[2]);
    let target = match args.get(4) {
        Some(title) if !title.is_empty() => match unsafe { FindWindowW(None, &HSTRING::from(title.as_str())) } {
            Ok(h) => Target::Window(h.0 as isize),
            Err(_) => return,
        },
        _ => Target::Area(desktop::screen_at((0, 0))),
    };
    let report = file.with_extension("txt");
    let video = file.clone();
    let job = Job {
        target,
        work_file: file.with_extension("part.mp4"),
        result: file,
        fps: 30,
        sound: [true, args.get(5).is_some_and(|a| a == "mic")],
    };
    let recorder = Recorder::start(job, move |event| {
        use std::io::Write;
        let line = match event {
            Event::Problem(p) => format!("Problem: {p}\n"),
            Event::Done(r) => format!("{r:#?}\n"),
        };
        let report = std::fs::OpenOptions::new().create(true).append(true).open(&report);
        let _ = report.map(|mut f| f.write_all(line.as_bytes()));
    });
    std::thread::sleep(Duration::from_secs(args[3].parse().unwrap_or(5)));
    recorder.stop();
    recorder.wait();
    let small = images::thumbnail(&video, (200, 130)).map(|t| (t.w, t.h));
    let length = images::length(&video);
    let more = std::fs::OpenOptions::new().append(true).open(video.with_extension("txt"));
    let _ = more.map(|mut f| std::io::Write::write_all(&mut f, format!("thumbnail {small:?} length {length:?}\n").as_bytes()));
}

fn trim_and_exit(args: &[String]) {
    let time = |s: &str| s.parse::<f64>().map(|t| (t * SECOND as f64) as i64).ok();
    let pieces: Vec<_> = args[4..].iter().filter_map(|p| p.split_once('-').and_then(|(a, b)| Some((time(a)?, time(b)?)))).collect();
    let file = PathBuf::from(&args[2]);
    if let Err(e) = trim::save(&file, &args[3], &pieces, &Default::default()) {
        let _ = std::fs::write(file.with_file_name(format!("{}.txt", args[3])), format!("{e:?}"));
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn copy_text(dst: &mut [u16], text: &str) {
    let end = dst.len() - 1;
    for (d, c) in dst[..end].iter_mut().zip(text.encode_utf16()) {
        *d = c;
    }
}

fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let mut d = tray_data(hwnd);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        d.hIcon = LoadImageW(Some(instance.into()), PCWSTR(1 as *const u16), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_default();
        copy_text(&mut d.szTip, concat!("Snapich ", env!("CARGO_PKG_VERSION"), ": click for the library"));
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
        let _ = DestroyIcon(d.hIcon); // the shell keeps its own copy
    }
}

fn notify(hwnd: HWND, text: &str) {
    let mut d = tray_data(hwnd);
    d.uFlags = NIF_INFO;
    copy_text(&mut d.szInfoTitle, "Snapich");
    copy_text(&mut d.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
    }
}

fn tray_menu(hwnd: HWND) {
    let s = SETTINGS.with_borrow(|s| s.clone());
    let label = |text: &str, h: Hotkey| {
        let key = if h.is_none() { String::new() } else { format!("\t{}", hotkey_name(h)) };
        HSTRING::from(format!("{text}{key}"))
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE, &label("Capture area or window", s.select));
        let _ = AppendMenuW(menu, MF_STRING, CMD_FULL_SCREEN, &label("Capture full screen", s.full_screen));
        let record = if is_recording() { w!("Stop recording") } else { w!("Record video") };
        let _ = AppendMenuW(menu, MF_STRING, CMD_RECORD, record);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_LIBRARY, w!("Library"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_EDIT, w!("Edit last capture"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_FOLDER, w!("Open captures folder"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd); // otherwise the menu does not close when clicking away
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

fn start_capture(hwnd: HWND, video: bool) {
    if is_recording() {
        return stop_recording();
    }
    if overlay::is_open() || settings_window::is_open() {
        return;
    }
    notice::close();
    if let Err(e) = overlay::show(hwnd, video) {
        notify(hwnd, &format!("Could not capture the screen: {e}"));
    }
}

/// Captures the screen the mouse is on, without showing the selection screen.
fn capture_full_screen(hwnd: HWND) {
    if overlay::is_open() || settings_window::is_open() {
        return;
    }
    notice::close();
    let r = desktop::screen_at(desktop::cursor());
    match capture::gdi(r.left, r.top, r.width(), r.height()) {
        Ok(img) => deliver(hwnd, Picture::crop(&img, r.offset(-r.left, -r.top)), None, false),
        Err(e) => notify(hwnd, &format!("Could not capture the screen: {e}")),
    }
}

fn picked(hwnd: HWND, choice: Option<Picked>) {
    match choice {
        Some(Picked::Picture(p, window)) => deliver(hwnd, p, window, overlay::wants_edit()),
        Some(Picked::Video(target, window)) => start_recording(hwnd, target, window),
        None if overlay::is_open() => {}
        None => prepare_webcam(false),
    }
}

/// Copies a picture to the clipboard and saves it in the background, which ends in `WM_SAVED`.
fn deliver(hwnd: HWND, Picture { rgb, w, h }: Picture, window: Option<HWND>, edit: bool) {
    let copied = output::copy(hwnd, &[(output::CF_DIB, pixels::dib_from_rgb(&rgb, w, h))]);
    if let Err(e) = &copied {
        notify(hwnd, &format!("Could not copy to the clipboard: {e}"));
    }
    let name = new_name(window);
    let settings = SETTINGS.with_borrow(|s| s.clone());
    let (target, copied) = (hwnd.0 as isize, copied.is_ok());
    let save = std::thread::spawn(move || {
        // JPEG has a size limit that a very wide desktop can exceed; PNG does not.
        let jpeg = (settings.format == Format::Jpeg).then(|| pixels::encode_jpeg(&rgb, w, h).ok()).flatten();
        let result = match jpeg {
            Some(bytes) => Ok((bytes, Format::Jpeg)),
            None => pixels::encode_png(&rgb, w, h).map(|b| (b, Format::Png)).map_err(std::io::Error::other),
        }
        .and_then(|(bytes, format)| {
            output::save(&output::captures_dir(&settings.folder)?, &name, format.extension(), &bytes)
        });
        let (msg, lp) = match result {
            Ok(path) => {
                let small = pixels::shrink(&rgb, w, h, notice::PICTURE);
                (WM_SAVED, Box::into_raw(Box::new(Saved { path, edit, copied, small })) as isize)
            }
            Err(e) => (WM_SAVE_FAILED, Box::into_raw(Box::new(e.to_string())) as isize),
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(0), LPARAM(lp));
        }
    });
    SAVES.with_borrow_mut(|s| {
        s.retain(|t| !t.is_finished());
        s.push(save);
    });
}

fn settings_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Snapich").join("settings.txt"))
}

pub fn hotkey_name(h: Hotkey) -> String {
    h.name(|key| unsafe {
        let scan = MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) as i32;
        let extended = matches!(key, 0x21..=0x28 | 0x2d | 0x2e) as i32; // arrows, Insert and so on
        let mut buf = [0u16; 32];
        let len = GetKeyNameTextW(scan << 16 | extended << 24, &mut buf);
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    })
}

/// Shown in the library while it is empty.
pub fn how_to_capture() -> String {
    let h = SETTINGS.with_borrow(|s| s.select);
    if h.is_none() {
        "No captures yet. Right click the Snapich icon near the clock to take one.".into()
    } else {
        format!("No captures yet. Press {} to take one.", hotkey_name(h))
    }
}

fn unregister_hotkeys(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_CAPTURE);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_FULL_SCREEN);
    }
}

/// Registers both hotkeys. If one is taken, the other still works.
fn register_hotkeys(hwnd: HWND, s: &Settings) -> std::result::Result<(), String> {
    unregister_hotkeys(hwnd);
    let mut result = Ok(());
    for (id, h) in [(HOTKEY_CAPTURE, s.select), (HOTKEY_FULL_SCREEN, s.full_screen)] {
        if h.is_none() {
            continue;
        }
        let mut modifiers = MOD_NOREPEAT;
        for (bit, m) in [(SHIFT, MOD_SHIFT), (CTRL, MOD_CONTROL), (ALT, MOD_ALT)] {
            if h.modifiers() & bit != 0 {
                modifiers |= m;
            }
        }
        if unsafe { RegisterHotKey(Some(hwnd), id, modifiers, h.key() as u32) }.is_err() {
            result = Err(format!("Another program already uses {}.", hotkey_name(h)));
        }
    }
    result
}

fn store(settings: &Settings) -> std::result::Result<(), String> {
    let file = settings_file().ok_or("there is no settings folder")?;
    std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(file, settings.to_text()).map_err(|e| e.to_string())
}

/// Checks, applies and stores new settings. On failure nothing changes.
pub fn change_settings(hwnd: HWND, new: Settings) -> std::result::Result<(), String> {
    for h in [new.select, new.full_screen] {
        if !h.is_safe() {
            return Err(format!("{} needs Ctrl or Alt with it, or you could no longer type that key.", hotkey_name(h)));
        }
    }
    if !new.select.is_none() && new.select == new.full_screen {
        return Err("The two hotkeys need to be different.".into());
    }
    output::captures_dir(&new.folder).map_err(|e| format!("That folder can't be used: {e}"))?;
    if let Err(e) = register_hotkeys(hwnd, &new)
        .and_then(|_| store(&new).map_err(|e| format!("Could not save the settings: {e}")))
    {
        unregister_hotkeys(hwnd); // the window is still open
        return Err(e);
    }
    let other_camera = SETTINGS.with_borrow(|s| s.webcam != new.webcam || s.camera != new.camera);
    SETTINGS.set(new);
    apply_sound();
    if other_camera {
        webcam::stop();
        apply_webcam();
    }
    library::changed(); // the folder may be a different one
    Ok(())
}

/// Hotkeys are off while the settings window is open, so that they can be typed into it.
pub fn settings_closed(hwnd: HWND) {
    let settings = SETTINGS.with_borrow(|s| s.clone());
    if let Err(e) = register_hotkeys(hwnd, &settings) {
        notify(hwnd, &e);
    }
}

pub fn captures_dir() -> std::io::Result<PathBuf> {
    output::captures_dir(&SETTINGS.with_borrow(|s| s.folder.clone()))
}

/// Gives the tray menu time to fade out, so that it is not in the picture.
fn let_menu_close() {
    unsafe {
        let _ = DwmFlush();
    }
    std::thread::sleep(Duration::from_millis(200));
}

/// Opens a file or folder with its usual program.
pub fn open_path(path: &std::path::Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

fn command(hwnd: HWND, id: usize) {
    match id {
        CMD_CAPTURE => {
            let_menu_close();
            start_capture(hwnd, false);
        }
        CMD_RECORD if is_recording() => stop_recording(),
        CMD_RECORD => {
            let_menu_close();
            start_capture(hwnd, true);
        }
        CMD_FULL_SCREEN => {
            let_menu_close();
            capture_full_screen(hwnd);
        }
        CMD_SETTINGS => {
            unregister_hotkeys(hwnd);
            let settings = SETTINGS.with_borrow(|s| s.clone());
            let folder = captures_dir().map(|d| d.display().to_string()).unwrap_or_default();
            if let Err(e) = settings_window::open(hwnd, &settings, &folder) {
                settings_closed(hwnd);
                notify(hwnd, &format!("Could not open the settings: {e}"));
            }
        }
        CMD_LIBRARY => {
            if let Err(e) = library::open() {
                notify(hwnd, &format!("Could not open the library: {e}"));
            }
        }
        CMD_FOLDER => match captures_dir() {
            Ok(dir) => open_path(&dir),
            Err(e) => notify(hwnd, &format!("Could not open the captures folder: {e}")),
        },
        CMD_EDIT => video_editor::open_newest(),
        CMD_QUIT if !editor::close() || !video_editor::close() => {}
        CMD_QUIT => {
            finish_work();
            unsafe { _ = DestroyWindow(hwnd) };
        }
        _ => {}
    }
}

/// Asks the keyboard itself: the message only knows about Shift if we have the keyboard focus.
fn shift_held() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 }
}

fn mouse(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => match wp.0 as i32 {
            HOTKEY_CAPTURE => start_capture(hwnd, false),
            HOTKEY_FULL_SCREEN => capture_full_screen(hwnd),
            overlay::HOTKEY_VIDEO => overlay::toggle_video(hwnd),
            overlay::HOTKEY_MICROPHONE => overlay::toggle_microphone(hwnd),
            overlay::HOTKEY_WEBCAM => overlay::toggle_webcam(hwnd),
            overlay::HOTKEY_EDIT => overlay::toggle_edit(hwnd),
            overlay::HOTKEY_CANCEL => overlay::hide(hwnd),
            overlay::HOTKEY_SCREEN => picked(hwnd, overlay::pick_screen(hwnd)),
            overlay::HOTKEY_ALL => picked(hwnd, overlay::pick_all(hwnd)),
            _ => {}
        },
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP if is_recording() => stop_recording(),
            WM_LBUTTONUP => command(hwnd, CMD_LIBRARY),
            NIN_BALLOONUSERCLICK => command(hwnd, CMD_LIBRARY),
            WM_RBUTTONUP => tray_menu(hwnd),
            _ => {}
        },
        WM_COMMAND => command(hwnd, wp.0 & 0xffff),
        WM_SAVE_FAILED => {
            let text = unsafe { Box::from_raw(lp.0 as *mut String) };
            notify(hwnd, &format!("The capture was not saved: {text}"));
        }
        WM_SAVED => {
            library::changed();
            let saved = unsafe { Box::from_raw(lp.0 as *mut Saved) };
            if saved.edit {
                editor::open(&saved.path);
            } else if !overlay::is_open() {
                let _ = notice::show(*saved); // only extra: the capture itself is safe
            }
        }
        WM_PROBLEM => notify(hwnd, &unsafe { Box::from_raw(lp.0 as *mut String) }),
        WM_RECORDED => recording_done(hwnd, *unsafe { Box::from_raw(lp.0 as *mut _) }),
        WM_RECOVERED => {
            library::changed();
            notify(hwnd, "Snapich saved a recording that was interrupted. Click here to see it in the library.");
        }
        // Quitting, or being replaced by the installer: save first, and only then disappear.
        WM_CLOSE => {
            finish_work();
            unsafe {
                let _ = EndMenu(); // an open tray menu would keep the program alive
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_ENDSESSION if wp.0 != 0 => finish_work(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => overlay::paint(hwnd),
        WM_LBUTTONDOWN if overlay::is_open() => overlay::mouse_down(hwnd, mouse(lp)),
        WM_MOUSEMOVE if overlay::is_open() => overlay::mouse_move(hwnd, mouse(lp), shift_held()),
        WM_LBUTTONUP if overlay::is_open() => picked(hwnd, overlay::mouse_up(hwnd, mouse(lp), shift_held())),
        WM_RBUTTONUP => overlay::hide(hwnd),
        // Switching to another program cancels, so the frozen picture can never trap anyone.
        WM_ACTIVATE if wp.0 & 0xffff == 0 => overlay::hide(hwnd),
        WM_DPICHANGED => {} // the window always covers the whole desktop; never resize it
        WM_DESTROY => unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
            PostQuitMessage(0);
        },
        m if m != 0 && m == TASKBAR_CREATED.get() => add_tray_icon(hwnd), // Explorer restarted
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
