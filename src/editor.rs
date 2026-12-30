//! The image editor: a window with tools on the left, layers on the right, and the image between.
//!
//! Windows calls back into `wndproc` from inside many of its functions, so `ED` must never be
//! borrowed while calling anything that can send a message. Drawing with GDI is fine.

use crate::capture::Bitmap;
use crate::doc::*;
use crate::library_model::check_name;
use crate::paint::{self, Canvas, Mask};
use crate::pixels::{self, Rect};
use crate::{app, desktop, images, library, output, project};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::core::{s, w, Error, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const FONTS: i32 = 200;
const TYPING: i32 = 201;
/// Sent to ourselves after a choice in the list of fonts.
const WM_FONT: u32 = WM_APP;

/// Sizes of the panels at 100% scaling.
const TOP: i32 = 88;
const LEFT: i32 = 124;
const RIGHT: i32 = 208;
const ROW: i32 = 30;

const COLORS: [u32; 9] =
    [0xe53935, 0xfb8c00, 0xffeb3b, 0x43a047, 0x1e88e5, 0x8e24aa, 0x000000, 0x757575, 0xffffff];
const LINES: [f32; 12] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 30.0];
const LETTERS: [f32; 18] = [
    10.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0, 42.0, 48.0, 60.0, 72.0, 96.0, 120.0, 160.0, 200.0,
];
const BLURS: [f32; 11] = [4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 24.0, 32.0, 48.0, 64.0];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Select,
    Crop,
    Add(Kind),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Tool(Tool),
    Turn(Turn),
    Undo,
    Redo,
    Copy,
    Save,
    SaveCopy,
    ZoomIn,
    ZoomOut,
    Fit,
    WholeImage,
    CropDone,
    Color(u32),
    MoreColors,
    Smaller,
    Larger,
    Filled,
    Bold,
    Italic,
    EditText,
    Layer(usize),
    Hide(usize),
    Up,
    Down,
    Straighten,
    Duplicate,
    Delete,
}

/// The same under another name, for where `Action::Tool` is in the way.
type Mode = Tool;

struct Button {
    action: Action,
    at: Rect,
    text: String,
    on: bool,
    enabled: bool,
}

/// What the mouse is doing while its button is down.
#[derive(Clone)]
enum Drag {
    Draw,
    /// Moving the selected layer, from where the mouse was last.
    Move(Point),
    /// Resizing: which handle, and the layer as it was.
    Handle(usize, Layer),
    /// Resizing or drawing the crop, as if it were a box.
    CropHandle(usize, Layer),
    CropMove(Point),
    /// Turning the layer: how it was, and the direction from its pivot to the mouse then.
    Turn(Layer, f32),
    /// Moving the pivot.
    Pivot,
    Pan((i32, i32)),
}

struct Editor {
    hwnd: HWND,
    dpi: i32,
    font: HFONT,
    path: PathBuf,
    /// The file as it was before any edits.
    original: Vec<u8>,
    /// The number under which the layers were last saved.
    id: Option<String>,
    source: Vec<u32>,
    /// The original, turned the way the document says.
    base: Vec<u32>,
    base_turn: (bool, u8),
    /// The image with its layers, as it is shown.
    canvas: Bitmap,
    stale: bool,
    doc: Doc,
    saved: Doc,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    /// The document before the current drag or typing.
    before: Option<Doc>,
    tool: Tool,
    selected: Option<usize>,
    drag: Option<Drag>,
    /// The text layer that is being typed.
    typing: Option<usize>,
    /// None fits the image to the window.
    zoom: Option<f32>,
    /// How far the image is moved from the middle, in window pixels.
    pan: (i32, i32),
    hover: Option<Action>,
    /// How many layers are scrolled out of the list.
    skipped: usize,
    /// How the next layer of each kind will look.
    styles: Vec<Layer>,
}

thread_local! {
    static ED: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

/// Runs `f` on the editor if it is open. `f` must not call anything that sends messages.
fn with<R>(f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
    ED.with_borrow_mut(|e| e.as_mut().map(f))
}

fn window() -> Option<HWND> {
    with(|e| e.hwnd)
}

fn child(id: i32) -> Option<HWND> {
    window().and_then(|h| unsafe { GetDlgItem(Some(h), id) }.ok())
}

fn warn(text: &str) {
    unsafe {
        MessageBoxW(window(), &HSTRING::from(text), w!("Snapich"), MB_ICONWARNING);
    }
}

fn unpack_pixels(image: &images::Decoded) -> Vec<u32> {
    image.bgr.chunks(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])).collect()
}

/// Where the original and the layers of an edited image are kept.
fn project_path(image: &Path, id: &str) -> PathBuf {
    let dir = image.parent().unwrap_or(Path::new(""));
    dir.join("Editable originals").join(format!("{id}.{}", project::EXTENSION))
}

/// The file with the original and layers that belongs to an image, if there is one.
pub fn project_of(image: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(image).ok()?.take(64 * 1024).read_to_end(&mut start).ok()?;
    Some(project_path(image, &project::find_mark(&start)?)).filter(|p| p.exists())
}

/// Goes on under the new name when the image that is being edited gets renamed.
pub fn renamed(from: &Path, to: &Path) {
    if with(|e| e.path == from && { e.path = to.into(); true }) == Some(true) {
        update();
    }
}

/// How long the editor takes to show a change to an image of this size, in milliseconds:
/// drawing the layers and shrinking the image to the window.
pub fn measure_change(w: i32, h: i32) -> Result<(f64, f64)> {
    let base = vec![0x40_80c0u32; (w * h) as usize];
    let mut canvas = Bitmap::new(w, h)?;
    let window = Bitmap::new(w.min(1300), w.min(1300) * h / w)?;
    let shape = |kind, x: f32, y: f32, width: f32, height: f32| Layer {
        kind, points: vec![(x, y), (x + width, y + height)], angle: 0.0, pivot: None, color: 0xe53935, size: 12.0, filled: false,
        hidden: false, text: String::new(), font: String::new(), bold: false, italic: false,
    };
    let layers = vec![
        shape(Kind::Blur, 50.0, 50.0, 400.0, 60.0), shape(Kind::Box, 100.0, 200.0, 900.0, 500.0),
        shape(Kind::Arrow, 200.0, 600.0, 500.0, -300.0), shape(Kind::Highlight, 300.0, 80.0, 500.0, 50.0),
    ];
    let doc = Doc { layers, ..Doc::new(w, h) };
    let mut best = (f64::MAX, f64::MAX);
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let px = canvas.pixels_mut();
        px.copy_from_slice(&base);
        paint::layers(&doc, &mut Canvas { px, w, h }, &letters);
        let drawn = start.elapsed().as_secs_f64() * 1000.0;
        unsafe {
            SetStretchBltMode(window.dc, HALFTONE);
            StretchBlt(window.dc, 0, 0, window.w, window.h, Some(canvas.dc), 0, 0, w, h, SRCCOPY).ok()?;
            let _ = GdiFlush();
        }
        best = (best.0.min(drawn), best.1.min(start.elapsed().as_secs_f64() * 1000.0 - drawn));
    }
    Ok(best)
}

/// Opens an image, with its layers if it was edited before.
pub fn open(path: &Path) {
    if window().is_some() {
        if with(|e| e.path == path) != Some(true) && !close() {
            return;
        }
        if let Some(hwnd) = window() {
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            return;
        }
    }
    if let Err(e) = create(path) {
        warn(&format!("Could not open that image: {}", e.message()));
    }
}

fn create(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path).map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    let id = project::find_mark(&bytes);
    let earlier = id.as_ref().and_then(|id| project::unpack(&std::fs::read(project_path(path, id)).ok()?));
    let earlier = earlier.filter(|p| p.belongs_to(&bytes));
    let id = id.filter(|_| earlier.is_some());
    let (original, doc) = earlier.map_or((bytes, None), |p| (p.original, Some(p.doc)));
    let image = images::decode_bytes(&original, None)?;
    let size = (image.w as i32, image.h as i32);
    let doc = doc.filter(|d| d.source == size).unwrap_or(Doc::new(size.0, size.1));
    let source = unpack_pixels(&image);
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("SnapichEditor"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time
        let at = desktop::cursor();
        let (dpi, screen) = (desktop::dpi_at(at), desktop::screen_at(at));
        let px = |v: i32| v * dpi / 96;
        let w = (size.0 + px(LEFT + RIGHT + 80)).clamp(px(1080), (screen.width() * 9 / 10).max(px(1080)));
        let h = (size.1 + px(TOP + 100)).clamp(px(640), (screen.height() * 85 / 100).max(px(640)));
        let (w, h) = (w.min(screen.width()), h.min(screen.height()));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("Snapich editor"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            screen.left + (screen.width() - w) / 2,
            screen.top + (screen.height() - h) / 2,
            w, h, None, None, Some(instance), None,
        )?;
        let style = WS_CHILD | WS_VSCROLL | WINDOW_STYLE((CBS_DROPDOWNLIST | CBS_SORT | CBS_HASSTRINGS) as u32);
        let fonts = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("COMBOBOX"), None, style, 0, 0, px(180), px(400),
            Some(hwnd), Some(HMENU(FONTS as isize as *mut _)), Some(instance), None,
        )?;
        list_fonts(fonts);
        let styles = KINDS
            .iter()
            .map(|(kind, _)| Layer {
                kind: *kind,
                points: Vec::new(),
                angle: 0.0,
                pivot: None,
                color: if *kind == Kind::Highlight { 0xffeb3b } else { 0xe53935 },
                size: match kind {
                    Kind::Text | Kind::Number | Kind::Bubble => nearest(&LETTERS, 24.0 * dpi as f32 / 96.0),
                    Kind::Blur => nearest(&BLURS, 12.0 * dpi as f32 / 96.0),
                    _ => nearest(&LINES, 4.0 * dpi as f32 / 96.0),
                },
                filled: *kind == Kind::Bubble,
                hidden: false,
                text: String::new(),
                font: "Segoe UI".into(),
                bold: false,
                italic: false,
            })
            .collect();
        ED.set(Some(Editor {
            hwnd,
            dpi,
            font: HFONT::default(),
            path: path.into(),
            original,
            id,
            source,
            base: Vec::new(),
            base_turn: (false, 9),
            canvas: Bitmap::new(1, 1)?,
            stale: true,
            saved: doc.clone(),
            doc,
            undo: Vec::new(),
            redo: Vec::new(),
            before: None,
            tool: Tool::Select,
            selected: None,
            drag: None,
            typing: None,
            zoom: None,
            pan: (0, 0),
            hover: None,
            skipped: 0,
            styles,
        }));
        // A large picture is shown small, so what is added to it has to be larger.
        with(|e| {
            let larger = 1.0 / e.scale();
            e.styles.iter_mut().for_each(|l| l.size = nearest(steps(l.kind), l.size * larger));
        });
        set_dpi(dpi);
        update();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    Ok(())
}

