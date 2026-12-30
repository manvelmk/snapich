//! The captures library: a window with a thumbnail for every image in the captures folder.
//!
//! Windows calls back into `wndproc` from inside many of its functions, so `LIB` must never be
//! borrowed while calling anything that can send a message.

use crate::images;
use crate::library_model::{check_name, clock_text, file_drop, matches, Slots};
use crate::overlay::{draw_text, text_width};
use crate::{app, desktop, editor, output, pixels, video_editor};
use std::cell::RefCell;
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const SEARCH: i32 = 100;
const LIST: i32 = 101;
const STATUS: i32 = 102;
const EMPTY: i32 = 103;
const OPEN: i32 = 110;
const COPY: i32 = 111;
const RENAME: i32 = 112;
const DELETE: i32 = 113;
const SHOW: i32 = 114;
const EDIT: i32 = 115;
const BUTTONS: [(i32, PCWSTR, i32); 6] = [
    (EDIT, w!("Edit"), 70),
    (OPEN, w!("Open"), 70),
    (COPY, w!("Copy"), 70),
    (RENAME, w!("Rename"), 78),
    (DELETE, w!("Delete"), 70),
    (SHOW, w!("Show in folder"), 118),
];

// Not in the `windows` crate: label styles for centred text and for showing "&" as it is.
const SS_CENTER: u32 = 0x1;
const SS_NOPREFIX: u32 = 0x80;

const WM_THUMBNAIL: u32 = WM_APP + 10;
const WM_REFRESH: u32 = WM_APP + 11;

/// Identifies one version of a file, so an edited image gets a new thumbnail.
type Key = (PathBuf, SystemTime);

#[derive(Clone, PartialEq)]
struct Entry {
    path: PathBuf,
    /// The file name without its extension.
    name: String,
    modified: SystemTime,
    bytes: u64,
}

impl Entry {
    fn key(&self) -> Key {
        (self.path.clone(), self.modified)
    }
    fn is_video(&self) -> bool {
        images::is_video(&self.path)
    }
}

struct Library {
    hwnd: HWND,
    dpi: i32,
    font: HFONT,
    images: HIMAGELIST,
    /// Every capture, newest first.
    files: Vec<Entry>,
    /// Those that match the search, as positions in `files`.
    shown: Vec<usize>,
    search: String,
    /// Selected at the next refresh instead of the current selection.
    select_next: Option<PathBuf>,
    slots: Slots<Key>,
    /// Asked for but not here yet, or impossible to decode.
    requested: HashSet<Key>,
    jobs: Arc<Jobs>,
}

struct Job {
    key: Key,
    size: (u32, u32),
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    stop: bool,
}

#[derive(Default)]
struct Jobs {
    queue: Mutex<Queue>,
    ready: Condvar,
}

struct Thumbnail {
    key: Key,
    size: (u32, u32),
    image: Option<images::Decoded>,
    /// For videos, such as 0:42.
    length: Option<String>,
}

thread_local! {
    static LIB: RefCell<Option<Library>> = const { RefCell::new(None) };
}

/// Runs `f` on the library if it is open. `f` must not call anything that sends messages.
fn with<R>(f: impl FnOnce(&mut Library) -> R) -> Option<R> {
    LIB.with_borrow_mut(|l| l.as_mut().map(f))
}

fn window() -> Option<HWND> {
    with(|l| l.hwnd)
}

fn item(id: i32) -> HWND {
    window().and_then(|h| unsafe { GetDlgItem(Some(h), id) }.ok()).unwrap_or_default()
}

