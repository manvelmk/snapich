//! What is on screen during a recording: a small bar with the time and buttons, and an outline
//! around the recorded area. Both are left out of recordings and screenshots.

use crate::app::{self, Progress};
use crate::desktop;
use crate::overlay::{draw_text, text_width, BACKGROUND};
use crate::pixels::Rect;
use std::cell::Cell;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const RED: COLORREF = COLORREF(0x003c_3ce6);
const EDGE: i32 = 3;

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Pause,
    Stop,
}

thread_local! {
    static BAR: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static OUTLINE: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static DPI: Cell<i32> = const { Cell::new(96) };
    static HOVER: Cell<Option<Button>> = const { Cell::new(None) };
}

fn class(name: PCWSTR, proc: WNDPROC, brush: HBRUSH) -> Result<HINSTANCE> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let c = WNDCLASSW {
            lpfnWndProc: proc,
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: brush,
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&c) == 0 {
            let _ = DeleteObject(brush.into()); // registered by an earlier recording
        }
        Ok(instance)
    }
}

/// Shows the bar near the recorded area, and the outline unless a whole screen is recorded.
pub fn open(area: Rect, outline: bool) -> Result<()> {
    close();
    unsafe {
        let middle = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
        let (screen, dpi) = (desktop::screen_at(middle), desktop::dpi_at(middle));
        DPI.set(dpi);
        HOVER.set(None);
        let instance = class(w!("SnapichBar"), Some(bar_proc), HBRUSH::default())?;
        let (w, h, gap) = (width(), 40 * dpi / 96, 12 * dpi / 96);
        let x = (middle.0 - w / 2).clamp(screen.left, (screen.right - w).max(screen.left));
        // Below the area if there is room, else above, else on it, clear of the taskbar.
        let y = if area.bottom + gap + h <= screen.bottom {
            area.bottom + gap
        } else if area.top - gap - h >= screen.top {
            area.top - gap - h
        } else {
            area.bottom.min(screen.bottom) - h - 64 * dpi / 96
        };
        let quiet = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let bar = CreateWindowExW(
            quiet, w!("SnapichBar"), w!("Snapich recording"), WS_POPUP, x, y, w, h,
            None, None, Some(instance), None,
        )?;
        BAR.set(bar);
        let _ = SetWindowDisplayAffinity(bar, WDA_EXCLUDEFROMCAPTURE);
        let round = DWMWCP_ROUND;
        let size = size_of_val(&round) as u32;
        let _ = DwmSetWindowAttribute(bar, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size);
        SetTimer(Some(bar), 1, 200, None);

        if outline {
            let instance = class(w!("SnapichOutline"), Some(outline_proc), CreateSolidBrush(RED))?;
            let (w, h) = (area.width() + 2 * EDGE, area.height() + 2 * EDGE);
            let edge = CreateWindowExW(
                quiet | WS_EX_LAYERED | WS_EX_TRANSPARENT, // lets clicks through
                w!("SnapichOutline"), None, WS_POPUP, area.left - EDGE, area.top - EDGE, w, h,
                None, None, Some(instance), None,
            )?;
            OUTLINE.set(edge);
            let ring = CreateRectRgn(0, 0, w, h);
            let hole = CreateRectRgn(EDGE, EDGE, w - EDGE, h - EDGE);
            CombineRgn(Some(ring), Some(ring), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
            SetWindowRgn(edge, Some(ring), false); // the window owns the ring from here on
            let _ = SetLayeredWindowAttributes(edge, COLORREF(0), 255, LWA_ALPHA);
            let _ = SetWindowDisplayAffinity(edge, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(edge, SW_SHOWNOACTIVATE);
        }
        let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        Ok(())
    }
}

pub fn close() {
    for w in [BAR.replace(HWND::default()), OUTLINE.replace(HWND::default())] {
        if !w.is_invalid() {
            unsafe {
                let _ = DestroyWindow(w);
            }
        }
    }
}

pub fn refresh() {
    let bar = BAR.get();
    if !bar.is_invalid() {
        unsafe {
            let _ = InvalidateRect(Some(bar), None, false);
        }
    }
}

/// Other windows can be "always on top" too, and would hide the Stop button.
fn stay_on_top(bar: HWND) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(bar, &mut r);
        let middle = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
        if WindowFromPoint(middle) != bar {
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(bar, Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
        }
    }
}

fn px(v: i32) -> i32 {
    v * DPI.get() / 96
}

fn button_width() -> i32 {
    text_width("Resume", DPI.get())
}

fn width() -> i32 {
    px(98) + 2 * button_width() + px(18)
}

fn button_rect(b: Button) -> Rect {
    let left = px(98) + if b == Button::Stop { button_width() + px(6) } else { 0 };
    Rect { left, top: px(7), right: left + button_width(), bottom: px(33) }
}

fn button_at(p: (i32, i32)) -> Option<Button> {
    [Button::Pause, Button::Stop].into_iter().find(|b| button_rect(*b).contains(p))
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let (w, h) = (width(), px(40));
        let back = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(back, bmp.into());
        let fill = |r: RECT, color: COLORREF| {
            let brush = CreateSolidBrush(color);
            FillRect(back, &r, brush);
            let _ = DeleteObject(brush.into());
        };
        fill(RECT { left: 0, top: 0, right: w, bottom: h }, BACKGROUND);
        let progress = app::progress();
        let text = match progress {
            Progress::Saving => "Saving...".to_string(),
            Progress::Recording(t) | Progress::Paused(t) => {
                let s = t.as_secs();
                if s < 3600 {
                    format!("{}:{:02}", s / 60, s % 60)
                } else {
                    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
                }
            }
        };
        if progress == Progress::Saving {
            draw_text(back, Rect { left: 0, top: 0, right: w, bottom: h }, DPI.get(), &text, None);
        } else {
            let paused = matches!(progress, Progress::Paused(_));
            let dot = CreateSolidBrush(if paused { COLORREF(0x0080_8080) } else { RED });
            let pen = GetStockObject(NULL_PEN);
            let (b, p) = (SelectObject(back, dot.into()), SelectObject(back, pen));
            let _ = Ellipse(back, px(14), px(14), px(27), px(27));
            SelectObject(back, b);
            SelectObject(back, p);
            let _ = DeleteObject(dot.into());
            draw_text(back, Rect { left: px(28), top: 0, right: px(96), bottom: h }, DPI.get(), &text, None);
            for (b, text) in [(Button::Pause, if paused { "Resume" } else { "Pause" }), (Button::Stop, "Stop")] {
                let color = if HOVER.get() == Some(b) { COLORREF(0x0060_6060) } else { COLORREF(0x0040_4040) };
                draw_text(back, button_rect(b), DPI.get(), text, Some(color));
            }
        }
        let _ = BitBlt(dc, 0, 0, w, h, Some(back), 0, 0, SRCCOPY);
        SelectObject(back, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(back);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

fn hover(hwnd: HWND, b: Option<Button>) {
    if HOVER.replace(b) != b {
        refresh();
    }
    if b.is_some() {
        let mut t = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut t);
        }
    }
}

extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER => {
            stay_on_top(hwnd);
            refresh();
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // Everything except the buttons drags the bar.
        WM_NCHITTEST => {
            let (x, y) = point(lp);
            let mut p = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            let on_button = app::progress() != Progress::Saving && button_at((p.x, p.y)).is_some();
            return LRESULT(if on_button { HTCLIENT } else { HTCAPTION } as isize);
        }
        WM_MOUSEMOVE => hover(hwnd, button_at(point(lp))),
        WM_MOUSELEAVE => hover(hwnd, None),
        WM_LBUTTONUP => match button_at(point(lp)) {
            Some(Button::Pause) => app::pause_or_resume(),
            Some(Button::Stop) => app::stop_recording(),
            None => {}
        },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

extern "system" fn outline_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