fn nearest(steps: &[f32], v: f32) -> f32 {
    steps.iter().copied().min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs())).unwrap()
}

unsafe extern "system" fn add_font(font: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, to: LPARAM) -> i32 {
    unsafe {
        let name = &(*font).lfFaceName;
        // Names with @ are for vertical writing.
        if name[0] != b'@' as u16 {
            let to = Some(HWND(to.0 as *mut _));
            let name = LPARAM(name.as_ptr() as isize);
            if SendMessageW(to.unwrap(), CB_FINDSTRINGEXACT, Some(WPARAM(usize::MAX)), Some(name)).0 < 0 {
                SendMessageW(to.unwrap(), CB_ADDSTRING, None, Some(name));
            }
        }
    }
    1
}

fn list_fonts(to: HWND) {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let all = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        EnumFontFamiliesExW(dc, &all, Some(add_font), LPARAM(to.0 as isize), 0);
        let _ = DeleteDC(dc);
    }
}

fn set_dpi(dpi: i32) {
    unsafe {
        let font = CreateFontW(
            -12 * dpi / 96, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        let old = with(|e| {
            e.dpi = dpi;
            std::mem::replace(&mut e.font, font)
        });
        if let Some(fonts) = child(FONTS) {
            SendMessageW(fonts, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        if let Some(old) = old {
            let _ = DeleteObject(old.into());
        }
    }
}

// ---- Letters ----

fn letter_font(l: &Layer, height: f32) -> HFONT {
    let weight = if l.bold { FW_BOLD } else { FW_NORMAL };
    unsafe {
        CreateFontW(
            -(height.round().max(1.0) as i32), 0, 0, 0, weight.0 as i32, l.italic as u32, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0,
            &HSTRING::from(l.font.as_str()),
        )
    }
}

/// Runs `f` with the size of the text, a drawing surface with its font, and the text itself.
fn measure<R>(l: &Layer, height: f32, f: impl FnOnce(SIZE, HFONT, &mut Vec<u16>) -> R) -> R {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = letter_font(l, height);
        let old = SelectObject(dc, font.into());
        let mut text: Vec<u16> = l.text.encode_utf16().collect();
        if text.is_empty() || text.last() == Some(&10) {
            text.push(32); // so that an empty line has a height
        }
        let mut r = RECT::default();
        DrawTextW(dc, &mut text, &mut r, DT_CALCRECT | DT_NOPREFIX);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let result = f(SIZE { cx: r.right, cy: r.bottom }, font, &mut text);
        let _ = DeleteObject(font.into());
        result
    }
}

/// Space around text, for its background and for slanted letters that stick out.
fn margin(size: f32) -> i32 {
    (size / 4.0).round() as i32
}

/// Draws the letters of a text or number.
fn letters(l: &Layer) -> Mask {
    measure(l, l.size, |size, font, text| {
        let pad = if l.kind == Kind::Text { margin(l.size) } else { 0 };
        let (w, h) = ((size.cx + 2 * pad).clamp(1, 16_000), (size.cy + pad).clamp(1, 16_000));
        let Ok(bmp) = Bitmap::new(w, h) else { return Mask { w: 0, h: 0, cover: Vec::new() } };
        unsafe {
            let old = SelectObject(bmp.dc, font.into());
            SetBkMode(bmp.dc, TRANSPARENT);
            SetTextColor(bmp.dc, COLORREF(0xff_ffff));
            let mut r = RECT { left: pad, top: pad / 2, right: w, bottom: h };
            let align = if l.kind == Kind::Bubble { DT_CENTER } else { DT_LEFT };
            DrawTextW(bmp.dc, text, &mut r, align | DT_NOPREFIX | DT_NOCLIP);
            SelectObject(bmp.dc, old);
        }
        Mask { w, h, cover: bmp.pixels().iter().map(|p| (p >> 8) as u8).collect() }
    })
}

/// Makes the area of a text or number match its letters.
fn fit_letters(l: &mut Layer) {
    if !l.is_written() {
        return;
    }
    let size = measure(l, l.size, |s, _, _| s);
    let a = l.area();
    let (x, y) = a.center();
    match l.kind {
        Kind::Text => {
            let pad = margin(l.size);
            l.points[1] = (a.left + (size.cx + 2 * pad) as f32, a.top + (size.cy + pad) as f32);
            l.points[0] = (a.left, a.top);
            l.keep_place((x, y));
        }
        Kind::Bubble => {
            let w = (size.cx as f32 / 2.0 + l.size * 0.7).max(l.size * 1.5);
            let h = size.cy as f32 / 2.0 + l.size * 0.4;
            l.points[0] = (x - w, y - h);
            l.points[1] = (x + w, y + h);
        }
        _ => {
            let r = (l.size * 0.9).max(size.cx as f32 * 0.7);
            l.points = vec![(x - r, y - r), (x + r, y + r)];
        }
    }
}

// ---- Editing ----

impl Editor {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    fn client(&self) -> (i32, i32) {
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        (r.right, r.bottom)
    }
    /// The part of the window for the image.
    fn view(&self) -> Rect {
        let (w, h) = self.client();
        let (left, top) = (self.px(LEFT), self.px(TOP));
        Rect { left, top, right: (w - self.px(RIGHT)).max(left + 1), bottom: h.max(top + 1) }
    }
    /// The part of the image that is shown: all of it while cropping.
    fn shown(&self) -> [i32; 4] {
        let (w, h) = self.doc.size();
        if self.tool == Tool::Crop { [0, 0, w, h] } else { self.doc.kept() }
    }
    fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| {
            let (v, s, edge) = (self.view(), self.shown(), self.px(32));
            let fit = |room: i32, size: i32| (room - edge).max(10) as f32 / size as f32;
            fit(v.width(), s[2] - s[0]).min(fit(v.height(), s[3] - s[1])).min(1.0)
        })
    }
    /// Where the left top corner of the shown part is in the window.
    fn corner(&self) -> (f32, f32) {
        let (v, s, z) = (self.view(), self.shown(), self.scale());
        let (w, h) = ((s[2] - s[0]) as f32 * z, (s[3] - s[1]) as f32 * z);
        let place = |from: i32, to: i32, size: f32, pan: i32| ((from + to) as f32 - size) / 2.0 + pan as f32;
        (place(v.left, v.right, w, self.pan.0).round(), place(v.top, v.bottom, h, self.pan.1).round())
    }
    fn to_image(&self, p: (i32, i32)) -> Point {
        let (c, s, z) = (self.corner(), self.shown(), self.scale());
        ((p.0 as f32 - c.0) / z + s[0] as f32, (p.1 as f32 - c.1) / z + s[1] as f32)
    }
    fn to_window(&self, p: Point) -> Point {
        let (c, s, z) = (self.corner(), self.shown(), self.scale());
        ((p.0 - s[0] as f32) * z + c.0, (p.1 - s[1] as f32) * z + c.1)
    }
    /// A few window pixels, measured in the image.
    fn near(&self) -> f32 {
        self.px(5) as f32 / self.scale()
    }

    /// Changes the image without affecting the undo history. For use during a drag.
    fn touch(&mut self) {
        self.stale = true;
    }
    /// Remembers the state before a change that can be undone.
    fn begin(&mut self) {
        self.before = Some(self.doc.clone());
    }
    fn finish(&mut self) {
        if let Some(before) = self.before.take().filter(|b| *b != self.doc) {
            self.undo.push(before);
            self.redo.clear();
        }
        self.stale = true;
    }
    fn change(&mut self, f: impl FnOnce(&mut Editor)) {
        self.begin();
        f(self);
        self.finish();
    }
    fn go_to(&mut self, doc: Doc) {
        self.doc = doc;
        self.selected = None;
        self.stale = true;
    }

    /// The layer that the options at the top are about: the selected one, or the next one.
    fn style(&self) -> Option<&Layer> {
        match (self.tool, self.selected.and_then(|i| self.doc.layers.get(i))) {
            (Tool::Crop, _) => None,
            (_, Some(l)) => Some(l),
            (Tool::Add(kind), None) => self.styles.iter().find(|s| s.kind == kind),
            _ => None,
        }
    }
    /// Changes how the selected layer looks, and the next ones of its kind.
    fn restyle(&mut self, f: impl Fn(&mut Layer)) {
        let Some(kind) = self.style().map(|s| s.kind) else { return };
        f(self.styles.iter_mut().find(|s| s.kind == kind).unwrap());
        let Some(i) = self.selected else { return };
        let typing = self.typing.is_some(); // the whole typing is one step to undo
        if !typing {
            self.begin();
        }
        let l = &mut self.doc.layers[i];
        f(l);
        fit_letters(l);
        if !typing {
            self.finish();
        }
        self.stale = true;
    }

    fn turned_base(&mut self) {
        let turn = (self.doc.flipped, self.doc.quarters);
        if self.base_turn != turn {
            self.base = paint::turned(&self.source, &self.doc);
            self.base_turn = turn;
        }
    }

    /// The finished image, without anything that only belongs to the window.
    fn flatten(&mut self) -> (Vec<u8>, i32, i32) {
        self.turned_base();
        let (w, h) = self.doc.size();
        let mut px = self.base.clone();
        paint::layers(&self.doc, &mut Canvas { px: &mut px, w, h }, &letters);
        let [left, top, right, bottom] = self.doc.kept();
        let mut rgb = Vec::with_capacity(((right - left) * (bottom - top) * 3) as usize);
        for y in top..bottom {
            for p in &px[(y * w + left) as usize..(y * w + right) as usize] {
                rgb.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
            }
        }
        (rgb, right - left, bottom - top)
    }

    /// Brings `canvas` up to date.
    fn draw_canvas(&mut self) -> Result<()> {
        self.turned_base();
        let (w, h) = self.doc.size();
        if (self.canvas.w, self.canvas.h) != (w, h) {
            self.canvas = Bitmap::new(w, h)?;
        }
        let px = self.canvas.pixels_mut();
        px.copy_from_slice(&self.base);
        let mut doc = self.doc.clone();
        if let Some(l) = self.typing.and_then(|i| doc.layers.get_mut(i)) {
            // The box for typing is there instead.
            l.hidden = l.kind == Kind::Text;
            l.text.clear();
        }
        paint::layers(&doc, &mut Canvas { px: &mut *px, w, h }, &letters);
        if self.tool == Tool::Crop {
            let [left, top, right, bottom] = self.doc.kept();
            for (y, row) in px.chunks_mut(w as usize).enumerate() {
                let inside = (top..bottom).contains(&(y as i32));
                for (x, p) in row.iter_mut().enumerate() {
                    if !inside || !(left..right).contains(&(x as i32)) {
                        *p = *p >> 2 & 0x3f_3f3f;
                    }
                }
            }
        }
        self.stale = false;
        Ok(())
    }

    fn crop_box(&self) -> Layer {
        let [l, t, r, b] = self.doc.kept().map(|v| v as f32);
        Layer { kind: Kind::Box, points: vec![(l, t), (r, b)], ..self.styles[0].clone() }
    }
    /// The handles that can be dragged now, in the window.
    fn handles(&self) -> Vec<Point> {
        let points = match (self.tool, self.selected) {
            (Tool::Crop, _) => self.crop_box().handles(),
            (_, Some(i)) if self.typing.is_none() => self.doc.layers[i].handles(),
            _ => Vec::new(),
        };
        points.into_iter().map(|p| self.to_window(p)).collect()
    }
    /// The layer that can be turned now, with its handle for that and its pivot, in the window.
    fn turning(&self) -> Option<(usize, Point, Point)> {
        let i = self.selected.filter(|_| self.tool != Tool::Crop && self.typing.is_none())?;
        let l = &self.doc.layers[i];
        let (v, far) = (self.view(), self.px(28) as f32);
        // Above the layer, or below it if there is no room or something in the way.
        let spot = |up: bool| {
            let (at, angle) = if l.is_line() {
                (l.area().center(), l.direction())
            } else {
                let a = l.area();
                (l.to_picture((a.center().0, if up { a.top } else { a.bottom })), l.angle)
            };
            let (x, y) = self.to_window(at);
            let far = if up { far } else { -far };
            (x + angle.sin() * far, y - angle.cos() * far)
        };
        let edge = self.px(10);
        let room = Rect { left: v.left + edge, top: v.top + edge, right: v.right - edge, bottom: v.bottom - edge };
        // A bubble has it on the side without the tail.
        let up = l.kind != Kind::Bubble || l.points[2].1 > l.area().center().1;
        let (first, second) = (spot(up), spot(!up));
        let fits = |p: Point| room.contains((p.0 as i32, p.1 as i32));
        Some((i, if fits(first) || !fits(second) { first } else { second }, self.to_window(l.pivot())))
    }
    /// Starts turning the layer or moving its pivot, if the mouse is on a handle for that.
    fn turn_at(&self, p: (i32, i32)) -> Option<Drag> {
        let (i, handle, pivot) = self.turning()?;
        let (l, mouse) = (&self.doc.layers[i], (p.0 as f32, p.1 as f32));
        // On a small layer, leave most of it for moving it.
        let a = l.area();
        let small = a.width().max(a.height()) * self.scale() < self.px(70) as f32;
        if distance(mouse, handle) <= self.px(10) as f32 {
            let at = self.to_picture_from(l.pivot(), p);
            Some(Drag::Turn(l.clone(), at))
        } else if distance(mouse, pivot) <= self.px(if small { 5 } else { 8 }) as f32 {
            Some(Drag::Pivot)
        } else {
            None
        }
    }
    /// The direction from a point in the image to the mouse.
    fn to_picture_from(&self, from: Point, mouse: (i32, i32)) -> f32 {
        let at = self.to_image(mouse);
        (at.1 - from.1).atan2(at.0 - from.0)
    }
    fn handle_at(&self, p: (i32, i32)) -> Option<usize> {
        let reach = self.px(8) as f32;
        self.handles().iter().position(|h| distance(*h, (p.0 as f32, p.1 as f32)) <= reach)
    }
}

