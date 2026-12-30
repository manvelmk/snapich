//! Finding monitors and windows, and capturing a single window.

use crate::capture::{self, Bitmap};
use crate::pixels::Rect;
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A visible window and its position on the desktop, without the invisible resize border.
#[derive(Clone, Copy)]
pub struct Window {
    pub hwnd: HWND,
    pub rect: Rect,
}

fn rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

fn monitor_at(p: (i32, i32)) -> HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: p.0, y: p.1 }, MONITOR_DEFAULTTONEAREST) }
}

fn monitor_info(m: HMONITOR) -> MONITORINFO {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(m, &mut info);
    }
    info
}

fn monitor_rect(m: HMONITOR) -> Rect {
    rect(monitor_info(m).rcMonitor)
}

fn monitor_dpi(m: HMONITOR) -> i32 {
    let (mut x, mut y) = (96, 96);
    unsafe {
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    x.max(96) as i32
}

/// The monitor under a desktop point, or the nearest one.
pub fn screen_at(p: (i32, i32)) -> Rect {
    monitor_rect(monitor_at(p))
}

/// The same without the taskbar.
pub fn work_area_at(p: (i32, i32)) -> Rect {
    rect(monitor_info(monitor_at(p)).rcWork)
}

pub fn dpi_at(p: (i32, i32)) -> i32 {
    monitor_dpi(monitor_at(p))
}

/// Every window a person can see and point at, front to back.
pub fn windows(skip: HWND) -> Vec<Window> {
    struct Search {
        skip: HWND,
        found: Vec<Window>,
    }
    extern "system" fn visit(hwnd: HWND, lp: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lp.0 as *mut Search) };
        if hwnd != search.skip {
            if let Some(rect) = visible_rect(hwnd) {
                search.found.push(Window { hwnd, rect });
            }
        }
        true.into()
    }
    let mut search = Search { skip, found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut search as isize));
    }
    search.found
}

/// Where a window is on the desktop, if it can be seen.
pub fn window_rect(hwnd: HWND) -> Option<Rect> {
    visible_rect(hwnd)
}

/// The title of a window, or of the window it belongs to if it has none, as menus do.
pub fn title(hwnd: HWND) -> String {
    let read = |h: HWND| {
        let mut text = [0u16; 512];
        let len = unsafe { GetWindowTextW(h, &mut text) } as usize;
        String::from_utf16_lossy(&text[..len])
    };
    let own = read(hwnd);
    if own.trim().is_empty() { read(unsafe { GetAncestor(hwnd, GA_ROOTOWNER) }) } else { own }
}

fn visible_rect(hwnd: HWND) -> Option<Rect> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        // Click-through overlays, such as those of graphics drivers, cover the whole screen.
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_EX_TRANSPARENT.0 != 0 {
            return None;
        }
        // Cloaked windows are on another virtual desktop or belong to suspended apps.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if cloaked != 0 {
            return None;
        }
        let mut class = [0u16; 32];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        if ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..len]).as_str()) {
            return None; // the desktop background; pointing at it means the whole screen
        }
        let mut r = RECT::default();
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size).is_err() {
            GetWindowRect(hwnd, &mut r).ok()?;
        }
        let mut r = rect(r);
        if IsZoomed(hwnd).as_bool() {
            // Maximized windows can stick out past the edges of their monitor.
            r = r.intersect(&monitor_rect(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)));
        }
        (!r.is_empty()).then_some(r)
    }
}

/// True if part of the window is off the desktop or behind an unrelated window. The window's own
/// menus and dialogs do not count, since they belong in the picture.
pub fn is_covered(target: &Window, all: &[Window], desktop: Rect) -> bool {
    if target.rect.intersect(&desktop) != target.rect {
        return true;
    }
    let owner = |h: HWND| unsafe { GetAncestor(h, GA_ROOTOWNER) };
    all.iter()
        .take_while(|w| w.hwnd != target.hwnd)
        .any(|w| !w.rect.intersect(&target.rect).is_empty() && owner(w.hwnd) != owner(target.hwnd))
}

/// Asks a window to draw itself, which works even where it is covered. `None` when that is not
/// possible or gives nothing useful. The rectangle is where the window is in the bitmap.
pub fn draw_window(target: &Window) -> Option<(Bitmap, Rect)> {
    const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
    unsafe {
        // A program that has stopped responding would make us wait with it.
        if !IsWindow(Some(target.hwnd)).as_bool() || IsHungAppWindow(target.hwnd).as_bool() {
            return None;
        }
        // Windows that Windows itself scales up would come out at their smaller, unscaled size.
        let monitor = MonitorFromWindow(target.hwnd, MONITOR_DEFAULTTONEAREST);
        if GetDpiForWindow(target.hwnd) as i32 != monitor_dpi(monitor) {
            return None;
        }
        let mut full = RECT::default();
        GetWindowRect(target.hwnd, &mut full).ok()?;
        let full = rect(full);
        let img = Bitmap::new(full.width(), full.height()).ok()?;
        if !PrintWindow(target.hwnd, img.dc, PW_RENDERFULLCONTENT).as_bool() {
            return None;
        }
        let part = target.rect.offset(-full.left, -full.top);
        let part = part.intersect(&Rect { left: 0, top: 0, right: img.w, bottom: img.h });
        let blank = img.pixels().iter().all(|p| p & 0x00ff_ffff == 0);
        (!part.is_empty() && !blank).then_some((img, part))
    }
}

pub fn whole_desktop() -> Rect {
    let (x, y, w, h) = capture::virtual_screen();
    Rect { left: x, top: y, right: x + w, bottom: y + h }
}
