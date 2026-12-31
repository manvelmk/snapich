//! The frozen picture of the desktop on which the user picks what to capture.
//! Coordinates here are relative to the picture, whose top left is the desktop's top left.

use crate::capture::{self, Bitmap};
use crate::desktop::{self, Window};
use crate::app;
use crate::audio::MICROPHONE;
use crate::pixels::{self, Rect};
use crate::record_bar::RED;
use crate::recorder::Target as Recording;
use std::cell::{Cell, RefCell};
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const HOTKEY_CANCEL: i32 = 10;
pub const HOTKEY_SCREEN: i32 = 11;
pub const HOTKEY_ALL: i32 = 12;
pub const HOTKEY_VIDEO: i32 = 13;
pub const HOTKEY_MICROPHONE: i32 = 14;
pub const HOTKEY_EDIT: i32 = 15;
pub const HOTKEY_WEBCAM: i32 = 16;
pub const BACKGROUND: COLORREF = COLORREF(0x0020_2020);
/// Dark teal, like the dimmed screen behind it.
const LABEL: COLORREF = COLORREF(0x0033_2e0a);
const BLUE: COLORREF = COLORREF(0x00ff_9c2d);

const PHOTO_HINT: &str = "Drag: area     Click: window     Shift+drag: part of a window     Enter: this screen     Ctrl+A: all screens     E: edit is off     V: record video     Esc: cancel";
const VIDEO_HINT: &str = "RECORD VIDEO     Drag: area     Click: window     Enter: this screen     M: microphone is off     C: webcam is off     V: screenshot     Esc: cancel";

struct Frozen {
    image: Bitmap,
    dimmed: Bitmap,
    /// Desktop position of the picture's top left corner.
    origin: (i32, i32),
    windows: Vec<Window>,
    /// The screen the mouse was on, where the hint goes.
    screen: Rect,
    dpi: i32,
}

/// What a click would capture.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    rect: Rect,
    /// Index into `Frozen::windows`, or `None` for a whole screen.
    window: Option<usize>,
}

#[derive(Clone, Copy)]
struct Drag {
    from: (i32, i32),
    to: (i32, i32),
    /// The window that the area has to stay in, as an index into `Frozen::windows`.
    window: Option<usize>,
}

thread_local! {
    static FROZEN: RefCell<Option<Frozen>> = const { RefCell::new(None) };
    static HOVER: Cell<Option<Target>> = const { Cell::new(None) };
    /// Whether the choice will be recorded rather than captured as a picture.
    static VIDEO: Cell<bool> = const { Cell::new(false) };
    /// Whether the picture opens in the editor.
    static EDIT: Cell<bool> = const { Cell::new(false) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
}

/// A finished capture as packed RGB.
pub struct Picture {
    pub rgb: Vec<u8>,
    pub w: i32,
    pub h: i32,
}

/// What the user chose on the selection screen, and the window it is of, if any.
pub enum Picked {
    Picture(Picture, Option<HWND>),
    Video(Recording, Option<HWND>),
}

impl Picture {
    pub fn crop(img: &Bitmap, r: Rect) -> Picture {
        Picture { rgb: pixels::crop_rgb(img.bytes(), img.w, r), w: r.width(), h: r.height() }
    }
}

/// Freezes the desktop, shows it for selection, and returns once it is on screen.
pub fn show(hwnd: HWND, video: bool) -> Result<()> {
    let (x, y, w, h) = capture::virtual_screen();
    let image = capture::gdi(x, y, w, h)?;
    let mut dimmed = Bitmap::new(w, h)?;
    pixels::dim(image.pixels(), dimmed.pixels_mut());

    // Before our window takes the focus, which closes open menus.
    let windows = desktop::windows(hwnd);
    let at = desktop::cursor();
    let screen = desktop::screen_at(at).offset(-x, -y);
    FROZEN.set(Some(Frozen { image, dimmed, origin: (x, y), windows, screen, dpi: desktop::dpi_at(at) }));
    VIDEO.set(video);
    EDIT.set(false);
    app::prepare_webcam(video);
    DRAG.set(None);
    HOVER.set(target_at((at.0 - x, at.1 - y)));

    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd); // paints now rather than when idle
        let _ = SetForegroundWindow(hwnd);
        // Windows may refuse to give us keyboard focus, and these have to work regardless.
        for (id, modifiers, key) in KEYS {
            let _ = RegisterHotKey(Some(hwnd), id, modifiers | MOD_NOREPEAT, key.0 as u32);
        }
        let _ = DwmFlush(); // returns once the desktop has been redrawn
    }
    Ok(())
}