fn shift_held() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

fn ctrl_held() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn mouse_down(p: (i32, i32)) {
    if let Some(Some(action)) = with(|e| e.button_at(p)) {
        return act(action);
    }
    if with(|e| e.view().contains(p)) != Some(true) {
        return;
    }
    let was_typing = with(|e| e.typing.is_some()) == Some(true);
    stop_typing();
    let write = with(|e| {
        let at = e.to_image(p);
        if let Some(h) = e.handle_at(p) {
            e.begin();
            e.drag = Some(match e.selected {
                _ if e.tool == Tool::Crop => Drag::CropHandle(h, e.crop_box()),
                Some(i) => Drag::Handle(h, e.doc.layers[i].clone()),
                None => return None,
            });
            return None;
        }
        if let Some(drag) = e.turn_at(p) {
            e.begin();
            e.drag = Some(drag);
            return None;
        }
        let near = e.near();
        let on_selected = e.selected.is_some_and(|i| e.doc.layers[i].hit(at, near));
        match e.tool {
            Tool::Crop => {
                e.begin();
                let b = e.crop_box();
                let whole = e.doc.crop.is_none();
                e.drag = Some(if b.area().contains(at) && !whole {
                    Drag::CropMove(at)
                } else {
                    // A new area, drawn from its first corner.
                    Drag::CropHandle(2, Layer { points: vec![at, (at.0 + 1.0, at.1 + 1.0)], ..b })
                });
            }
            Tool::Add(Kind::Text) if !was_typing => {
                let there = e.doc.layer_at(at, near).filter(|i| e.doc.layers[*i].kind == Kind::Text);
                if there.is_some() && there == e.selected {
                    e.begin();
                    e.drag = Some(Drag::Move(at));
                } else if let Some(i) = there {
                    e.selected = Some(i);
                    return Some(i);
                } else {
                    e.begin();
                    let mut l = e.styles.iter().find(|s| s.kind == Kind::Text).unwrap().clone();
                    let top = at.1 - l.size * 0.75;
                    l.points = vec![(at.0, top), (at.0, top)];
                    fit_letters(&mut l);
                    e.doc.layers.push(l);
                    e.selected = Some(e.doc.layers.len() - 1);
                    return e.selected;
                }
            }
            _ if on_selected && !matches!(e.tool, Tool::Add(Kind::Pen)) => {
                e.begin();
                e.drag = Some(Drag::Move(at));
            }
            Tool::Add(kind) if kind != Kind::Text => {
                e.begin();
                let mut l = e.styles.iter().find(|s| s.kind == kind).unwrap().clone();
                l.points = match kind {
                    Kind::Pen => vec![at],
                    Kind::Bubble => vec![at; 3],
                    _ => vec![at, at],
                };
                if kind == Kind::Number {
                    l.text = e.doc.next_number();
                    fit_letters(&mut l);
                }
                e.doc.layers.push(l);
                e.selected = Some(e.doc.layers.len() - 1);
                e.drag = Some(if kind == Kind::Number { Drag::Move(at) } else { Drag::Draw });
                e.touch();
            }
            _ => {
                e.selected = e.doc.layer_at(at, near);
                e.begin();
                e.drag = Some(if e.selected.is_some() { Drag::Move(at) } else { Drag::Pan(p) });
            }
        }
        None
    });
    if let Some(Some(i)) = write {
        start_typing(i);
    } else if let Some(hwnd) = window() {
        unsafe { SetCapture(hwnd) };
    }
    update();
}