fn list(msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(item(LIST), msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

fn thumbnail_size(dpi: i32) -> (i32, i32) {
    (200 * dpi / 96, 130 * dpi / 96)
}

pub fn open() -> Result<()> {
    unsafe {
        if let Some(hwnd) = window() {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
            return Ok(());
        }
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: w!("SnapichLibrary"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time

        let at = desktop::cursor();
        let (dpi, screen) = (desktop::dpi_at(at), desktop::screen_at(at));
        let w = (1040 * dpi / 96).min(screen.width() * 9 / 10);
        let h = (700 * dpi / 96).min(screen.height() * 8 / 10);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("Snapich library"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            screen.left + (screen.width() - w) / 2,
            screen.top + (screen.height() - h) / 2,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        let add = |ex: WINDOW_EX_STYLE, class: PCWSTR, text: PCWSTR, style: u32, id: i32| {
            CreateWindowExW(
                ex, class, text, WS_CHILD | WINDOW_STYLE(style), 0, 0, 0, 0,
                Some(hwnd), Some(HMENU(id as isize as *mut _)), Some(instance), None,
            )
            .unwrap_or_default()
        };
        let visible = WS_VISIBLE.0;
        let none = WINDOW_EX_STYLE(0);
        let search = add(WS_EX_CLIENTEDGE, w!("EDIT"), w!(""), visible | ES_AUTOHSCROLL as u32, SEARCH);
        SendMessageW(search, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Search (Ctrl+F)").0 as isize)));
        for (id, text, _) in BUTTONS {
            add(none, w!("BUTTON"), text, visible, id);
        }
        let style = LVS_ICON | LVS_OWNERDATA | LVS_SHOWSELALWAYS | LVS_EDITLABELS | LVS_AUTOARRANGE;
        let view = add(none, WC_LISTVIEWW, w!("Captures"), visible | style, LIST);
        SendMessageW(view, LVM_SETEXTENDEDLISTVIEWSTYLE, None, Some(LPARAM(LVS_EX_DOUBLEBUFFER as isize)));
        let _ = SetWindowTheme(view, w!("Explorer"), None);
        add(none, w!("STATIC"), w!(""), visible | SS_NOPREFIX, STATUS);
        add(none, w!("STATIC"), w!(""), SS_CENTER | SS_NOPREFIX, EMPTY);

        let jobs = Arc::new(Jobs::default());
        for _ in 0..2 {
            let (jobs, target) = (jobs.clone(), hwnd.0 as isize);
            std::thread::spawn(move || make_thumbnails(&jobs, target));
        }
        LIB.set(Some(Library {
            hwnd,
            dpi,
            font: HFONT::default(),
            images: HIMAGELIST::default(),
            files: Vec::new(),
            shown: Vec::new(),
            search: String::new(),
            select_next: None,
            slots: Slots::new(1),
            requested: HashSet::new(),
            jobs,
        }));
        set_dpi(dpi);
        refresh();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(view));
        Ok(())
    }
}

/// Tells an open library that the captures folder may have changed. Safe to call any time.
pub fn changed() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

/// Fonts and thumbnails sized for the monitor the window is on.
fn set_dpi(dpi: i32) {
    unsafe {
        let font = CreateFontW(
            -12 * dpi / 96, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        let (tw, th) = thumbnail_size(dpi);
        let images = ImageList_Create(tw, th, ILC_COLOR32, 32, 32);
        if let Some(bmp) = thumbnail_bitmap(tw, th, None, None) {
            ImageList_Add(images, bmp, None);
            let _ = DeleteObject(bmp.into());
        }
        // About 64 MB of thumbnails, but always enough to fill a large screen.
        let limit = (64 * 1024 * 1024 / (tw * th * 4)).max(150) as usize;
        let old = with(|l| {
            l.dpi = dpi;
            l.slots = Slots::new(limit);
            l.requested.clear();
            (std::mem::replace(&mut l.font, font), std::mem::replace(&mut l.images, images))
        });
        for id in [SEARCH, LIST, STATUS, EMPTY].into_iter().chain(BUTTONS.map(|b| b.0)) {
            SendMessageW(item(id), WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        list(LVM_SETIMAGELIST, LVSIL_NORMAL as usize, images.0);
        let spacing = (tw + 24 * dpi / 96) as isize | ((th + 52 * dpi / 96) as isize) << 16;
        list(LVM_SETICONSPACING, 0, spacing);
        if let Some((font, images)) = old {
            let _ = DeleteObject(font.into());
            if images.0 != 0 {
                let _ = ImageList_Destroy(Some(images));
            }
        }
    }
    layout();
}

fn layout() {
    let Some((hwnd, dpi)) = with(|l| (l.hwnd, l.dpi)) else { return };
    let px = |v: i32| v * dpi / 96;
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let place = |id: i32, x: i32, y: i32, w: i32, h: i32| {
            let _ = MoveWindow(item(id), x, y, w.max(0), h.max(0), true);
        };
        place(SEARCH, px(12), px(11), px(240), px(26));
        let mut x = px(264);
        for (id, _, w) in BUTTONS {
            place(id, x, px(10), px(w), px(28));
            x += px(w + 6);
        }
        place(LIST, 0, px(48), r.right, r.bottom - px(48 + 28));
        place(STATUS, px(12), r.bottom - px(22), r.right - px(24), px(18));
        place(EMPTY, 0, px(48) + (r.bottom - px(76)) / 2 - px(20), r.right, px(40));
    }
}

fn scan(dir: &Path) -> Vec<Entry> {
    let mut files: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let extension = path.extension()?.to_str()?.to_lowercase();
            if !["png", "jpg", "jpeg", "mp4"].contains(&extension.as_str()) {
                return None;
            }
            let info = e.metadata().ok().filter(|m| m.is_file())?;
            let name = path.file_stem()?.to_string_lossy().into_owned();
            Some(Entry { name, modified: info.modified().ok()?, bytes: info.len(), path })
        })
        .collect();
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.path.cmp(&a.path)));
    files
}

pub fn newest(dir: &Path) -> Option<PathBuf> {
    scan(dir).into_iter().next().map(|e| e.path)
}

/// Rereads the folder and shows it, keeping the selection.
fn refresh() {
    let Ok(dir) = app::captures_dir() else { return };
    let files = scan(&dir);
    let unchanged = with(|l| l.files == files && l.select_next.is_none()).unwrap_or(true);
    if unchanged {
        update_status();
        return;
    }
    show(|l| l.files = files);
}

/// Applies a change to what is listed.
fn show(change: impl FnOnce(&mut Library)) {
    let mut keep: Vec<PathBuf> = selected().into_iter().map(|e| e.path).collect();
    let Some((count, select)) = with(|l| {
        change(l);
        l.shown = (0..l.files.len()).filter(|i| matches(&l.files[*i].name, &l.search)).collect();
        if let Some(path) = l.select_next.take() {
            keep = vec![path];
        }
        let select: Vec<usize> =
            (0..l.shown.len()).filter(|i| keep.contains(&l.files[l.shown[*i]].path)).collect();
        (l.shown.len(), select)
    }) else {
        return;
    };
    set_selected(None, false);
    list(LVM_SETITEMCOUNT, count, 0);
    list(LVM_ARRANGE, LVA_DEFAULT as usize, 0);
    for i in &select {
        set_selected(Some(*i), true);
    }
    if let [only] = select[..] {
        list(LVM_ENSUREVISIBLE, only, 0);
    }
    update_status();
}

/// Selects or deselects one item, or all of them.
fn set_selected(index: Option<usize>, on: bool) {
    let mut state = LVIS_SELECTED;
    if on && index.is_some() {
        state = LIST_VIEW_ITEM_STATE_FLAGS(state.0 | LVIS_FOCUSED.0);
    }
    let it = LVITEMW {
        stateMask: if on { state } else { LVIS_SELECTED },
        state: if on { state } else { LIST_VIEW_ITEM_STATE_FLAGS(0) },
        ..Default::default()
    };
    list(LVM_SETITEMSTATE, index.unwrap_or(usize::MAX), &raw const it as isize);
}

fn selected() -> Vec<Entry> {
    let mut found = Vec::new();
    let mut at = -1isize;
    loop {
        at = list(LVM_GETNEXTITEM, at as usize, LVNI_SELECTED as isize);
        if at < 0 {
            break;
        }
        found.push(at as usize);
    }
    with(|l| found.iter().filter_map(|i| l.shown.get(*i).map(|f| l.files[*f].clone())).collect())
        .unwrap_or_default()
}

fn update_status() {
    let chosen = selected();
    let Some((total, shown, searching)) =
        with(|l| (l.files.len(), l.shown.len(), !l.search.trim().is_empty()))
    else {
        return;
    };
    let count = |n: usize| if n == 1 { "1 capture".into() } else { format!("{n} captures") };
    let mut text = if searching { format!("{shown} of {}", count(total)) } else { count(total) };
    if !chosen.is_empty() {
        let bytes: u64 = chosen.iter().map(|e| e.bytes).sum();
        let size = if bytes < 1024 * 1024 {
            format!("{} KB", bytes.div_ceil(1024))
        } else {
            format!("{:.1} MB", bytes as f64 / 1048576.0)
        };
        text += &format!("     {} selected, {size}", chosen.len());
    }
    let empty = match (shown, searching) {
        (0, true) => "No captures match your search.".to_string(),
        (0, false) => app::how_to_capture(),
        _ => String::new(),
    };
    unsafe {
        let _ = SetWindowTextW(item(STATUS), &HSTRING::from(text));
        let _ = SetWindowTextW(item(EMPTY), &HSTRING::from(empty.as_str()));
        let _ = ShowWindow(item(EMPTY), if empty.is_empty() { SW_HIDE } else { SW_SHOW });
        let _ = ShowWindow(item(LIST), if empty.is_empty() { SW_SHOW } else { SW_HIDE });
        for (id, ..) in BUTTONS {
            let on = match id {
                RENAME | SHOW | EDIT => chosen.len() == 1,
                _ => !chosen.is_empty(),
            };
            let _ = EnableWindow(item(id), on);
        }
    }
}

/// Runs on worker threads until the window closes.
fn make_thumbnails(jobs: &Jobs, target: isize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    loop {
        let job = {
            let mut q = jobs.queue.lock().unwrap();
            loop {
                if q.stop {
                    return;
                }
                // Latest first: that is what is on screen now.
                match q.jobs.pop() {
                    Some(job) => break job,
                    None => q = jobs.ready.wait(q).unwrap(),
                }
            }
        };
        let image = images::thumbnail(&job.key.0, job.size).ok();
        let video = images::is_video(&job.key.0);
        let length = video.then(|| images::length(&job.key.0).map_or("Video".into(), |s| clock_text(s.round() as u64)));
        // A video without a picture still gets a card with its length.
        let image = image.or(video.then(|| images::Decoded { w: 1, h: 1, bgr: vec![0xf3; 4] }));
        let done = Box::into_raw(Box::new(Thumbnail { key: job.key, size: job.size, image, length }));
        unsafe {
            let hwnd = HWND(target as *mut _);
            if PostMessageW(Some(hwnd), WM_THUMBNAIL, WPARAM(0), LPARAM(done as isize)).is_err() {
                drop(Box::from_raw(done)); // the window has closed
            }
        }
    }
}

/// The place of an entry's thumbnail in the image list. Zero, a blank one, until it is ready.
fn thumbnail_index(l: &mut Library, index: usize) -> i32 {
    let Some(entry) = l.shown.get(index).map(|i| &l.files[*i]) else { return 0 };
    let key = entry.key();
    if let Some(slot) = l.slots.get(&key) {
        return slot as i32;
    }
    if l.requested.insert(key.clone()) {
        let (tw, th) = thumbnail_size(l.dpi);
        let mut q = l.jobs.queue.lock().unwrap();
        if q.jobs.len() >= 100 {
            // Scrolled past long ago. It is asked for again if it comes back into view.
            let dropped = q.jobs.remove(0);
            l.requested.remove(&dropped.key);
        }
        q.jobs.push(Job { key, size: (tw as u32 - 2, th as u32 - 2) });
        l.jobs.ready.notify_one();
    }
    0
}

fn thumbnail_ready(t: Thumbnail) {
    let Some(image) = t.image else { return }; // stays in `requested`, so it is not tried again
    let Some(Some((slot, images, dpi, index))) = with(|l| {
        let (tw, th) = thumbnail_size(l.dpi);
        if t.size != (tw as u32 - 2, th as u32 - 2) {
            return None; // made for another monitor's scaling
        }
        l.requested.remove(&t.key);
        let index = l.shown.iter().position(|i| l.files[*i].key() == t.key)?;
        Some((l.slots.insert(t.key), l.images, l.dpi, index))
    }) else {
        return;
    };
    let (tw, th) = thumbnail_size(dpi);
    unsafe {
        let Some(bmp) = thumbnail_bitmap(tw, th, Some(&image), t.length.as_deref().map(|l| (l, dpi))) else { return };
        if (slot as i32) < ImageList_GetImageCount(images) {
            let _ = ImageList_Replace(images, slot as i32, bmp, None);
        } else {
            ImageList_Add(images, bmp, None);
        }
        let _ = DeleteObject(bmp.into());
    }
    list(LVM_REDRAWITEMS, index, index as isize);
}

/// The image centred on a white card with a thin outline around it, or an empty card. A video
/// also shows its length, for the given scaling.
fn thumbnail_bitmap(
    tw: i32, th: i32, image: Option<&images::Decoded>, length: Option<(&str, i32)>,
) -> Option<HBITMAP> {
    let image = image.filter(|i| i.w > 1 || i.h > 1);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: tw,
            biHeight: -th,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let (w, h) = image.map_or((tw - 2, th - 2), |i| (i.w as i32, i.h as i32));
    let (left, top) = ((tw - w) / 2, (th - h) / 2);
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (tw * th) as usize);
        for y in 0..th {
            for x in 0..tw {
                let (ix, iy) = (x - left, y - top);
                let inside = ix >= 0 && iy >= 0 && ix < w && iy < h;
                let color = if inside {
                    image.map_or(0x00f3_f3f3, |i| {
                        let at = (iy as usize * i.w as usize + ix as usize) * 4;
                        u32::from_le_bytes(i.bgr[at..at + 4].try_into().unwrap())
                    })
                } else if ix >= -1 && iy >= -1 && ix <= w && iy <= h {
                    0x00d0_d0d0
                } else {
                    0x00ff_ffff
                };
                px[(y * tw + x) as usize] = color | 0xff00_0000;
            }
        }
        if let Some((text, dpi)) = length {
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bmp.into());
            let text = format!("\u{25b6} {text}");
            let (right, bottom) = (left + w - 4, top + h - 4);
            let (bw, bh) = (text_width(&text, dpi), 22 * dpi / 96);
            let r = pixels::Rect { left: right - bw, top: bottom - bh, right, bottom };
            draw_text(dc, r, dpi, &text, Some(COLORREF(0x0020_2020)));
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = GdiFlush();
            px.iter_mut().for_each(|p| *p |= 0xff00_0000); // GDI clears it
        }
        Some(bmp)
    }
}