const KEYS: [(i32, HOT_KEY_MODIFIERS, VIRTUAL_KEY); 7] = [
    (HOTKEY_CANCEL, HOT_KEY_MODIFIERS(0), VK_ESCAPE),
    (HOTKEY_SCREEN, HOT_KEY_MODIFIERS(0), VK_RETURN),
    (HOTKEY_ALL, MOD_CONTROL, VK_A),
    (HOTKEY_VIDEO, HOT_KEY_MODIFIERS(0), VK_V),
    (HOTKEY_MICROPHONE, HOT_KEY_MODIFIERS(0), VK_M),
    (HOTKEY_EDIT, HOT_KEY_MODIFIERS(0), VK_E),
    (HOTKEY_WEBCAM, HOT_KEY_MODIFIERS(0), VK_C),
];

/// Closes the selection screen. Does nothing if it is not open.
pub fn hide(hwnd: HWND) {
    if close(hwnd).is_some() {
        app::prepare_webcam(false);
    }
}

fn close(hwnd: HWND) -> Option<Frozen> {
    // Taken first, so the WM_ACTIVATE caused by hiding finds nothing left to cancel.
    let frozen = FROZEN.take()?;
    DRAG.set(None);
    HOVER.set(None);
    unsafe {
        for (id, ..) in KEYS {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
        let _ = ReleaseCapture();
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    Some(frozen)
}

pub fn is_open() -> bool {
    FROZEN.with_borrow(|f| f.is_some())
}

fn hint() -> String {
    match VIDEO.get() {
        true => {
            let on = [("microphone is off", app::records(MICROPHONE)), ("webcam is off", app::webcam_is_on())];
            on.iter().filter(|s| s.1).fold(VIDEO_HINT.into(), |hint: String, (s, _)| hint.replace(s, &s.replace("off", "ON")))
        }
        false if EDIT.get() => PHOTO_HINT.replace("is off", "is ON"),
        false => PHOTO_HINT.into(),
    }
}

fn hint_rect(f: &Frozen) -> Rect {
    // Wide enough for either text, so that it does not jump when switching.
    let text = text_width(PHOTO_HINT, f.dpi).max(text_width(VIDEO_HINT, f.dpi));
    let (w, h) = (text.min(f.screen.width()), 30 * f.dpi / 96);
    let left = (f.screen.left + f.screen.right - w) / 2;
    let bottom = f.screen.bottom - 72 * f.dpi / 96;
    Rect { left, top: bottom - h, right: left + w, bottom }
}

/// Switches between taking a picture and recording.
pub fn toggle_video(hwnd: HWND) {
    VIDEO.set(!VIDEO.get());
    app::prepare_webcam(VIDEO.get());
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Whether the picture that was just chosen should open in the editor.
pub fn wants_edit() -> bool {
    EDIT.get()
}

pub fn toggle_edit(hwnd: HWND) {
    if !VIDEO.get() {
        EDIT.set(!EDIT.get());
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Turns the microphone on or off before a recording.
pub fn toggle_microphone(hwnd: HWND) {
    if VIDEO.get() {
        app::switch_sound(MICROPHONE);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Turns the webcam on or off before a recording.
pub fn toggle_webcam(hwnd: HWND) {
    if VIDEO.get() {
        app::switch_webcam();
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn target_at(p: (i32, i32)) -> Option<Target> {
    FROZEN.with_borrow(|f| {
        let f = f.as_ref()?;
        let (x, y) = f.origin;
        let all = Rect { left: 0, top: 0, right: f.image.w, bottom: f.image.h };
        let on_desktop = (p.0 + x, p.1 + y);
        let window = f.windows.iter().position(|w| w.rect.contains(on_desktop));
        let rect = match window {
            Some(i) => f.windows[i].rect,
            None => desktop::screen_at(on_desktop),
        };
        let rect = rect.offset(-x, -y).intersect(&all);
        (!rect.is_empty()).then_some(Target { rect, window })
    })
}

/// The dragged area, once the mouse has moved far enough for it not to be a click.
fn dragged() -> Option<Rect> {
    let d = DRAG.get()?;
    let moved = (d.to.0 - d.from.0).abs().max((d.to.1 - d.from.1).abs());
    if moved < 4 {
        return None;
    }
    FROZEN.with_borrow(|f| f.as_ref().map(|f| Rect::from_drag(d.from, d.to, f.image.w, f.image.h)))
}

/// The bright area, and the label that goes with it.
fn highlighted() -> Option<(Rect, String)> {
    if let Some(r) = dragged() {
        return Some((r, format!("{} x {}", r.width(), r.height())));
    }
    let t = HOVER.get()?;
    let kind = if t.window.is_some() { "Window" } else { "Screen" };
    Some((t.rect, format!("{kind}  {} x {}", t.rect.width(), t.rect.height())))
}

pub fn mouse_down(hwnd: HWND, p: (i32, i32)) {
    unsafe {
        SetCapture(hwnd);
    }
    DRAG.set(Some(Drag { from: p, to: p, window: None }));
}

pub fn mouse_move(hwnd: HWND, p: (i32, i32), shift: bool) {
    let before = highlighted();
    let was_dragging = dragged().is_some();
    match DRAG.get() {
        Some(d) => {
            // With Shift, the drag cannot leave the window it started in.
            let within = shift.then(|| target_at(d.from)).flatten();
            // A recording covers one screen at most.
            let screen = if VIDEO.get() { screen_around(d.from) } else { None };
            let to = [within.map(|t| t.rect), screen].into_iter().flatten().fold(p, |p, r| r.nearest(p));
            DRAG.set(Some(Drag { to, window: within.and_then(|t| t.window), ..d }));
        }
        None => HOVER.set(target_at(p)),
    }
    let after = highlighted();
    if before == after {
        return;
    }
    for (r, text) in [before, after].into_iter().flatten() {
        invalidate(hwnd, r, &text);
    }
    if was_dragging != dragged().is_some() {
        let hint = FROZEN.with_borrow(|f| f.as_ref().map(hint_rect));
        if let Some(hint) = hint {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), Some(&to_win(hint)), false);
            }
        }
    }
}

pub fn mouse_up(hwnd: HWND, p: (i32, i32), shift: bool) -> Option<Picked> {
    DRAG.get()?;
    mouse_move(hwnd, p, shift);
    if let Some(r) = dragged() {
        let window = DRAG.get()?.window;
        return close(hwnd).map(|f| f.pick(r, window));
    }
    let target = target_at(DRAG.get()?.from);
    let f = close(hwnd)?;
    let target = target?;
    if let Some(i) = target.window {
        let window = f.windows[i];
        if VIDEO.get() {
            return Some(Picked::Video(Recording::Window(window.hwnd.0 as isize), Some(window.hwnd)));
        }
        if desktop::is_covered(&window, &f.windows, desktop::whole_desktop()) {
            if let Some((img, part)) = desktop::draw_window(&window) {
                return Some(Picked::Picture(Picture::crop(&img, part), Some(window.hwnd)));
            }
        }
    }
    Some(f.pick(target.rect, target.window))
}

/// Captures the screen the mouse is on.
pub fn pick_screen(hwnd: HWND) -> Option<Picked> {
    let f = close(hwnd)?;
    let screen = desktop::screen_at(desktop::cursor()).offset(-f.origin.0, -f.origin.1);
    let r = screen.intersect(&Rect { left: 0, top: 0, right: f.image.w, bottom: f.image.h });
    (!r.is_empty()).then(|| f.pick(r, None))
}

pub fn pick_all(hwnd: HWND) -> Option<Picked> {
    if VIDEO.get() {
        return pick_screen(hwnd); // a recording covers one screen at most
    }
    let f = close(hwnd)?;
    let r = Rect { left: 0, top: 0, right: f.image.w, bottom: f.image.h };
    Some(f.pick(r, None))
}

impl Frozen {
    fn pick(&self, r: Rect, window: Option<usize>) -> Picked {
        let window = window.map(|i| self.windows[i].hwnd);
        if VIDEO.get() {
            Picked::Video(Recording::Area(r.offset(self.origin.0, self.origin.1)), window)
        } else {
            Picked::Picture(Picture::crop(&self.image, r), window)
        }
    }
}

/// The screen a point is on.
fn screen_around(p: (i32, i32)) -> Option<Rect> {
    FROZEN.with_borrow(|f| {
        let (x, y) = f.as_ref()?.origin;
        Some(desktop::screen_at((p.0 + x, p.1 + y)).offset(-x, -y))
    })
}

fn to_win(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

pub fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        FROZEN.with_borrow(|f| {
            let Some(f) = f else { return };
            let d = Rect {
                left: ps.rcPaint.left,
                top: ps.rcPaint.top,
                right: ps.rcPaint.right,
                bottom: ps.rcPaint.bottom,
            };
            if d.is_empty() {
                return;
            }
            if d.width() >= f.image.w && d.height() >= f.image.h {
                draw(dc, f, d); // first appearance: nothing on screen yet that could flicker
                return;
            }
            // Compose off screen, then copy once, so dragging does not flicker.
            let back = CreateCompatibleDC(Some(dc));
            let bmp = CreateCompatibleBitmap(dc, d.width(), d.height());
            let old = SelectObject(back, bmp.into());
            let _ = SetViewportOrgEx(back, -d.left, -d.top, None);
            draw(back, f, d);
            let _ = SetViewportOrgEx(back, 0, 0, None);
            let _ = BitBlt(dc, d.left, d.top, d.width(), d.height(), Some(back), 0, 0, SRCCOPY);
            SelectObject(back, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(back);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Draws the part `d` of the selection screen.
fn draw(dc: HDC, f: &Frozen, d: Rect) {
    let copy = |r: Rect, from: &Bitmap| unsafe {
        let _ = BitBlt(dc, r.left, r.top, r.width(), r.height(), Some(from.dc), r.left, r.top, SRCCOPY);
    };
    let highlight = highlighted();
    unsafe {
        if let Some((r, _)) = &highlight {
            let bright = r.intersect(&d);
            if !bright.is_empty() {
                copy(bright, &f.image);
                let saved = SaveDC(dc);
                ExcludeClipRect(dc, bright.left, bright.top, bright.right, bright.bottom);
                copy(d, &f.dimmed);
                let _ = RestoreDC(dc, saved);
            } else {
                copy(d, &f.dimmed);
            }
        } else {
            copy(d, &f.dimmed);
        }
        if let Some((r, text)) = &highlight {
            let brush = CreateSolidBrush(if VIDEO.get() { RED } else { BLUE });
            if dragged().is_some() {
                // Just outside, so every selected pixel stays visible.
                FrameRect(dc, &grow(*r, 1), brush);
            } else {
                // Just inside, since windows often fill the screen.
                for i in 0..3 {
                    FrameRect(dc, &grow(*r, -i), brush);
                }
            }
            let _ = DeleteObject(brush.into());
            let (label, dpi) = label_rect(f, *r, text);
            draw_text(dc, label, dpi, text, Some(LABEL));
        }
        if dragged().is_none() {
            draw_text(dc, hint_rect(f), f.dpi, &hint(), Some(if VIDEO.get() { RED } else { LABEL }));
        }
    }
}

fn grow(r: Rect, by: i32) -> RECT {
    RECT { left: r.left - by, top: r.top - by, right: r.right + by, bottom: r.bottom + by }
}

fn font(dpi: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -14 * dpi / 96, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        )
    }
}

/// Width of a text box for `text`, including its margins.
pub fn text_width(text: &str, dpi: i32) -> i32 {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = font(dpi);
        let old = SelectObject(dc, font.into());
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &text, &mut size);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        size.cx + 20 * dpi / 96
    }
}

/// Draws centred white text, on a box of the given colour if there is one.
pub fn draw_text(dc: HDC, r: Rect, dpi: i32, text: &str, background: Option<COLORREF>) {
    unsafe {
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut r = to_win(r);
        if let Some(color) = background {
            let brush = CreateSolidBrush(color);
            FillRect(dc, &r, brush);
            let _ = DeleteObject(brush.into());
        }
        let font = font(dpi);
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ff_ffff));
        DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
}

/// Above the highlighted area, or inside its top edge when there is no room.
fn label_rect(f: &Frozen, s: Rect, text: &str) -> (Rect, i32) {
    let dpi = desktop::dpi_at((s.left + f.origin.0, s.top + f.origin.1));
    let (w, h, gap) = (text_width(text, dpi), 24 * dpi / 96, 4 * dpi / 96);
    let left = s.left.min(f.image.w - w).max(0);
    let top = if s.top >= h + gap { s.top - h - gap } else { s.top + gap };
    (Rect { left, top, right: left + w, bottom: top + h }, dpi)
}

/// Asks for a repaint of the area this highlight and its label touch.
fn invalidate(hwnd: HWND, r: Rect, text: &str) {
    let label = FROZEN.with_borrow(|f| f.as_ref().map(|f| label_rect(f, r, text).0));
    unsafe {
        let _ = InvalidateRect(Some(hwnd), Some(&grow(r, 1)), false);
        if let Some(label) = label {
            let _ = InvalidateRect(Some(hwnd), Some(&to_win(label)), false);
        }
    }
}