fn mouse_move(p: (i32, i32)) {
    let even = shift_held();
    let redraw = with(|e| {
        let at = e.to_image(p);
        let Some(drag) = e.drag.clone() else {
            let now = e.button_at(p);
            return std::mem::replace(&mut e.hover, now) != now;
        };
        match (drag, e.selected) {
            (Drag::Draw, Some(i)) => {
                let close = e.scale();
                let l = &mut e.doc.layers[i];
                if l.kind == Kind::Bubble {
                    // The tail stays where the drag began, and the box follows the mouse.
                    l.points[0] = at;
                    l.points[1] = at;
                    fit_letters(l);
                } else if l.kind == Kind::Pen {
                    // Points closer than two pixels on screen add nothing but work.
                    if distance(*l.points.last().unwrap(), at) * close >= 2.0 {
                        l.points.push(at);
                    }
                } else if l.is_line() {
                    l.points[1] = if even { snap_angle(l.points[0], at) } else { at };
                } else {
                    let (x, y) = l.points[0];
                    let (mut dx, mut dy) = (at.0 - x, at.1 - y);
                    if even {
                        let side = dx.abs().max(dy.abs());
                        (dx, dy) = (side.copysign(dx), side.copysign(dy));
                    }
                    l.points[1] = (x + dx, y + dy);
                }
            }
            (Drag::Move(from), Some(i)) => {
                e.doc.layers[i].move_by(at.0 - from.0, at.1 - from.1);
                e.drag = Some(Drag::Move(at));
            }
            (Drag::Handle(h, start), Some(i)) => {
                let mut l = start.drag_handle(h, at, even);
                if l.is_written() {
                    // The size of letters goes in small steps, so keep the opposite corner still.
                    fit_letters(&mut l);
                    if h < 4 {
                        let (was, now) = (start.handles()[(h + 2) % 4], l.handles()[(h + 2) % 4]);
                        l.move_by(was.0 - now.0, was.1 - now.1);
                    }
                    if let Some(tip) = start.tip().filter(|_| h < 4) {
                        l.set_tip(tip);
                    }
                    l.pivot = start.pivot;
                }
                e.doc.layers[i] = l;
            }
            (Drag::Turn(start, from), Some(i)) => {
                let by = e.to_picture_from(start.pivot(), p) - from;
                let to = snap_direction(start.direction() + by, even);
                let mut l = start;
                l.turn_by(to - l.direction());
                if l.angle.abs() < 0.0001 {
                    l.angle = 0.0; // straight letters are the sharpest
                }
                e.doc.layers[i] = l;
            }
            (Drag::Pivot, Some(i)) => {
                let near = e.px(6) as f32 / e.scale();
                let l = &mut e.doc.layers[i];
                // It snaps to the middle, the corners and the ends.
                let corner = l.handles().into_iter().find(|h| distance(*h, at) <= near);
                let middle = l.area().center();
                l.pivot = if distance(middle, at) <= near { None } else { corner.or(Some(at)) };
            }
            (Drag::CropHandle(h, start), _) => e.doc.set_crop(start.drag_handle(h, at, even).area()),
            (Drag::CropMove(from), _) => {
                let (w, h) = e.doc.size();
                let [l, t, r, b] = e.doc.kept();
                let dx = ((at.0 - from.0).round() as i32).clamp(-l, w - r);
                let dy = ((at.1 - from.1).round() as i32).clamp(-t, h - b);
                e.doc.crop = Some([l + dx, t + dy, r + dx, b + dy]);
                e.drag = Some(Drag::CropMove((from.0 + dx as f32, from.1 + dy as f32)));
            }
            (Drag::Pan(_), _) if e.zoom.is_none() => return false, // it is all visible
            (Drag::Pan(from), _) => {
                e.pan = (e.pan.0 + p.0 - from.0, e.pan.1 + p.1 - from.1);
                e.drag = Some(Drag::Pan(p));
                return true;
            }
            _ => return false,
        }
        e.touch();
        true
    });
    if redraw == Some(true) {
        repaint();
    }
    if let Some(hwnd) = window() {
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

/// A direction in radians, moved to a nearby multiple of 90 degrees, or to steps of 15 degrees.
fn snap_direction(angle: f32, steps: bool) -> f32 {
    let step = if steps { 15f32.to_radians() } else { 90f32.to_radians() };
    let near = (angle / step).round() * step;
    if steps || (angle - near).abs() < 1.5f32.to_radians() { near } else { angle }
}

fn mouse_up() {
    let mut write = None;
    let dragged = with(|e| {
        let Some(drag) = e.drag.take() else { return false };
        if let (Drag::Draw, Some(i), Some(Kind::Bubble)) = (&drag, e.selected, e.style().map(|l| l.kind)) {
            let reach = e.near() * 4.0;
            let l = &mut e.doc.layers[i];
            let tip = l.points[2];
            if distance(l.area().center(), tip) < reach {
                // Only a click: the bubble goes above what was clicked, or below at the top.
                let up = if tip.1 > l.size * 4.0 { -3.0 } else { 3.0 };
                let middle = (tip.0 + l.size * 1.5, tip.1 + l.size * up);
                l.points = vec![middle, middle, tip];
                fit_letters(l);
            }
            e.stale = true;
            write = Some(i);
            return true; // it becomes one step to undo together with the typing
        }
        if let (Drag::Draw, Some(i)) = (&drag, e.selected) {
            let l = &e.doc.layers[i];
            let (a, z) = (l.area(), e.scale());
            if l.kind != Kind::Pen && a.width().max(a.height()) * z < 4.0 {
                // A click without a drag: select what is there instead.
                e.doc.layers.pop();
                let at = l_start(&a);
                e.selected = e.doc.layer_at(at, e.near());
            }
        }
        e.finish();
        true
    });
    if dragged == Some(true) {
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some(i) = write {
            start_typing(i);
        }
        update();
    }
}

fn l_start(a: &Area) -> Point {
    (a.left, a.top)
}

/// Opens a box over a text layer to type in.
fn start_typing(index: usize) {
    let Some(hwnd) = window() else { return };
    let text = with(|e| {
        if e.before.is_none() {
            e.begin();
        }
        e.selected = Some(index);
        e.typing = Some(index);
        e.stale = true;
        e.doc.layers[index].text.replace('\n', "\r\n")
    });
    let bubble = with(|e| e.doc.layers[index].kind == Kind::Bubble) == Some(true);
    unsafe {
        let align = if bubble { ES_CENTER } else { ES_LEFT | ES_AUTOHSCROLL };
        let style = WS_CHILD | WS_BORDER | WINDOW_STYLE((ES_MULTILINE | align | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
        let instance = GetModuleHandleW(None).ok().map(|h| h.into());
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("EDIT"), &HSTRING::from(text.unwrap_or_default()), style, 0, 0, 10, 10,
            Some(hwnd), Some(HMENU(TYPING as isize as *mut _)), instance, None,
        ) else {
            return;
        };
        place_typing();
        let _ = ShowWindow(edit, SW_SHOW);
        let _ = SetFocus(Some(edit));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

fn typed() -> Option<String> {
    let edit = child(TYPING)?;
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
        let len = GetWindowTextW(edit, &mut buf) as usize;
        Some(String::from_utf16_lossy(&buf[..len]).replace("\r\n", "\n"))
    }
}

/// Makes the box for typing match the text, its font and the zoom.
fn place_typing() {
    let Some(edit) = child(TYPING) else { return };
    let text = typed().unwrap_or_default();
    let place = with(|e| {
        let i = e.typing?;
        e.stale |= e.doc.layers[i].kind == Kind::Bubble; // it grows with its text
        let l = &mut e.doc.layers[i];
        l.text = text;
        fit_letters(l);
        let (l, z) = (e.doc.layers[i].clone(), e.scale());
        let size = measure(&l, l.size * z, |s, _, _| s);
        let extra = (l.size * z) as i32;
        let (x, y) = if l.kind == Kind::Bubble {
            let (x, y) = e.to_window(l.area().center());
            (x as i32 - (size.cx + extra) / 2, y as i32 - size.cy / 2)
        } else {
            let ((x, y), pad) = (e.to_window(l.points[0]), (margin(l.size) as f32 * z) as i32);
            (x as i32 + pad, y as i32 + pad / 2)
        };
        Some((letter_font(&l, l.size * z), x, y, size, extra))
    });
    let Some(Some((font, x, y, size, height))) = place else { return };
    unsafe {
        let old = HGDIOBJ(SendMessageW(edit, WM_GETFONT, None, None).0 as *mut _);
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
        let _ = MoveWindow(edit, x - 2, y - 2, size.cx + height + 4, size.cy + height / 4 + 4, true);
        if !old.is_invalid() {
            let _ = DeleteObject(old);
        }
    }
}

/// Puts what was typed into the picture. A text without letters disappears.
fn stop_typing() {
    let (Some(edit), Some(text)) = (child(TYPING), typed()) else { return };
    let hwnd = with(|e| {
        if let Some(i) = e.typing.take() {
            if text.trim().is_empty() {
                e.doc.layers.remove(i);
                e.selected = None;
            } else {
                e.doc.layers[i].text = text.trim_end().into();
                fit_letters(&mut e.doc.layers[i]);
            }
        }
        e.finish();
        e.hwnd
    });
    unsafe {
        let font = HGDIOBJ(SendMessageW(edit, WM_GETFONT, None, None).0 as *mut _);
        let _ = DestroyWindow(edit);
        let _ = DeleteObject(font);
        let _ = SetFocus(hwnd);
    }
}

fn act(action: Action) {
    use Action::*;
    // Changing how text looks goes on while typing; anything else ends it.
    let keeps_typing = matches!(
        action,
        Color(_) | MoreColors | Smaller | Larger | Filled | Bold | Italic | ZoomIn | ZoomOut | Fit
    );
    if !keeps_typing {
        stop_typing();
    }
    match action {
        Copy => return copy(),
        Save => {
            save();
            return;
        }
        SaveCopy => return save_copy(),
        MoreColors => {
            if let Some(color) = choose_color() {
                with(|e| e.restyle(|l| l.color = color));
            }
        }
        EditText => {
            if let Some(Some(i)) = with(|e| e.selected) {
                start_typing(i);
            }
        }
        _ => _ = with(|e| e.act(action)),
    }
    place_typing();
    update();
}

impl Editor {
    fn act(&mut self, action: Action) {
        match action {
            Action::Tool(t) => {
                self.tool = t;
                self.selected = None;
                self.pan = if t == Tool::Crop { (0, 0) } else { self.pan };
                self.stale = true;
            }
            Action::Turn(t) => self.change(|e| e.doc.turn(t)),
            Action::Undo => {
                if let Some(d) = self.undo.pop() {
                    self.redo.push(self.doc.clone());
                    self.go_to(d);
                }
            }
            Action::Redo => {
                if let Some(d) = self.redo.pop() {
                    self.undo.push(self.doc.clone());
                    self.go_to(d);
                }
            }
            Action::ZoomIn => self.zoom_to(self.scale() * 1.25, None),
            Action::ZoomOut => self.zoom_to(self.scale() / 1.25, None),
            Action::Fit => (self.zoom, self.pan) = (None, (0, 0)),
            Action::WholeImage => self.change(|e| e.doc.crop = None),
            Action::CropDone => self.act(Action::Tool(Tool::Select)),
            Action::Color(c) => self.restyle(|l| l.color = c),
            Action::Smaller | Action::Larger => {
                let steps = self.style().map_or(&LINES[..], |l| steps(l.kind));
                self.restyle(|l| {
                    let next = if action == Action::Larger {
                        steps.iter().copied().find(|s| *s > l.size + 0.01)
                    } else {
                        steps.iter().rev().copied().find(|s| *s < l.size - 0.01)
                    };
                    l.size = next.unwrap_or(l.size);
                });
            }
            Action::Filled => {
                let on = self.style().is_some_and(|l| l.filled);
                self.restyle(|l| l.filled = !on);
            }
            Action::Bold => {
                let on = self.style().is_some_and(|l| l.bold);
                self.restyle(|l| l.bold = !on);
            }
            Action::Italic => {
                let on = self.style().is_some_and(|l| l.italic);
                self.restyle(|l| l.italic = !on);
            }
            Action::Layer(i) => {
                if self.tool != Tool::Select {
                    self.act(Action::Tool(Tool::Select));
                }
                self.selected = Some(i);
            }
            Action::Hide(i) => self.change(|e| e.doc.layers[i].hidden = !e.doc.layers[i].hidden),
            Action::Up | Action::Down => {
                let Some(i) = self.selected else { return };
                let to = if action == Action::Up { i + 1 } else { i.wrapping_sub(1) };
                if to < self.doc.layers.len() {
                    self.change(|e| e.doc.layers.swap(i, to));
                    self.selected = Some(to);
                }
            }
            Action::Straighten => {
                let Some(i) = self.selected else { return };
                self.change(|e| {
                    let l = &mut e.doc.layers[i];
                    let tip = l.tip();
                    l.angle = 0.0;
                    tip.into_iter().for_each(|p| l.set_tip(p));
                });
            }
            Action::Duplicate => {
                let Some(i) = self.selected else { return };
                let by = self.px(16) as f32 / self.scale();
                self.change(|e| {
                    let mut l = e.doc.layers[i].clone();
                    l.move_by(by, by);
                    e.doc.layers.insert(i + 1, l);
                });
                self.selected = Some(i + 1);
            }
            Action::Delete => {
                let Some(i) = self.selected.take() else { return };
                self.change(|e| _ = e.doc.layers.remove(i));
            }
            Action::Copy | Action::Save | Action::SaveCopy | Action::MoreColors | Action::EditText => {}
        }
    }

    /// Zooms, keeping the point under `at` in place, or the middle of the window.
    fn zoom_to(&mut self, zoom: f32, at: Option<(i32, i32)>) {
        let v = self.view();
        let at = at.unwrap_or(((v.left + v.right) / 2, (v.top + v.bottom) / 2));
        let point = self.to_image(at);
        // Stop at the real size on the way, where every pixel is exactly one pixel.
        let old = self.scale();
        let zoom = if (old < 0.99 && zoom > 1.0) || (old > 1.01 && zoom < 1.0) { 1.0 } else { zoom };
        self.zoom = Some(zoom.clamp(0.05, 16.0));
        let moved = self.to_window(point);
        self.pan.0 += (at.0 as f32 - moved.0) as i32;
        self.pan.1 += (at.1 as f32 - moved.1) as i32;
    }
}

fn steps(kind: Kind) -> &'static [f32] {
    match kind {
        Kind::Text | Kind::Number | Kind::Bubble => &LETTERS,
        Kind::Blur => &BLURS,
        _ => &LINES,
    }
}

fn choose_color() -> Option<u32> {
    let (hwnd, now) = with(|e| (e.hwnd, e.style().map(|l| l.color)))?;
    let swap = |c: u32| c >> 16 & 255 | c & 0xff00 | (c & 255) << 16;
    let mut custom = COLORS.map(|c| COLORREF(swap(c))).to_vec();
    custom.resize(16, COLORREF(0xff_ffff));
    let mut choice = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(swap(now?)),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    unsafe {
        // Loaded only now, to keep starting the program fast.
        let lib = LoadLibraryExW(w!("comdlg32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let show = GetProcAddress(lib, s!("ChooseColorW"))?;
        let show: unsafe extern "system" fn(*mut CHOOSECOLORW) -> BOOL = std::mem::transmute(show);
        show(&mut choice).as_bool().then(|| swap(choice.rgbResult.0))
    }
}

// ---- Saving ----

fn copy() {
    stop_typing();
    let Some((hwnd, (rgb, w, h))) = with(|e| (e.hwnd, e.flatten())) else { return };
    if let Err(e) = output::copy(hwnd, &[(output::CF_DIB, pixels::dib_from_rgb(&rgb, w, h))]) {
        warn(&format!("Could not copy to the clipboard: {}", e.message()));
    }
}

/// Saves over the image. The original and the layers go into a file of their own.
fn save() -> bool {
    stop_typing();
    let result = with(|e| {
        if e.doc == e.saved {
            return Ok(());
        }
        let path = e.path.clone();
        e.save_to(&path)
    });
    library::changed();
    update();
    match result {
        Some(Err(e)) => {
            warn(&format!("Could not save the image: {e}"));
            false
        }
        _ => true,
    }
}

/// Saves under a new name and goes on with that one. The image that was open stays as it was.
fn save_copy() {
    let result = with(|e| {
        let dir = e.path.parent().unwrap_or(Path::new("")).to_path_buf();
        let name = e.path.file_stem().unwrap_or_default().to_string_lossy();
        let name = check_name(&format!("{name} edited")).unwrap_or("Snapich edited".into());
        let extension = e.path.extension().unwrap_or_default().to_string_lossy().into_owned();
        let to = output::free_path(&dir, &name, &extension);
        let id = e.id.take(); // stays with the first image
        let result = e.save_to(&to);
        match &result {
            Ok(()) => e.path = to,
            Err(_) => e.id = id,
        }
        result
    });
    if let Some(Err(e)) = result {
        warn(&format!("Could not save the copy: {e}"));
    }
    library::changed();
    update();
}

impl Editor {
    fn save_to(&mut self, path: &Path) -> std::io::Result<()> {
        let is_plain = self.doc == Doc::new(self.doc.source.0, self.doc.source.1);
        let id = new_id();
        let image = if is_plain {
            self.original.clone() // all edits were removed again
        } else {
            let (rgb, w, h) = self.flatten();
            let is_png = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
            let plain = if is_png {
                pixels::encode_png(&rgb, w, h).map_err(std::io::Error::other)?
            } else {
                pixels::encode_jpeg(&rgb, w, h).map_err(std::io::Error::other)?
            };
            project::mark(&plain, &id)
        };
        // The layers first: whatever goes wrong after that, nothing is lost.
        let layers = project_path(path, &id);
        if !is_plain {
            std::fs::create_dir_all(layers.parent().unwrap())?;
            std::fs::write(&layers, project::pack(&self.doc, &self.original, &image))?;
        }
        let part = path.with_extension("saving");
        let written = std::fs::write(&part, &image).and_then(|_| std::fs::rename(&part, path));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(&layers);
            return Err(e);
        }
        if let Some(old) = self.id.take() {
            let _ = std::fs::remove_file(project_path(path, &old));
        }
        self.id = (!is_plain).then_some(id);
        self.saved = self.doc.clone();
        Ok(())
    }
}

fn new_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seed = [now.as_nanos().to_le_bytes(), (std::process::id() as u128).to_le_bytes()].concat();
    format!("{:016x}", project::checksum(&seed))
}

/// Closes the window, asking about unsaved changes. False if the user wants to stay.
pub fn close() -> bool {
    stop_typing();
    let Some((hwnd, changed, name)) = with(|e| {
        (e.hwnd, e.doc != e.saved, e.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }) else {
        return true;
    };
    if changed {
        let text = HSTRING::from(format!("Save the changes to {name}?"));
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            match MessageBoxW(Some(hwnd), &text, w!("Snapich"), MB_YESNOCANCEL | MB_ICONQUESTION) {
                IDYES if !save() => return false,
                IDYES | IDNO => {}
                _ => return false,
            }
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    true
}

/// Saves without asking, because the program has to stop now. Nothing is lost by this, as every
/// change can still be undone from the layers.
pub fn save_now() {
    stop_typing();
    with(|e| {
        let path = e.path.clone();
        if e.doc != e.saved {
            let _ = e.save_to(&path);
        }
    });
}

// ---- The window ----

fn repaint() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Brings the title and the list of fonts up to date, and repaints.
fn update() {
    let Some((hwnd, title, font, at)) = with(|e| {
        let name = e.path.file_name().unwrap_or_default().to_string_lossy();
        let star = if e.doc == e.saved { "" } else { "*" };
        let font = e.style().filter(|l| l.is_typed()).map(|l| l.font.clone());
        let end = e.options().last().map_or(0, |b| b.at.right) + e.px(10);
        (e.hwnd, format!("{star}{name} - Snapich editor"), font, (end, e.px(51), e.px(190), e.px(400)))
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
        if let Some(fonts) = child(FONTS) {
            if let Some(name) = &font {
                let name = HSTRING::from(name.as_str());
                let i = SendMessageW(fonts, CB_FINDSTRINGEXACT, Some(WPARAM(usize::MAX)), Some(LPARAM(name.as_ptr() as isize)));
                SendMessageW(fonts, CB_SETCURSEL, Some(WPARAM(i.0 as usize)), None);
                let _ = MoveWindow(fonts, at.0, at.1, at.2, at.3, true);
            }
            let _ = ShowWindow(fonts, if font.is_some() { SW_SHOWNA } else { SW_HIDE });
        }
    }
    repaint();
}

impl Editor {
    fn text_width(&self, text: &str) -> i32 {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, self.font.into());
            let text: Vec<u16> = text.encode_utf16().collect();
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &text, &mut size);
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            size.cx
        }
    }

    /// Places buttons in a row from `x`, with a gap before those that begin a group.
    fn row(&self, mut x: i32, top: i32, items: Vec<(Action, &str, bool, bool, bool)>) -> Vec<Button> {
        let mut buttons = Vec::new();
        for (action, text, group, on, enabled) in items {
            x += if group { self.px(12) } else { self.px(3) };
            let is_color = matches!(action, Action::Color(_));
            let w = if is_color { self.px(26) } else { self.text_width(text) + self.px(18) };
            let at = Rect { left: x, top: self.px(top), right: x + w, bottom: self.px(top + 28) };
            x = at.right;
            buttons.push(Button { action, at, text: text.into(), on, enabled });
        }
        buttons
    }

    /// The options of the current tool or layer.
    fn options(&self) -> Vec<Button> {
        let top = 50;
        if self.tool == Tool::Crop {
            let cropped = self.doc.crop.is_some();
            let items = vec![
                (Action::CropDone, "Done (Enter)", false, true, true),
                (Action::WholeImage, "Whole image", false, false, cropped),
            ];
            return self.row(self.px(LEFT), top, items);
        }
        let Some(l) = self.style() else { return Vec::new() };
        let mut items = Vec::new();
        if l.kind != Kind::Blur {
            items.extend(COLORS.map(|c| (Action::Color(c), "", false, l.color == c, true)));
            items.push((Action::MoreColors, "More...", false, !COLORS.contains(&l.color), true));
        }
        let what = if l.kind == Kind::Blur { "Strength" } else if l.is_written() { "Size" } else { "Thickness" };
        let size = format!("{what} {}", l.size.round());
        let has_size = l.kind != Kind::Highlight && (!l.filled || l.is_written());
        if has_size {
            items.push((Action::Smaller, "\u{2212}", true, false, true));
            items.push((Action::Larger, &size, false, false, true));
            items.push((Action::Larger, "+", false, false, true));
        }
        match l.kind {
            Kind::Box | Kind::Ellipse => items.push((Action::Filled, "Filled", true, l.filled, true)),
            Kind::Text | Kind::Bubble => {
                items.push((Action::Bold, "Bold", true, l.bold, true));
                items.push((Action::Italic, "Italic", false, l.italic, true));
                items.push((Action::Filled, if l.kind == Kind::Text { "Background" } else { "Filled" }, false, l.filled, true));
            }
            _ => {}
        }
        self.row(self.px(LEFT), top, items)
    }

    fn buttons(&self) -> Vec<Button> {
        use Action::*;
        let (w, h) = self.client();
        let zoom = format!("{}%", (self.scale() * 100.0).round());
        let mut all = self.row(self.px(5), 8, vec![
            (Undo, "Undo", false, false, !self.undo.is_empty()),
            (Redo, "Redo", false, false, !self.redo.is_empty()),
            (Turn(crate::doc::Turn::Left), "Rotate left", true, false, true),
            (Turn(crate::doc::Turn::Right), "Rotate right", false, false, true),
            (Turn(crate::doc::Turn::FlipSideways), "Flip horizontal", false, false, true),
            (Turn(crate::doc::Turn::FlipUpDown), "Flip vertical", false, false, true),
            (ZoomOut, "\u{2212}", true, false, true),
            (Fit, &zoom, false, false, true),
            (ZoomIn, "+", false, false, true),
        ]);
        let mut right = self.row(0, 8, vec![
            (Copy, "Copy", false, false, true),
            (SaveCopy, "Save a copy", false, false, true),
            (Save, "Save", false, true, self.doc != self.saved),
        ]);
        let shift = w - self.px(10) - right.last().unwrap().at.right;
        right.iter_mut().for_each(|b| b.at = b.at.offset(shift, 0));
        all.append(&mut right);
        all.append(&mut self.options());

        let mut top = self.px(TOP + 8);
        let row = self.px(ROW);
        let tools = [(Mode::Select, "Select"), (Mode::Crop, "Crop")];
        for (tool, name) in tools.into_iter().chain(KINDS.map(|(k, n)| (Mode::Add(k), n))) {
            let at = Rect { left: self.px(8), top, right: self.px(LEFT - 8), bottom: top + row };
            all.push(Button { action: Tool(tool), at, text: name.into(), on: self.tool == tool, enabled: true });
            top += row + self.px(2);
        }

        let left = w - self.px(RIGHT - 8);
        let bottom = h - self.px(8);
        let half = self.px((RIGHT - 16 - 4) / 2);
        let has = self.selected.is_some() && self.typing.is_none();
        let last = self.doc.layers.len().wrapping_sub(1);
        let angle = self.selected.map_or(0.0, |i| self.doc.layers[i].angle.to_degrees().round());
        let y = bottom - 3 * (row + self.px(4));
        let at = Rect { left, top: y, right: left + 2 * half + self.px(4), bottom: y + row };
        let turned = has && self.selected.is_some_and(|i| self.doc.layers[i].angle != 0.0);
        let text = if turned { format!("Straighten ({angle}\u{b0})") } else { "Straighten".into() };
        all.push(Button { action: Straighten, at, text, on: false, enabled: turned });
        for (i, (action, text, on)) in [
            (Up, "Move up", has && self.selected != Some(last)),
            (Down, "Move down", has && self.selected != Some(0)),
            (Duplicate, "Duplicate", has),
            (Delete, "Delete", has),
        ].into_iter().enumerate() {
            let x = left + (i as i32 % 2) * (half + self.px(4));
            let y = bottom - (2 - i as i32 / 2) * (row + self.px(4));
            let at = Rect { left: x, top: y, right: x + half, bottom: y + row };
            all.push(Button { action, at, text: text.into(), on: false, enabled: on });
        }
        let y_limit = bottom - 3 * (row + self.px(6));
        for (n, i) in (0..self.doc.layers.len()).rev().skip(self.skipped).enumerate() {
            let y = self.px(TOP + 36) + n as i32 * row;
            if y + row > y_limit {
                break;
            }
            let l = &self.doc.layers[i];
            let split = left + self.px(30);
            let eye = Rect { left, top: y, right: split, bottom: y + row };
            all.push(Button { action: Hide(i), at: eye, text: String::new(), on: !l.hidden, enabled: true });
            let name = Rect { left: split, top: y, right: w - self.px(8), bottom: y + row };
            all.push(Button { action: Layer(i), at: name, text: l.title(), on: self.selected == Some(i), enabled: true });
        }
        all
    }
    fn button_at(&self, p: (i32, i32)) -> Option<Action> {
        self.buttons().into_iter().find(|b| b.enabled && b.at.contains(p)).map(|b| b.action)
    }

    fn hint(&self) -> &'static str {
        match self.tool {
            _ if self.typing.is_some() => "",
            Tool::Crop => "Drag an area to keep. Nothing is lost: you can change it at any time.",
            Tool::Add(Kind::Bubble) if self.doc.layers.iter().all(|l| l.kind != Kind::Bubble) => {
                "Drag from what it should point at to where the bubble goes."
            }
            _ if self.style().is_some() => "",
            Tool::Select if self.doc.layers.is_empty() => "Choose a tool on the left to add something.",
            Tool::Select => "Click something you added to move, resize or change it.",
            _ => "",
        }
    }

    fn write(&self, dc: HDC, r: Rect, text: &str, color: u32, align: DRAW_TEXT_FORMAT) {
        if text.is_empty() {
            return; // an empty list has no valid address to give to Windows
        }
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut r = RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        unsafe {
            SelectObject(dc, self.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(color));
            DrawTextW(dc, &mut text, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    }

    fn paint(&mut self, dc: HDC) -> Result<()> {
        if self.stale {
            self.draw_canvas()?;
        }
        let (w, h) = self.client();
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let mut back = Bitmap::new(w, h)?;
        let v = self.view();
        let fill = |r: Rect, color: u32| unsafe {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(back.dc, &RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, brush);
            let _ = DeleteObject(brush.into());
        };
        let all = Rect { left: 0, top: 0, right: w, bottom: h };
        fill(all, 0xdc_dcdc);

        // Only the pixels that are visible, which matters when zoomed in on a large image.
        let (s, z, c) = (self.shown(), self.scale(), self.corner());
        let (from, to) = (self.to_image((v.left, v.top)), self.to_image((v.right, v.bottom)));
        let part = [
            (from.0.floor() as i32).max(s[0]), (from.1.floor() as i32).max(s[1]),
            (to.0.ceil() as i32).min(s[2]), (to.1.ceil() as i32).min(s[3]),
        ];
        if part[0] < part[2] && part[1] < part[3] {
            let place = |v: i32, from: i32, c: f32| ((v - from) as f32 * z + c).round() as i32;
            let (x, y) = (place(part[0], s[0], c.0), place(part[1], s[1], c.1));
            let (x2, y2) = (place(part[2], s[0], c.0), place(part[3], s[1], c.1));
            unsafe {
                SetStretchBltMode(back.dc, if z < 1.0 { HALFTONE } else { COLORONCOLOR });
                let _ = StretchBlt(
                    back.dc, x, y, x2 - x, y2 - y, Some(self.canvas.dc),
                    part[0], part[1], part[2] - part[0], part[3] - part[1], SRCCOPY,
                );
            }
        }
        self.paint_handles(&mut back, w, h);

        let fill = |r: Rect, color: u32| unsafe {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(back.dc, &RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, brush);
            let _ = DeleteObject(brush.into());
        };
        for r in [Rect { bottom: v.top, ..all }, Rect { right: v.left, top: v.top, ..all }, Rect { left: v.right, top: v.top, ..all }] {
            fill(r, 0xf7_f7f7);
        }
        let title = Rect { left: v.right + self.px(8), top: v.top + self.px(8), right: w, bottom: v.top + self.px(32) };
        let count = self.doc.layers.len();
        self.write(back.dc, title, if count == 0 { "Layers: none yet" } else { "Layers, top first" }, 0x60_6060, DT_LEFT);
        let hint = Rect { left: v.left + self.px(190) * (self.tool == Tool::Crop) as i32 + self.px(6), top: self.px(50), right: w, bottom: self.px(78) };
        self.write(back.dc, hint, self.hint(), 0x60_6060, DT_LEFT);

        let buttons = self.buttons();
        for b in &buttons {
            let hovered = b.enabled && self.hover == Some(b.action);
            let color = match (b.on, hovered) {
                _ if matches!(b.action, Action::Color(_) | Action::Hide(_)) => 0xf7_f7f7,
                (true, _) if b.enabled => 0xff_e0c4, // light blue
                (_, true) => 0xe4_e4e4,
                _ if matches!(b.action, Action::Tool(_) | Action::Layer(_)) => 0xf7_f7f7,
                _ => 0xee_eeee,
            };
            fill(b.at, color);
            let ink = if b.enabled { 0x20_2020 } else { 0xb0_b0b0 };
            let (align, left) = match b.action {
                Action::Tool(_) => (DT_LEFT, self.px(34)),
                Action::Layer(_) => (DT_LEFT, self.px(4)),
                _ => (DT_CENTER, 0),
            };
            let faded = matches!(b.action, Action::Layer(i) if self.doc.layers[i].hidden);
            let r = Rect { left: b.at.left + left, ..b.at };
            self.write(back.dc, r, &b.text, if faded { 0xa0_a0a0 } else { ink }, align);
        }
        let icons: Vec<Layer> = buttons.iter().flat_map(|b| self.icon(b)).collect();
        paint_shapes(&mut back, icons);
        unsafe {
            let _ = BitBlt(dc, 0, 0, w, h, Some(back.dc), 0, 0, SRCCOPY);
        }
        Ok(())
    }

    fn shape(&self, kind: Kind, points: Vec<Point>, color: u32, size: f32, filled: bool) -> Layer {
        Layer { kind, points, color, size, filled, text: String::new(), ..self.styles[0].clone() }
    }

    fn paint_handles(&self, back: &mut Bitmap, w: i32, h: i32) {
        let v = self.view();
        let handles = self.handles();
        let mut shapes = Vec::new();
        let is_line = self.selected.is_some_and(|i| self.doc.layers[i].is_line()) && self.tool != Tool::Crop;
        if handles.len() >= 4 && !is_line {
            let around = vec![handles[0], handles[1], handles[2], handles[3], handles[0]];
            shapes.push(self.shape(Kind::Pen, around, 0x1e88e5, 1.0, false));
        }
        let circle = |(x, y): Point, r: f32, color: u32| {
            self.shape(Kind::Ellipse, vec![(x - r, y - r), (x + r, y + r)], color, 1.0, true)
        };
        let r = self.px(4) as f32;
        for p in handles {
            shapes.extend([circle(p, r + 1.0, 0x1e88e5), circle(p, r - 1.0, 0xffffff)]);
        }
        if let Some((_, at, pivot)) = self.turning() {
            let u = self.dpi as f32 / 96.0;
            shapes.extend([circle(at, 10.0 * u, 0xffffff), circle(at, 9.0 * u, 0x1e88e5)]);
            // An arrow that goes most of the way around.
            let on = |degrees: f32, r: f32| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                (at.0 + cos * r * u, at.1 + sin * r * u)
            };
            let arc = (0..=9).map(|i| on(-200.0 + i as f32 * 25.0, 4.5)).collect();
            shapes.push(self.shape(Kind::Pen, arc, 0xffffff, 1.6 * u, false));
            let end = on(25.0, 4.5);
            for side in [on(-20.0, 1.6), on(-14.0, 7.4)] {
                shapes.push(self.shape(Kind::Line, vec![end, side], 0xffffff, 1.6 * u, false));
            }
            shapes.extend([circle(pivot, 6.5 * u, 0xffffff), circle(pivot, 5.0 * u, 0xe00000)]);
        }
        if !v.is_empty() && w > 0 && h > 0 {
            paint_shapes(back, shapes);
        }
    }

    /// Small pictures on the buttons, made with the same shapes as in the image.
    fn icon(&self, b: &Button) -> Vec<Layer> {
        let r = b.at;
        let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
        let u = self.dpi as f32 / 96.0;
        match b.action {
            Action::Color(c) => {
                let circle = |r: f32| vec![(cx - r * u, cy - r * u), (cx + r * u, cy + r * u)];
                let ring = if b.on { 0x1e88e5 } else { 0xb0b0b0 };
                let mut parts = vec![self.shape(Kind::Ellipse, circle(if b.on { 12.0 } else { 9.0 }), ring, 1.0, true)];
                if b.on {
                    parts.push(self.shape(Kind::Ellipse, circle(10.0), 0xf7f7f7, 1.0, true));
                }
                parts.push(self.shape(Kind::Ellipse, circle(8.0), c, 1.0, true));
                parts
            }
            Action::Hide(_) => {
                let at = |x: f32, y: f32| (cx + x * u, cy + y * u);
                let mut parts = vec![self.shape(Kind::Box, vec![at(-6.5, -6.5), at(6.5, 6.5)], 0x808080, u, false)];
                if b.on {
                    parts.push(self.shape(Kind::Line, vec![at(-3.5, 0.0), at(-1.0, 3.0)], 0x1e88e5, 2.0 * u, false));
                    parts.push(self.shape(Kind::Line, vec![at(-1.0, 3.0), at(4.0, -3.5)], 0x1e88e5, 2.0 * u, false));
                }
                parts
            }
            Action::Tool(t) => {
                let at = |x: f32, y: f32| (r.left as f32 + (9.0 + x) * u, cy + (y - 8.0) * u);
                let line = |a: Point, b: Point| self.shape(Kind::Line, vec![a, b], 0x404040, 1.6 * u, false);
                match t {
                    Tool::Select => vec![self.shape(Kind::Arrow, vec![at(14.0, 15.0), at(3.0, 2.0)], 0x404040, 2.0 * u, false)],
                    Tool::Crop => vec![
                        line(at(4.0, 0.0), at(4.0, 12.0)), line(at(4.0, 12.0), at(16.0, 12.0)),
                        line(at(0.0, 4.0), at(12.0, 4.0)), line(at(12.0, 4.0), at(12.0, 16.0)),
                    ],
                    Tool::Add(Kind::Text) => vec![
                        line(at(2.0, 2.0), at(14.0, 2.0)), line(at(8.0, 2.0), at(8.0, 14.0)),
                    ],
                    Tool::Add(Kind::Bubble) => {
                        vec![self.shape(Kind::Bubble, vec![at(0.0, 1.0), at(16.0, 11.0), at(4.0, 16.0)], 0x404040, 7.0 * u, false)]
                    }
                    Tool::Add(Kind::Pen) => {
                        let wave = [(1.0, 12.0), (4.0, 5.0), (7.0, 4.0), (9.0, 11.0), (12.0, 11.0), (15.0, 3.0)];
                        vec![self.shape(Kind::Pen, wave.map(|p| at(p.0, p.1)).into(), 0x404040, 1.8 * u, false)]
                    }
                    Tool::Add(Kind::Highlight) => vec![
                        self.shape(Kind::Box, vec![at(0.0, 3.0), at(16.0, 13.0)], 0xffe54a, u, true),
                        line(at(3.0, 8.0), at(13.0, 8.0)),
                    ],
                    Tool::Add(Kind::Blur) => (0..9).map(|i| {
                        let (x, y) = ((i % 3) as f32 * 5.0 + 1.0, (i / 3) as f32 * 5.0 + 1.0);
                        let shade = [0x606060, 0xa8a8a8, 0xd0d0d0][(i * 2 % 3 + i / 3) as usize % 3];
                        self.shape(Kind::Box, vec![at(x, y), at(x + 5.0, y + 5.0)], shade, u, true)
                    }).collect(),
                    Tool::Add(Kind::Number) => vec![
                        self.shape(Kind::Ellipse, vec![at(0.0, 0.0), at(16.0, 16.0)], 0x404040, u, true),
                        self.shape(Kind::Line, vec![at(8.5, 4.5), at(8.5, 11.5)], 0xffffff, 1.6 * u, false),
                        self.shape(Kind::Line, vec![at(8.5, 4.5), at(6.5, 6.0)], 0xffffff, 1.4 * u, false),
                    ],
                    Tool::Add(kind @ (Kind::Line | Kind::Arrow)) => {
                        vec![self.shape(kind, vec![at(1.0, 14.0), at(15.0, 2.0)], 0x404040, 1.6 * u, false)]
                    }
                    Tool::Add(kind) => vec![self.shape(kind, vec![at(1.0, 3.0), at(15.0, 13.0)], 0x404040, 1.6 * u, false)],
                }
            }
            _ => Vec::new(),
        }
    }
}

fn paint_shapes(to: &mut Bitmap, shapes: Vec<Layer>) {
    let (w, h) = (to.w, to.h);
    let doc = Doc { layers: shapes, ..Doc::new(w, h) };
    paint::layers(&doc, &mut Canvas { px: to.pixels_mut(), w, h }, &|_| Mask { w: 0, h: 0, cover: Vec::new() });
}

/// Keyboard shortcuts. True if the message has been dealt with.
pub fn handles(msg: &MSG) -> bool {
    let Some(hwnd) = window() else { return false };
    if msg.message != WM_KEYDOWN || unsafe { GetAncestor(msg.hwnd, GA_ROOT) } != hwnd {
        return false;
    }
    let (ctrl, shift) = (ctrl_held(), shift_held());
    let key = VIRTUAL_KEY(msg.wParam.0 as u16);
    let typing = Some(msg.hwnd) == child(TYPING);
    let action = match key {
        VK_S if ctrl && shift => Action::SaveCopy,
        VK_S if ctrl => Action::Save,
        VK_B if ctrl => Action::Bold,
        VK_I if ctrl => Action::Italic,
        VK_ESCAPE | VK_RETURN if typing && (key == VK_ESCAPE || ctrl) => {
            stop_typing();
            update();
            return true;
        }
        _ if typing || msg.hwnd != hwnd => return false,
        VK_Z if ctrl && shift => Action::Redo,
        VK_Z if ctrl => Action::Undo,
        VK_Y if ctrl => Action::Redo,
        VK_C if ctrl => Action::Copy,
        VK_D if ctrl => Action::Duplicate,
        VK_W if ctrl => {
            close();
            return true;
        }
        _ if ctrl && !matches!(key, VK_0 | VK_OEM_PLUS | VK_OEM_MINUS | VK_ADD | VK_SUBTRACT) => return false,
        VK_DELETE | VK_BACK => Action::Delete,
        VK_OEM_PLUS | VK_ADD => Action::ZoomIn,
        VK_OEM_MINUS | VK_SUBTRACT => Action::ZoomOut,
        VK_0 => Action::Fit,
        VK_RETURN | VK_ESCAPE if with(|e| e.tool) == Some(Tool::Crop) => Action::CropDone,
        VK_RETURN if with(|e| e.selected.is_some() && e.style().is_some_and(|l| l.is_typed())) == Some(true) => Action::EditText,
        VK_ESCAPE => Action::Tool(Tool::Select),
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
            let by = if shift { 10.0 } else { 1.0 };
            let (dx, dy) = match key {
                VK_LEFT => (-by, 0.0),
                VK_RIGHT => (by, 0.0),
                VK_UP => (0.0, -by),
                _ => (0.0, by),
            };
            with(|e| {
                if let Some(i) = e.selected {
                    e.change(|e| e.doc.layers[i].move_by(dx, dy));
                }
            });
            update();
            return true;
        }
        VK_V => Action::Tool(Tool::Select),
        VK_C => Action::Tool(Tool::Crop),
        VK_T => Action::Tool(Tool::Add(Kind::Text)),
        VK_A => Action::Tool(Tool::Add(Kind::Arrow)),
        VK_L => Action::Tool(Tool::Add(Kind::Line)),
        VK_R => Action::Tool(Tool::Add(Kind::Box)),
        VK_E => Action::Tool(Tool::Add(Kind::Ellipse)),
        VK_P => Action::Tool(Tool::Add(Kind::Pen)),
        VK_H => Action::Tool(Tool::Add(Kind::Highlight)),
        VK_B => Action::Tool(Tool::Add(Kind::Blur)),
        VK_N => Action::Tool(Tool::Add(Kind::Number)),
        VK_U => Action::Tool(Tool::Add(Kind::Bubble)),
        _ => return false,
    };
    act(action);
    true
}

fn choose_font() {
    let Some(fonts) = child(FONTS) else { return };
    unsafe {
        let i = SendMessageW(fonts, CB_GETCURSEL, None, None).0;
        if i < 0 {
            return;
        }
        let mut name = [0u16; 256];
        if SendMessageW(fonts, CB_GETLBTEXTLEN, Some(WPARAM(i as usize)), None).0 >= 255 {
            return;
        }
        let len = SendMessageW(fonts, CB_GETLBTEXT, Some(WPARAM(i as usize)), Some(LPARAM(name.as_mut_ptr() as isize))).0;
        let name = String::from_utf16_lossy(&name[..len.max(0) as usize]);
        with(|e| e.restyle(|l| l.font = name.clone()));
        place_typing();
        update();
    }
    focus();
}

/// Lets the keyboard work on the image or the text again.
fn focus() {
    unsafe {
        let _ = SetFocus(child(TYPING).or(window()));
    }
}

fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point(lp);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    let turns = (wp.0 >> 16) as i16 as f32 / 120.0;
    let (ctrl, shift) = (ctrl_held(), shift_held());
    with(|e| {
        if p.x >= e.view().right {
            let most = e.doc.layers.len().saturating_sub(1);
            e.skipped = (e.skipped as f32 - turns).clamp(0.0, most as f32) as usize;
        } else if ctrl {
            e.zoom_to(e.scale() * 1.25f32.powf(turns), Some((p.x, p.y)));
        } else if e.zoom.is_some() {
            let by = (turns * e.px(80) as f32) as i32;
            if shift { e.pan.0 += by } else { e.pan.1 += by }
        }
    });
    place_typing();
    repaint();
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            with(|e| _ = e.paint(dc));
            let _ = EndPaint(hwnd, &ps);
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            place_typing();
            update();
        }
        WM_GETMINMAXINFO => {
            let dpi = with(|e| e.dpi).unwrap_or(96);
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 940 * dpi / 96, y: 560 * dpi / 96 };
        }
        WM_DPICHANGED => {
            let r = unsafe { *(lp.0 as *const RECT) };
            set_dpi((wp.0 & 0xffff) as i32);
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            }
        }
        WM_LBUTTONDOWN => {
            if child(TYPING).is_none() {
                unsafe { _ = SetFocus(Some(hwnd)) };
            }
            mouse_down(point(lp));
        }
        WM_LBUTTONDBLCLK => {
            let p = point(lp);
            let text = with(|e| {
                let i = e.selected.filter(|_| e.view().contains(p) && e.tool != Tool::Crop)?;
                let l = &e.doc.layers[i];
                (l.is_typed() && l.hit(e.to_image(p), e.near()) && e.typing.is_none()).then_some(i)
            });
            match text.flatten() {
                Some(i) => {
                    start_typing(i);
                    update();
                }
                None => mouse_down(p), // two quick clicks on a button count twice
            }
        }
        WM_MBUTTONDOWN => {
            let p = point(lp);
            with(|e| e.drag = e.drag.take().or(Some(Drag::Pan(p))));
            unsafe { SetCapture(hwnd) };
        }
        WM_MOUSEMOVE => mouse_move(point(lp)),
        WM_MOUSELEAVE => {
            with(|e| e.hover = None);
            repaint();
        }
        WM_LBUTTONUP | WM_MBUTTONUP => mouse_up(),
        WM_CAPTURECHANGED => mouse_up(),
        WM_MOUSEWHEEL => wheel(hwnd, wp, lp),
        WM_SETCURSOR if lp.0 as u32 & 0xffff == HTCLIENT => unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(hwnd, &mut p);
            let p = (p.x, p.y);
            let cursor = with(|e| {
                let at = e.to_image(p);
                let over = |i: usize| e.doc.layers[i].hit(at, e.near());
                if !e.view().contains(p) || wp.0 != e.hwnd.0 as usize {
                    IDC_ARROW
                } else if e.handle_at(p).is_some() || e.turn_at(p).is_some() {
                    IDC_HAND
                } else if e.selected.is_some_and(over) || e.tool == Tool::Select && e.doc.layer_at(at, e.near()).is_some() {
                    IDC_SIZEALL
                } else if e.tool == Tool::Select {
                    IDC_ARROW
                } else {
                    IDC_CROSS
                }
            });
            if HWND(wp.0 as *mut _) != hwnd {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            SetCursor(LoadCursorW(None, cursor.unwrap_or(IDC_ARROW)).ok());
            return LRESULT(1);
        },
        WM_CTLCOLOREDIT if Some(HWND(lp.0 as *mut _)) == child(TYPING) => {
            // Typing looks like the result, on a colour on which it can be read.
            let (mut color, mut back) = (0, 0xff_ffff);
            with(|e| {
                if let Some(l) = e.style() {
                    (color, back) = (l.color, paint::contrast(l.color));
                    if l.kind == Kind::Bubble && l.filled {
                        (color, back) = (back, color);
                    }
                }
            });
            let swap = |c: u32| COLORREF(c >> 16 & 255 | c & 0xff00 | (c & 255) << 16);
            unsafe {
                let dc = HDC(wp.0 as *mut _);
                SetTextColor(dc, swap(color));
                SetBkColor(dc, swap(back));
                SetDCBrushColor(dc, swap(back));
                return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
            }
        }
        WM_COMMAND => match ((wp.0 & 0xffff) as i32, (wp.0 >> 16) as u32) {
            (TYPING, EN_CHANGE) => {
                place_typing();
                repaint();
            }
            // The list is still busy closing, so go on when it is done.
            (FONTS, CBN_SELENDOK | CBN_SELENDCANCEL) => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_FONT, wp, lp);
            },
            _ => {}
        },
        WM_FONT if (wp.0 >> 16) as u32 == CBN_SELENDOK => choose_font(),
        WM_FONT => focus(),
        WM_CLOSE => _ = close(),
        WM_DESTROY => {
            if let Some(e) = ED.take() {
                unsafe {
                    let _ = DeleteObject(e.font.into());
                }
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// Opens the newest image, for the tray menu.
pub fn open_newest() {
    match app::captures_dir().ok().and_then(|d| library::newest_image(&d)) {
        Some(path) => open(&path),
        None => app::message(&app::how_to_capture(), MB_ICONINFORMATION),
    }
}
