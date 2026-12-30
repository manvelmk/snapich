//! The tray icon, the hotkey and the frozen selection screen. All of it is one hidden window
//! that is created at startup, so showing the selection screen only costs a capture and a paint.

use crate::capture::{self, Bitmap};
use crate::pixels::{self, Rect};
use crate::{bench, output};
use std::cell::{Cell, RefCell};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::core::{w, Result, BOOL, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const WM_SAVE_FAILED: u32 = WM_APP + 2;
const HOTKEY_CAPTURE: i32 = 1;
const HOTKEY_CANCEL: i32 = 2;
const CMD_CAPTURE: usize = 1;
const CMD_FOLDER: usize = 2;
const CMD_MEASURE: usize = 3;
const CMD_QUIT: usize = 4;

struct Frozen {
    image: Bitmap,
    dimmed: Bitmap,
}

thread_local! {
    static FROZEN: RefCell<Option<Frozen>> = const { RefCell::new(None) };
    /// Where the drag started and where it is now, in image coordinates.
    static DRAG: Cell<Option<((i32, i32), (i32, i32))>> = const { Cell::new(None) };
    static TIMES: RefCell<Vec<Timing>> = const { RefCell::new(Vec::new()) };
    static SAVES: RefCell<Vec<JoinHandle<()>>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

pub fn main() {
    if let Err(e) = run() {
        message(&format!("Snapich could not start.\n\n{e}"), MB_ICONERROR);
    }
}

fn message(text: &str, icon: MESSAGEBOX_STYLE) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Snapich"), icon);
    }
}

fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        stay_responsive();
        let _mutex = CreateMutexW(None, false, w!("Local\\SnapichSingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            message("Snapich is already running. Look for its icon near the clock.", MB_ICONINFORMATION);
            return Ok(());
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
        let off = BOOL::from(true);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const off).cast(),
            size_of::<BOOL>() as u32,
        );

        // `snapich.exe --measure report.txt` writes the report and exits.
        let args: Vec<String> = std::env::args().collect();
        if args.len() == 3 && args[1] == "--measure" {
            let report = bench::run(hwnd, &[]);
            if let Err(e) = std::fs::write(&args[2], report) {
                message(&format!("Could not write the report: {e}"), MB_ICONERROR);
            }
            return Ok(());
        }

        add_tray_icon(hwnd);
        if RegisterHotKey(Some(hwnd), HOTKEY_CAPTURE, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_S.0 as u32).is_err() {
            notify(hwnd, "Another program already uses Ctrl+Alt+S. Click the Snapich icon to capture instead.");
        } else {
            notify(hwnd, "Ready. Press Ctrl+Alt+S to capture an area.");
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
        // Let any capture that is still being written finish.
        for t in SAVES.take() {
            let _ = t.join();
        }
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
    // A 32x32 frame with a dot in the middle, drawn here to avoid shipping an icon file for now.
    let mut px = [0u32; 32 * 32];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let edge = x.min(31 - x).min(y.min(31 - y));
            let corner = !(11..21).contains(&x) && !(11..21).contains(&y);
            let (dx, dy) = (2 * x - 31, 2 * y - 31);
            if ((2..6).contains(&edge) && corner) || dx * dx + dy * dy < 160 {
                px[(y * 32 + x) as usize] = 0xff2d_9cff;
            }
        }
    }
    let mask = [0u8; 32 * 4];
    unsafe {
        let mut d = tray_data(hwnd);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), px.as_ptr().cast()).unwrap_or_default();
        copy_text(&mut d.szTip, "Snapich: click or press Ctrl+Alt+S to capture");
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
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE, w!("Capture area\tCtrl+Alt+S"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_FOLDER, w!("Open captures folder"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_MEASURE, w!("Measure speed"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd); // otherwise the menu does not close when clicking away
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

/// Milliseconds spent on each part of showing the selection screen.
#[derive(Clone, Copy)]
pub struct Timing {
    pub capture: f64,
    pub dim: f64,
    pub paint: f64,
    pub display: f64,
}

impl Timing {
    pub fn total(&self) -> f64 {
        self.capture + self.dim + self.paint + self.display
    }
}

/// Freezes the desktop, shows it for selection, and returns once it is on screen.
pub fn show_overlay(hwnd: HWND) -> Result<Timing> {
    let mut last = Instant::now();
    let mut lap = || {
        let now = Instant::now();
        let ms = (now - last).as_secs_f64() * 1000.0;
        last = now;
        ms
    };
    let (x, y, w, h) = capture::virtual_screen();
    let image = capture::gdi(x, y, w, h)?;
    let capture = lap();
    let mut dimmed = Bitmap::new(w, h)?;
    pixels::dim(image.pixels(), dimmed.pixels_mut());
    let dim = lap();
    FROZEN.set(Some(Frozen { image, dimmed }));
    DRAG.set(None);
    let paint;
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd); // paints now rather than when idle
        paint = lap();
        let _ = SetForegroundWindow(hwnd);
        // Windows may refuse to give us keyboard focus, and Esc has to work regardless.
        let _ = RegisterHotKey(Some(hwnd), HOTKEY_CANCEL, MOD_NOREPEAT, VK_ESCAPE.0 as u32);
        let _ = DwmFlush(); // returns once the desktop has been redrawn
    }
    Ok(Timing { capture, dim, paint, display: lap() })
}