fn warn(text: &str) {
    unsafe {
        MessageBoxW(window(), &HSTRING::from(text), w!("Snapich"), MB_ICONWARNING);
    }
}

fn command(id: i32) {
    let chosen = selected();
    let Some(first) = chosen.first() else { return };
    match id {
        OPEN => chosen.iter().take(10).for_each(|e| app::open_path(&e.path)),
        EDIT if chosen.len() == 1 => video_editor::open_any(&first.path),
        EDIT => command(OPEN),
        COPY => copy(&chosen),
        RENAME if chosen.len() == 1 => {
            let index = list(LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
            unsafe {
                let _ = SetFocus(Some(item(LIST))); // renaming needs it
            }
            list(LVM_EDITLABELW, index as usize, 0);
        }
        DELETE => delete(&chosen),
        SHOW => unsafe {
            let pidl = ILCreateFromPathW(&HSTRING::from(first.path.as_path()));
            if pidl.is_null() {
                return warn("That capture is no longer there.");
            }
            let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
            ILFree(Some(pidl));
        },
        _ => {}
    }
}

/// Copies the files, for pasting into folders and mail, and for a single one also its picture.
fn copy(chosen: &[Entry]) {
    let Some(hwnd) = window() else { return };
    let paths: Vec<String> = chosen.iter().map(|e| e.path.display().to_string()).collect();
    let files = file_drop(&paths);
    let mut blocks = Vec::new();
    let one = chosen.first().filter(|e| chosen.len() == 1 && !e.is_video());
    if let Some(one) = one {
        match images::decode(&one.path, None) {
            Ok(i) => {
                let all = pixels::Rect { left: 0, top: 0, right: i.w as i32, bottom: i.h as i32 };
                let rgb = pixels::crop_rgb(&i.bgr, i.w as i32, all);
                blocks.push((output::CF_DIB, pixels::dib_from_rgb(&rgb, i.w as i32, i.h as i32)));
            }
            Err(e) => return warn(&format!("Could not read that capture: {}", e.message())),
        }
    }
    blocks.push((output::CF_HDROP, files));
    if let Err(e) = output::copy(hwnd, &blocks) {
        warn(&format!("Could not copy to the clipboard: {e}"));
    }
}

/// Moves files to the Recycle Bin. Windows asks first where there is none, as on network drives.
fn delete(chosen: &[Entry]) {
    if chosen.len() > 1 {
        let text = HSTRING::from(format!("Move {} captures to the Recycle Bin?", chosen.len()));
        let answer = unsafe { MessageBoxW(window(), &text, w!("Snapich"), MB_OKCANCEL | MB_ICONQUESTION) };
        if answer != IDOK {
            return;
        }
    }
    if !chosen.iter().all(|e| video_editor::release(&e.path)) {
        return;
    }
    let at = list(LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize).max(0) as usize;
    let mut from: Vec<u16> = Vec::new();
    for e in chosen {
        // An edited image takes its original and layers along, and gets them back when restored.
        for path in [Some(e.path.clone()), editor::project_of(&e.path)].into_iter().flatten() {
            from.extend(path.as_os_str().encode_wide().chain([0]));
        }
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: window().unwrap_or_default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    unsafe {
        SHFileOperationW(&mut op); // reports its own errors
    }
    refresh();
    // Move on to the neighbour, so several can be deleted one after another.
    let count = with(|l| l.shown.len()).unwrap_or(0);
    if selected().is_empty() && count > 0 {
        set_selected(Some(at.min(count - 1)), true);
    }
    update_status();
}

fn rename(index: usize, typed: &str) {
    let Some(Some(entry)) = with(|l| l.shown.get(index).map(|i| l.files[*i].clone())) else { return };
    let name = match check_name(typed) {
        Ok(name) => name,
        Err(e) => return warn(&e),
    };
    if name == entry.name || !video_editor::release(&entry.path) {
        return;
    }
    let extension = entry.path.extension().unwrap_or_default().to_string_lossy();
    let new = entry.path.with_file_name(format!("{name}.{extension}"));
    // Without a flag to replace, this fails if the name is taken.
    let moved = unsafe {
        MoveFileExW(&HSTRING::from(entry.path.as_path()), &HSTRING::from(new.as_path()), MOVE_FILE_FLAGS(0))
    };
    match moved {
        Ok(()) => {
            editor::renamed(&entry.path, &new);
            with(|l| l.select_next = Some(new));
            changed();
        }
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
            warn("Another capture already has that name.")
        }
        Err(e) => warn(&format!("Could not rename it: {}", e.message())),
    }
}

fn context_menu(hwnd: HWND) {
    let chosen = selected();
    if chosen.is_empty() {
        return;
    }
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let video = chosen[0].is_video();
        for (id, text) in [
            (EDIT, if video { w!("Edit") } else { w!("Edit\tEnter") }),
            (OPEN, if video { w!("Open in another app\tEnter") } else { w!("Open in another app") }),
            (COPY, w!("Copy\tCtrl+C")),
            (RENAME, w!("Rename\tF2")),
            (SHOW, w!("Show in folder")),
            (DELETE, w!("Delete\tDel")),
        ] {
            let off = chosen.len() > 1 && matches!(id, RENAME | SHOW | EDIT);
            let _ = AppendMenuW(menu, if off { MF_GRAYED } else { MF_STRING }, id as usize, text);
        }
        let p = desktop::cursor();
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.0, p.1, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

/// Keyboard shortcuts. True if the message has been dealt with.
pub fn handles(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || window().is_none() {
        return false;
    }
    let (in_list, in_search) = (msg.hwnd == item(LIST), msg.hwnd == item(SEARCH));
    if !in_list && !in_search {
        return false; // another window, or the box for typing a new name
    }
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let focus = |id| unsafe { _ = SetFocus(Some(item(id))) };
    match VIRTUAL_KEY(msg.wParam.0 as u16) {
        VK_F5 => refresh(),
        VK_F if ctrl => {
            focus(SEARCH);
            unsafe { SendMessageW(item(SEARCH), EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
        }
        VK_TAB => focus(if in_list { SEARCH } else { LIST }),
        VK_RETURN | VK_DOWN if in_search => {
            focus(LIST);
            if selected().is_empty() {
                set_selected(Some(0), true);
            }
        }
        VK_ESCAPE if in_search => unsafe {
            let _ = SetWindowTextW(item(SEARCH), w!(""));
        },
        VK_C if ctrl && in_list => command(COPY),
        VK_A if ctrl && in_list => set_selected(None, true),
        VK_DELETE if in_list => command(DELETE),
        VK_F2 if in_list => command(RENAME),
        _ => return false,
    }
    true
}

fn notify(lp: LPARAM) -> LRESULT {
    let header = unsafe { &*(lp.0 as *const NMHDR) };
    if header.idFrom != LIST as usize {
        return LRESULT(0);
    }
    match header.code {
        LVN_GETDISPINFOW => {
            let it = unsafe { &mut (*(lp.0 as *mut NMLVDISPINFOW)).item };
            with(|l| {
                let index = it.iItem as usize;
                if it.mask.contains(LVIF_IMAGE) {
                    it.iImage = thumbnail_index(l, index);
                }
                if it.mask.contains(LVIF_TEXT) && it.cchTextMax > 0 {
                    let name = l.shown.get(index).map_or("", |i| &l.files[*i].name);
                    let max = it.cchTextMax as usize - 1;
                    let text: Vec<u16> = name.encode_utf16().take(max).chain([0]).collect();
                    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), it.pszText.0, text.len()) };
                }
            });
        }
        LVN_ITEMCHANGED | LVN_ODSTATECHANGED => update_status(),
        // Videos are more often watched than cut.
        LVN_ITEMACTIVATE => command(if selected().first().is_some_and(|e| e.is_video()) { OPEN } else { EDIT }),
        LVN_ENDLABELEDITW => {
            let it = unsafe { &(*(lp.0 as *const NMLVDISPINFOW)).item };
            if !it.pszText.is_null() {
                let typed = String::from_utf16_lossy(unsafe { it.pszText.as_wide() });
                rename(it.iItem as usize, &typed);
            }
        }
        _ => {}
    }
    LRESULT(0)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => layout(),
        WM_GETMINMAXINFO => {
            let dpi = with(|l| l.dpi).unwrap_or(96);
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 816 * dpi / 96, y: 360 * dpi / 96 };
        }
        WM_DPICHANGED => {
            let r = unsafe { *(lp.0 as *const RECT) };
            set_dpi((wp.0 & 0xffff) as i32);
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            }
        }
        WM_ACTIVATE => {
            if wp.0 & 0xffff != 0 {
                changed(); // files may have come or gone while we were in the background
            }
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        WM_SETFOCUS => unsafe { _ = SetFocus(Some(item(LIST))) },
        WM_REFRESH => refresh(),
        WM_THUMBNAIL => thumbnail_ready(*unsafe { Box::from_raw(lp.0 as *mut Thumbnail) }),
        WM_NOTIFY => return notify(lp),
        WM_CONTEXTMENU if HWND(wp.0 as *mut _) == item(LIST) => context_menu(hwnd),
        WM_CTLCOLORSTATIC => return LRESULT(unsafe { GetSysColorBrush(COLOR_WINDOW) }.0 as isize),
        WM_COMMAND => {
            let (id, code) = ((wp.0 & 0xffff) as i32, (wp.0 >> 16) as u32);
            if id == SEARCH {
                if code == EN_CHANGE {
                    let mut buf = [0u16; 256];
                    let len = unsafe { GetWindowTextW(item(SEARCH), &mut buf) } as usize;
                    show(|l| l.search = String::from_utf16_lossy(&buf[..len]));
                }
            } else if code == 0 {
                if lp.0 != 0 {
                    // Pressed a button: give the keyboard back to the list.
                    unsafe { _ = SetFocus(Some(item(LIST))) };
                }
                command(id);
            }
        }
        WM_DESTROY => {
            if let Some(l) = LIB.take() {
                l.jobs.queue.lock().unwrap().stop = true;
                l.jobs.ready.notify_all();
                unsafe {
                    let _ = DeleteObject(l.font.into()); // the list destroys its own image list
                }
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
