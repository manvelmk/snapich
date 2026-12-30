//! The notification after a capture: a small picture of it in the corner of the screen. Clicking
//! it opens its editor. It is our own window, as Windows may hold its notifications back, and
//! would leave them in the next picture.

use crate::capture::Bitmap;
use crate::overlay::BACKGROUND;
use crate::pixels::Rect;
use crate::{desktop, images, video_editor};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The largest size of the small picture, in pixels.
pub const PICTURE: (i32, i32) = (240, 150);

/// A capture that has been saved.
pub struct Saved {
    pub path: PathBuf,
    /// Whether it should go straight to the editor.
    pub edit: bool,
    pub copied: bool,
    /// 0x00RRGGBB, with its width and height.
    pub small: (Vec<u32>, i32, i32),
}

struct Notice {
    hwnd: HWND,
    dpi: i32,
    path: PathBuf,
    copied: bool,
    video: bool,
    picture: Bitmap,
    /// False if Windows can't leave it out of pictures.
    left_out: bool,
}

thread_local! {
    static NOTICE: RefCell<Option<Notice>> = const { RefCell::new(None) };
    static HOVER: Cell<bool> = const { Cell::new(false) };
}

/// Shows the notification on the screen the mouse is on, in place of an earlier one.
pub fn show(saved: Saved) -> Result<()> {
    close();
    let (pixels, w, h) = saved.small;
    let mut picture = Bitmap::new(w, h)?;
    picture.pixels_mut().copy_from_slice(&pixels);
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            lpszClassName: w!("SnapichNotice"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time
        let at = desktop::cursor();
        let (room, dpi) = (desktop::work_area_at(at), desktop::dpi_at(at));
        let (w, h, gap) = (WIDTH * dpi / 96, HEIGHT * dpi / 96, 16 * dpi / 96);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName, w!("Snapich capture"), WS_POPUP,
            room.right - w - gap, room.bottom - h - gap, w, h, None, None, Some(instance), None,
        )?;
        let left_out = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok();
        let round = DWMWCP_ROUND;
        let size = size_of_val(&round) as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size);
        HOVER.set(false);
        NOTICE.set(Some(Notice { hwnd, dpi, video: images::is_video(&saved.path), path: saved.path, copied: saved.copied, picture, left_out }));
        SetTimer(Some(hwnd), 1, 6000, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    Ok(())
}

/// Takes the notification away, and makes sure that it is not in a picture taken after this.
pub fn close() {
    let Some(n) = NOTICE.take() else { return };
    unsafe {
        let _ = DestroyWindow(n.hwnd);
        if !n.left_out {
            let _ = DwmFlush();
            let _ = DwmFlush();
        }
    }
}

/// Sizes at 100% scaling.
const WIDTH: i32 = 316;
const HEIGHT: i32 = 86;

fn close_button(dpi: i32) -> Rect {
    Rect { left: (WIDTH - 28) * dpi / 96, top: 0, right: WIDTH * dpi / 96, bottom: 28 * dpi / 96 }
}

fn draw(dc: HDC, n: &Notice) {
    let px = |v: i32| v * n.dpi / 96;
    let write = |text: &str, r: Rect, size: i32, color: u32, align: DRAW_TEXT_FORMAT| unsafe {
        let font = CreateFontW(
            -px(size), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(color));
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut r = RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        DrawTextW(dc, &mut text, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    };
    unsafe {
        let back = CreateSolidBrush(if HOVER.get() { COLORREF(0x0038_3838) } else { BACKGROUND });
        FillRect(dc, &RECT { left: 0, top: 0, right: px(WIDTH), bottom: px(HEIGHT) }, back);
        let _ = DeleteObject(back.into());
        // The picture, whole and in the middle of its place.
        let (room_w, room_h) = (px(112), px(HEIGHT - 16));
        let (w, h) = (n.picture.w, n.picture.h);
        let scale = (room_w as f32 / w as f32).min(room_h as f32 / h as f32).min(px(100) as f32 / 100.0);
        let (sw, sh) = (((w as f32 * scale) as i32).max(1), ((h as f32 * scale) as i32).max(1));
        let (x, y) = (px(8) + (room_w - sw) / 2, px(8) + (room_h - sh) / 2);
        SetStretchBltMode(dc, HALFTONE);
        let _ = StretchBlt(dc, x, y, sw, sh, Some(n.picture.dc), 0, 0, w, h, SRCCOPY);
    }
    let line = |top: i32| Rect { left: px(132), top: px(top), right: px(WIDTH - 8), bottom: px(top + 22) };
    let done = if n.video { "Recorded" } else { "Captured" };
    write(&format!("{done}{}", if n.copied { " and copied" } else { "" }), line(23), 14, 0xff_ffff, DT_LEFT);
    write(if n.video { "Click to cut or trim" } else { "Click to edit" }, line(43), 12, 0xc8_c8c8, DT_LEFT);
    write("\u{d7}", close_button(n.dpi), 16, 0xc8_c8c8, DT_CENTER);
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        NOTICE.with_borrow(|n| {
            let Some(n) = n else { return };
            // Composed off screen, so that it does not flicker.
            let Ok(back) = Bitmap::new(WIDTH * n.dpi / 96, HEIGHT * n.dpi / 96) else { return };
            draw(back.dc, n);
            let _ = BitBlt(dc, 0, 0, back.w, back.h, Some(back.dc), 0, 0, SRCCOPY);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

fn hover(hwnd: HWND, on: bool) {
    if HOVER.replace(on) == on {
        return;
    }
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        if on {
            // It stays for as long as the mouse is on it.
            let _ = KillTimer(Some(hwnd), 1);
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
        } else {
            SetTimer(Some(hwnd), 1, 2500, None);
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => hover(hwnd, true),
        WM_MOUSELEAVE => hover(hwnd, false),
        WM_TIMER | WM_RBUTTONUP => close(),
        WM_LBUTTONUP => {
            let p = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
            let clicked = NOTICE.with_borrow(|n| n.as_ref().map(|n| (n.path.clone(), close_button(n.dpi).contains(p))));
            close();
            if let Some((path, false)) = clicked {
                video_editor::open_any(&path);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