pub fn hide_overlay(hwnd: HWND) -> Option<Bitmap> {
    // Taken first, so the WM_ACTIVATE caused by hiding finds nothing left to cancel.
    let frozen = FROZEN.take();
    DRAG.set(None);
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_CANCEL);
        let _ = ReleaseCapture();
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    frozen.map(|f| f.image)
}

fn overlay_visible() -> bool {
    FROZEN.with_borrow(|f| f.is_some())
}

fn start_capture(hwnd: HWND) {
    if overlay_visible() {
        return;
    }
    match show_overlay(hwnd) {
        Ok(timing) => TIMES.with_borrow_mut(|t| t.push(timing)),
        Err(e) => notify(hwnd, &format!("Could not capture the screen: {e}")),
    }
}

fn selection() -> Option<Rect> {
    let (a, b) = DRAG.get()?;
    FROZEN.with_borrow(|f| f.as_ref().map(|f| Rect::from_drag(a, b, f.image.w, f.image.h)))
}

fn finish(hwnd: HWND) {
    let Some(r) = selection() else { return };
    if r.width() < 4 || r.height() < 4 {
        // A click rather than a drag: stay open and wait for a real selection.
        DRAG.set(None);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    let Some(image) = hide_overlay(hwnd) else { return };
    let rgb = pixels::crop_rgb(image.bytes(), image.w, r);
    drop(image);
    let (w, h) = (r.width(), r.height());
    if let Err(e) = output::copy_dib(hwnd, &pixels::dib_from_rgb(&rgb, w, h)) {
        notify(hwnd, &format!("Could not copy to the clipboard: {e}"));
    }
    let name = format!("Snapich {}", output::timestamp());
    let target = hwnd.0 as isize;
    let save = std::thread::spawn(move || {
        let result = pixels::encode_png(&rgb, w, h)
            .map_err(std::io::Error::other)
            .and_then(|png| output::save_png(&name, &png));
        if let Err(e) = result {
            let text = Box::into_raw(Box::new(e.to_string()));
            unsafe {
                let _ = PostMessageW(Some(HWND(target as *mut _)), WM_SAVE_FAILED, WPARAM(0), LPARAM(text as isize));
            }
        }
    });
    SAVES.with_borrow_mut(|s| {
        s.retain(|t| !t.is_finished());
        s.push(save);
    });
}

fn open(path: &std::path::Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

fn command(hwnd: HWND, id: usize) {
    match id {
        CMD_CAPTURE => start_capture(hwnd),
        CMD_FOLDER => match output::captures_dir() {
            Ok(dir) => open(&dir),
            Err(e) => notify(hwnd, &format!("Could not open the captures folder: {e}")),
        },
        CMD_MEASURE => {
            let report = bench::run(hwnd, &TIMES.with_borrow(|t| t.clone()));
            let saved = output::captures_dir().and_then(|d| {
                let path = d.join("speed report.txt");
                std::fs::write(&path, report).map(|_| path)
            });
            match saved {
                Ok(path) => open(&path),
                Err(e) => notify(hwnd, &format!("Could not save the speed report: {e}")),
            }
        }
        CMD_QUIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let sel = selection();
        FROZEN.with_borrow(|f| {
            let Some(f) = f else { return };
            let d = ps.rcPaint;
            let (dw, dh) = (d.right - d.left, d.bottom - d.top);
            if dw <= 0 || dh <= 0 {
                return;
            }
            let Some(s) = sel else {
                // Nothing on top of the picture, as when it first appears: copy it straight over.
                let _ = BitBlt(dc, d.left, d.top, dw, dh, Some(f.dimmed.dc), d.left, d.top, SRCCOPY);
                return;
            };
            // Compose off screen, then copy once, so dragging does not flicker.
            let back = CreateCompatibleDC(Some(dc));
            let bmp = CreateCompatibleBitmap(dc, dw, dh);
            let old = SelectObject(back, bmp.into());
            let _ = SetViewportOrgEx(back, -d.left, -d.top, None);
            let _ = BitBlt(back, d.left, d.top, dw, dh, Some(f.dimmed.dc), d.left, d.top, SRCCOPY);
            let _ = BitBlt(back, s.left, s.top, s.width(), s.height(), Some(f.image.dc), s.left, s.top, SRCCOPY);
            draw_selection(hwnd, back, s, f.image.w);
            let _ = SetViewportOrgEx(back, 0, 0, None);
            let _ = BitBlt(dc, d.left, d.top, dw, dh, Some(back), 0, 0, SRCCOPY);
            SelectObject(back, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(back);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

/// The outline sits just outside the selection, with its size in a label above it.
fn draw_selection(hwnd: HWND, dc: HDC, s: Rect, image_w: i32) {
    unsafe {
        let blue = CreateSolidBrush(COLORREF(0x00ff_9c2d));
        FrameRect(dc, &RECT { left: s.left - 1, top: s.top - 1, right: s.right + 1, bottom: s.bottom + 1 }, blue);
        let _ = DeleteObject(blue.into());

        let mut text: Vec<u16> = format!(" {} x {} ", s.width(), s.height()).encode_utf16().collect();
        let mut label = label_rect(hwnd, s, image_w);
        let font = CreateFontW(
            -(label.bottom - label.top) * 2 / 3, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        let old = SelectObject(dc, font.into());
        let black = CreateSolidBrush(COLORREF(0x0020_2020));
        FillRect(dc, &label, black);
        let _ = DeleteObject(black.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ff_ffff));
        DrawTextW(dc, &mut text, &mut label, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}

fn label_rect(hwnd: HWND, s: Rect, image_w: i32) -> RECT {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    let (w, h, gap) = (100 * dpi / 96, 22 * dpi / 96, 4 * dpi / 96);
    let left = s.left.min(image_w - w).max(0);
    // Above the selection, or inside its top edge when there is no room.
    let top = if s.top >= h + gap { s.top - h - gap } else { s.top + gap };
    RECT { left, top, right: left + w, bottom: top + h }
}

/// Asks for a repaint of only the area this selection touches.
fn invalidate(hwnd: HWND, s: Rect) {
    let image_w = FROZEN.with_borrow(|f| f.as_ref().map_or(0, |f| f.image.w));
    unsafe {
        let outline = RECT { left: s.left - 1, top: s.top - 1, right: s.right + 1, bottom: s.bottom + 1 };
        let _ = InvalidateRect(Some(hwnd), Some(&outline), false);
        let _ = InvalidateRect(Some(hwnd), Some(&label_rect(hwnd, s, image_w)), false);
    }
}

fn mouse(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wp.0 == HOTKEY_CANCEL as usize => drop(hide_overlay(hwnd)),
        WM_HOTKEY => start_capture(hwnd),
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => start_capture(hwnd),
            WM_RBUTTONUP => tray_menu(hwnd),
            _ => {}
        },
        WM_COMMAND => command(hwnd, wp.0 & 0xffff),
        WM_SAVE_FAILED => {
            let text = unsafe { Box::from_raw(lp.0 as *mut String) };
            notify(hwnd, &format!("The capture was not saved: {text}"));
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => paint(hwnd),
        WM_LBUTTONDOWN if overlay_visible() => {
            unsafe { SetCapture(hwnd) };
            DRAG.set(Some((mouse(lp), mouse(lp))));
        }
        WM_MOUSEMOVE => {
            if let Some((a, _)) = DRAG.get() {
                if let Some(old) = selection() {
                    invalidate(hwnd, old);
                }
                DRAG.set(Some((a, mouse(lp))));
                if let Some(new) = selection() {
                    invalidate(hwnd, new);
                }
            }
        }
        WM_LBUTTONUP => {
            if let Some((a, _)) = DRAG.get() {
                DRAG.set(Some((a, mouse(lp))));
                unsafe {
                    let _ = ReleaseCapture();
                }
                finish(hwnd);
            }
        }
        WM_RBUTTONUP if overlay_visible() => drop(hide_overlay(hwnd)),
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize && overlay_visible() => drop(hide_overlay(hwnd)),
        // Switching to another program cancels, so the frozen picture can never trap anyone.
        WM_ACTIVATE if wp.0 & 0xffff == 0 && overlay_visible() => drop(hide_overlay(hwnd)),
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

