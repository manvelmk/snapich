//! The video editor: cuts a video into pieces, whose ends can be moved, and saves those that are
//! kept as a new video. The original always stays as it is.

use crate::capture::Bitmap;
use crate::cuts::{handle_at, handle_size, time_text, Cuts, Edge, Next, SECOND};
use crate::paint::mix;
use crate::player::Player;
use crate::pixels::Rect;
use crate::trim::{self, Progress, Small, Still, Stills};
use crate::{app, desktop, images, library, library_model, output};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::thread::JoinHandle;
use windows::core::{w, Error, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_PLAYER: u32 = WM_APP + 1;
const WM_PICTURE: u32 = WM_APP + 2;
const WM_DONE: u32 = WM_APP + 3;
const WM_STILL: u32 = WM_APP + 4;
const TICK: usize = 1;

// Sizes at 100% scaling.
const ICON: i32 = 12;
const TOP: i32 = 44;
const EDGE: i32 = 14;
const STRIP: i32 = 56;
/// Everything below the video: times, the knob of the red line and the timeline.
const BOTTOM: i32 = EDGE + STRIP + 18 + 28;
const HANDLE: i32 = 10;

const RED: u32 = 0xe53935;
const BLUE: u32 = 0x1e88e5;
const YELLOW: u32 = 0xffb300;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Play,
    Cut,
    Remove,
    StartHere,
    EndHere,
    Undo,
    Redo,
    Save,
}

struct Button {
    action: Action,
    at: Rect,
    text: String,
    on: bool,
    enabled: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Playhead,
    /// One end of a piece, and how far from it the mouse took hold.
    Edge(usize, Edge, i32),
}

struct Saving {
    progress: Arc<Progress>,
    thread: JoinHandle<()>,
    cuts: Cuts,
    then_close: bool,
}

struct Editor {
    hwnd: HWND,
    /// Where the video plays. Hidden while it is paused, when a still picture takes its place.
    screen: HWND,
    moving: bool,
    stills: Option<Stills>,
    still: Option<Bitmap>,
    /// The time of the still picture that was asked for last.
    asked: i64,
    dpi: i32,
    font: HFONT,
    path: PathBuf,
    /// The time from one picture to the next.
    step: i64,
    /// The width and height of the video, once known.
    size: Option<(i32, i32)>,
    player: Option<Player>,
    playing: bool,
    /// The time of the red line.
    at: i64,
    cuts: Cuts,
    saved: Cuts,
    undo: Vec<Cuts>,
    redo: Vec<Cuts>,
    selected: Option<usize>,
    /// The part of the video that the timeline shows: its start and length.
    view: (i64, i64),
    strip: Vec<(i64, Bitmap)>,
    drag: Option<Drag>,
    before: Option<Cuts>,
    hover: Option<Action>,
    saving: Option<Saving>,
    note: String,
}

thread_local! {
    static ED: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Editor) -> T) -> Option<T> {
    // Not while it is in use further up, which happens when Windows calls back.
    ED.with(|e| e.try_borrow_mut().ok().and_then(|mut e| e.as_mut().map(f)))
}

fn window() -> Option<HWND> {
    ED.with(|e| e.try_borrow().ok().and_then(|e| e.as_ref().map(|e| e.hwnd)))
}

fn repaint() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn ask(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(window(), &HSTRING::from(text), w!("Snapich"), style) }
}

/// Opens a video.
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
        ask(&format!("Could not open that video: {}", e.message()), MB_ICONWARNING);
    }
}

fn create(path: &Path) -> Result<()> {
    let seconds = images::length(path).filter(|s| *s >= 0.1);
    let length = (seconds.ok_or_else(|| Error::new(E_FAIL, "it is not a complete MP4 file"))? * SECOND as f64) as i64;
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("SnapichVideoEditor"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time
        let at = desktop::cursor();
        let (dpi, room) = (desktop::dpi_at(at), desktop::work_area_at(at));
        let px = |v: i32| v * dpi / 96;
        let (w, h) = (px(1080).min(room.width()), px(760).min(room.height()));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("Snapich video editor"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            room.left + (room.width() - w) / 2,
            room.top + (room.height() - h) / 2,
            w, h, None, None, Some(instance), None,
        )?;
        // Clicks on this kind of window go to the window behind it, which is ours.
        let screen = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_CHILD, 0, 0, 16, 16, Some(hwnd), None, Some(instance), None,
        )?;
        let cuts = Cuts::new(length);
        ED.set(Some(Editor {
            hwnd,
            screen,
            moving: false,
            stills: None,
            still: None,
            asked: 0,
            dpi,
            font: HFONT::default(),
            path: path.into(),
            step: SECOND / 30,
            size: None,
            player: None,
            playing: false,
            at: 0,
            saved: cuts.clone(),
            cuts,
            undo: Vec::new(),
            redo: Vec::new(),
            selected: None,
            view: (0, length),
            strip: Vec::new(),
            drag: None,
            before: None,
            hover: None,
            saving: None,
            note: String::new(),
        }));
        set_dpi(dpi);
        update();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        // Without a player, cutting still works.
        match Player::open(path, screen, hwnd, WM_PLAYER) {
            Ok(p) => _ = with(|e| e.player = Some(p)),
            Err(e) => no_player(&e.message()),
        }
        let (target, path) = (hwnd.0 as isize, path.to_path_buf());
        let stills = Stills::new(path.clone(), move |still| {
            let data = Box::into_raw(Box::new(still));
            if PostMessageW(Some(HWND(target as *mut _)), WM_STILL, WPARAM(0), LPARAM(data as isize)).is_err() {
                drop(Box::from_raw(data)); // the window is gone
            }
        });
        with(|e| {
            e.stills = Some(stills);
            e.show_still();
        });
        let room = (240 * dpi / 96, STRIP * dpi / 96);
        std::thread::spawn(move || {
            let show = |fps: u32, time: i64, picture: Small| {
                let data = Box::into_raw(Box::new((time, picture)));
                let sent = PostMessageW(Some(HWND(target as *mut _)), WM_PICTURE, WPARAM(fps as usize), LPARAM(data as isize));
                if sent.is_err() {
                    drop(Box::from_raw(data)); // the window is gone
                }
                sent.is_ok()
            };
            let _ = trim::strip(&path, length, 24, room, show); // only extra
        });
        Ok(())
    }
}

/// Closes the editor if it shows this video, which can't be renamed or deleted while it is open.
/// False if it stays open.
pub fn release(path: &Path) -> bool {
    with(|e| e.path == path) != Some(true) || close()
}

fn no_player(why: &str) {
    with(|e| {
        e.player = None;
        e.playing = false;
        e.note = format!("Windows can't play this video here. {why}").trim().into();
    });
    repaint();
}

/// Closes the editor, after asking about cuts that are not saved. False if it stays open.
pub fn close() -> bool {
    pause();
    let Some((hwnd, changed, saving, name)) = with(|e| {
        let changed = e.cuts != e.saved && !e.cuts.is_whole();
        (e.hwnd, changed, e.saving.is_some(), e.path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
    }) else {
        return true;
    };
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        if saving {
            if ask("The video is still being saved. Stop saving it?", MB_YESNO | MB_ICONQUESTION) != IDYES {
                return false;
            }
        } else if changed {
            match ask(&format!("Save the pieces of {name} as a new video?"), MB_YESNOCANCEL | MB_ICONQUESTION) {
                IDYES => {
                    save();
                    with(|e| e.saving.iter_mut().for_each(|s| s.then_close = true));
                    return false; // closes when it is done
                }
                IDNO => {}
                _ => return false,
            }
        }
        stop();
        let _ = DestroyWindow(hwnd);
    }
    true
}

/// Stops saving, because the program or the window goes away. The original is still there.
pub fn stop() {
    if let Some(Some(s)) = with(|e| e.saving.take()) {
        s.progress.cancel.store(true, Relaxed);
        let _ = s.thread.join();
    }
}

fn save() {
    let Some(Some((path, cuts, hwnd))) = with(|e| {
        let busy = e.saving.is_some() || e.cuts.is_whole();
        (!busy).then(|| (e.path.clone(), e.cuts.clone(), e.hwnd))
    }) else {
        return;
    };
    let progress = Arc::new(Progress::default());
    let (theirs, pieces, target) = (progress.clone(), cuts.joined(), hwnd.0 as isize);
    let thread = std::thread::spawn(move || {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = library_model::check_name(&format!("{name} edited")).unwrap_or("Snapich edited".into());
        let result = trim::save(&path, &name, &pieces, &theirs).map_err(|e| e.message().to_string());
        let data = Box::into_raw(Box::new(result));
        unsafe {
            if PostMessageW(Some(HWND(target as *mut _)), WM_DONE, WPARAM(0), LPARAM(data as isize)).is_err() {
                drop(Box::from_raw(data));
            }
        }
    });
    with(|e| {
        e.saving = Some(Saving { progress, thread, cuts, then_close: false });
        e.note.clear();
    });
    tick_on();
    repaint();
}

fn saved(result: std::result::Result<Option<PathBuf>, String>) {
    let Some(Some(s)) = with(|e| e.saving.take()) else { return };
    let _ = s.thread.join();
    let hwnd = window().unwrap_or_default();
    match result {
        Ok(Some(path)) => {
            let file = library_model::file_drop(&[path.display().to_string()]);
            let copied = output::copy(hwnd, &[(output::CF_HDROP, file)]).is_ok();
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            with(|e| {
                e.saved = s.cuts;
                e.note = format!("Saved{} as {name}", if copied { " and copied" } else { "" });
            });
            library::changed();
            if s.then_close {
                close();
            }
        }
        Ok(None) => _ = with(|e| e.note = "Saving was stopped.".into()),
        Err(e) => _ = ask(&format!("Could not save the video: {e}"), MB_ICONWARNING),
    }
    repaint();
}

// ---- Playing ----

fn tick_on() {
    if let Some(hwnd) = window() {
        unsafe {
            SetTimer(Some(hwnd), TICK, 15, None);
        }
    }
}

fn play() {
    with(|e| {
        let Some(p) = &mut e.player else { return };
        let from = match e.cuts.next(e.at) {
            Next::Play => e.at,
            Next::Jump(t) => t,
            Next::End => e.cuts.pieces[0].0,
        };
        e.at = from;
        // Going on from where it was paused needs no jump.
        if (p.time() - from).abs() > e.step {
            p.seek(from);
        }
        p.play();
        e.playing = true;
        e.note.clear();
    });
    tick_on();
    repaint();
}

fn pause() {
    with(|e| {
        if let Some(p) = e.player.as_mut().filter(|_| e.playing) {
            p.pause();
            e.show_still();
        }
        e.playing = false;
    });
    repaint();
}

/// Follows the video while it plays and leaves out what was removed.
fn tick() {
    let busy = with(|e| {
        let saving = e.saving.is_some();
        let Some(p) = e.player.as_mut().filter(|_| e.playing) else { return saving };
        if !p.go_on() {
            let t = p.time();
            match e.cuts.next(t) {
                Next::Play => {
                    // The first pictures after a jump can still be old ones.
                    if !e.moving && t > e.at + 2 * e.step {
                        e.moving = true;
                        unsafe { _ = ShowWindow(e.screen, SW_SHOWNA) };
                    }
                    if e.moving {
                        e.at = t;
                    }
                }
                Next::Jump(to) => {
                    e.at = to;
                    p.seek(to);
                }
                Next::End => {
                    p.pause();
                    e.playing = false;
                    e.at = e.cuts.pieces.last().unwrap().1;
                    e.show_still();
                }
            }
            e.show_line();
        }
        e.playing || saving
    });
    if busy == Some(false) {
        if let Some(hwnd) = window() {
            unsafe {
                let _ = KillTimer(Some(hwnd), TICK);
            }
        }
    }
    repaint();
}

fn got_still(still: Result<Still>) {
    let first = with(|e| match still {
        Ok(Still { time, size, picture: (pixels, w, h) }) => {
            let Ok(mut b) = Bitmap::new(w, h) else { return false };
            b.pixels_mut().copy_from_slice(&pixels);
            e.still = Some(b);
            if e.moving && !e.playing && time == e.asked {
                e.moving = false;
                unsafe { _ = ShowWindow(e.screen, SW_HIDE) };
            }
            // The player goes there too, unseen, so that playing starts without a wait.
            if let Some(p) = e.player.as_mut().filter(|p| !e.playing && time == e.asked && (p.time() - time).abs() > e.step) {
                p.seek(time);
            }
            e.size.replace(size).is_none()
        }
        Err(why) => {
            if e.note.is_empty() {
                e.note = format!("Windows can't show the pictures of this video. {}", why.message()).trim().into();
            }
            false
        }
    });
    if first == Some(true) {
        place_screen();
    }
    repaint();
}

fn player_event(event: MF_MEDIA_ENGINE_EVENT) {
    match event {
        MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => {
            with(|e| {
                let (mut w, mut h) = (0, 0);
                let p = e.player.as_mut()?;
                p.size(&mut w, &mut h);
                e.size = Some((w, h)).filter(|s| s.0 > 0 && s.1 > 0);
                Some(())
            });
            place_screen();
        }
        MF_MEDIA_ENGINE_EVENT_ENDED => {
            with(|e| {
                if e.playing {
                    e.player.iter_mut().for_each(|p| p.pause());
                    e.at = e.cuts.pieces.last().unwrap().1;
                    e.playing = false;
                    e.show_still();
                }
            });
            repaint();
        }
        MF_MEDIA_ENGINE_EVENT_ERROR => no_player(""),
        _ => {}
    }
}

/// Puts the video in the middle of its room, in its own shape.
fn place_screen() {
    let Some((screen, r)) = with(|e| (e.screen, e.size.map(|s| e.fitted(s)))) else { return };
    unsafe {
        if let Some(r) = r {
            let _ = MoveWindow(screen, r.left, r.top, r.width(), r.height(), true);
            with(|e| {
                e.player.iter().for_each(|p| p.resized());
                if !e.playing {
                    e.show_still(); // in the new size
                }
            });
        }
    }
}

// ---- Changes ----

/// Changes the cuts so that it can be undone. `f` returns what to select, or None if nothing changed.
fn change(f: impl FnOnce(&mut Cuts, i64) -> Option<Option<usize>>) {
    with(|e| {
        let before = e.cuts.clone();
        if let Some(selected) = f(&mut e.cuts, e.at) {
            e.remember(before);
            e.selected = selected;
        }
    });
    repaint();
}

fn act(action: Action) {
    match action {
        Action::Play if with(|e| e.playing) == Some(true) => pause(),
        Action::Play => play(),
        // Selects the first part, so that two cuts and Delete take out what is between them.
        Action::Cut => change(|c, at| c.cut(at).map(Some)),
        Action::Remove => {
            let selected = with(|e| e.selected).flatten();
            change(|c, _| c.remove(selected?).then_some(None));
        }
        Action::StartHere | Action::EndHere => {
            let edge = if action == Action::StartHere { Edge::Start } else { Edge::End };
            change(|c, at| {
                let i = c.piece_for(edge, at)?;
                let before = c.pieces[i];
                c.move_edge(i, edge, at);
                (c.pieces[i] != before).then_some(Some(i))
            });
        }
        Action::Undo | Action::Redo => {
            with(|e| {
                let (from, to) = if action == Action::Undo { (&mut e.undo, &mut e.redo) } else { (&mut e.redo, &mut e.undo) };
                if let Some(cuts) = from.pop() {
                    to.push(std::mem::replace(&mut e.cuts, cuts));
                    e.selected = None;
                }
            });
            repaint();
        }
        Action::Save if with(|e| e.saving.as_ref().map(|s| s.progress.cancel.store(true, Relaxed))).flatten().is_some() => {}
        Action::Save => save(),
    }
}

/// Moves the red line and shows the picture there.
fn go_to(t: i64) {
    with(|e| e.go_to(t));
    repaint();
}

impl Editor {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    fn client(&self) -> (i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        (r.right, r.bottom)
    }

    /// The room for the video.
    fn room(&self) -> Rect {
        let (w, h) = self.client();
        let top = self.px(TOP);
        Rect { left: 0, top, right: w, bottom: (h - self.px(BOTTOM)).max(top + 1) }
    }

    fn fitted(&self, (w, h): (i32, i32)) -> Rect {
        let r = self.room();
        let scale = (r.width() as f64 / w as f64).min(r.height() as f64 / h as f64);
        let (w, h) = (((w as f64 * scale) as i32).max(1), ((h as f64 * scale) as i32).max(1));
        let (left, top) = (r.left + (r.width() - w) / 2, r.top + (r.height() - h) / 2);
        Rect { left, top, right: left + w, bottom: top + h }
    }

    fn timeline(&self) -> Rect {
        let (w, h) = self.client();
        let edge = self.px(EDGE);
        Rect { left: edge, top: h - edge - self.px(STRIP), right: (w - edge).max(edge + 1), bottom: h - edge }
    }

    fn x_of(&self, t: i64) -> i32 {
        let r = self.timeline();
        r.left + ((t - self.view.0) as f64 / self.view.1 as f64 * r.width() as f64).round() as i32
    }

    fn time_at(&self, x: i32) -> i64 {
        let r = self.timeline();
        let t = self.view.0 + ((x - r.left) as f64 / r.width() as f64 * self.view.1 as f64) as i64;
        t.clamp(0, self.cuts.length)
    }

    fn places(&self) -> Vec<(i32, i32)> {
        self.cuts.pieces.iter().map(|p| (self.x_of(p.0), self.x_of(p.1))).collect()
    }

    fn remember(&mut self, before: Cuts) {
        self.undo.push(before);
        self.redo.clear();
        self.note.clear();
    }

    fn go_to(&mut self, t: i64) {
        self.at = t.clamp(0, self.cuts.length);
        self.show_still();
    }

    /// Asks for the picture at the red line.
    fn show_still(&mut self) {
        // There is none at the very end.
        self.asked = self.at.min(self.cuts.length - self.step).max(0);
        let r = self.room();
        self.stills.iter().for_each(|s| s.show(self.asked, (r.width(), r.height())));
    }

    /// Moves the visible part of the timeline if the red line has left it.
    fn show_line(&mut self) {
        let (from, length) = self.view;
        if self.at < from || self.at > from + length {
            self.view.0 = (self.at - length / 10).clamp(0, self.cuts.length - length);
        }
    }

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

    fn buttons(&self) -> Vec<Button> {
        use Action::*;
        let whole = self.cuts.is_whole();
        let save = match &self.saving {
            Some(s) => format!("Stop saving ({}%)", s.progress.percent.load(Relaxed)),
            None => "Save as new video".into(),
        };
        let can_remove = self.selected.is_some() && self.cuts.pieces.len() > 1;
        let items = [
            // The text, a wider one that it can change to, whether a group begins, and the states.
            (Play, if self.playing { "Pause" } else { "Play" }, "Pause", false, false, self.player.is_some()),
            (Cut, "Cut here", "", true, false, self.cuts.clone().cut(self.at).is_some()),
            (Remove, "Remove piece", "", false, false, can_remove),
            (StartHere, "Start here", "", true, false, true),
            (EndHere, "End here", "", false, false, true),
            (Undo, "Undo", "", true, false, !self.undo.is_empty()),
            (Redo, "Redo", "", false, false, !self.redo.is_empty()),
            (Save, &save, "", true, !whole, self.saving.is_some() || !whole),
        ];
        let mut x = self.px(5);
        let mut buttons = Vec::new();
        for (action, text, widest, group, on, enabled) in items {
            x += if group { self.px(12) } else { self.px(3) };
            let icon = if action == Play { self.px(ICON + 6) } else { 0 };
            let w = self.text_width(text).max(self.text_width(widest)) + icon + self.px(18);
            let left = if action == Save { (self.client().0 - self.px(EDGE) - w).max(x) } else { x };
            let at = Rect { left, top: self.px(8), right: left + w, bottom: self.px(36) };
            x = at.right;
            buttons.push(Button { action, at, text: text.into(), on, enabled });
        }
        buttons
    }

    fn write(&self, dc: HDC, r: Rect, text: &str, color: u32, align: DRAW_TEXT_FORMAT) {
        if text.is_empty() {
            return; // an empty list has no valid address to give to Windows
        }
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut r = to_win(r);
        unsafe {
            SelectObject(dc, self.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, swap(color));
            DrawTextW(dc, &mut text, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
    }

    fn hint(&self) -> &str {
        if !self.note.is_empty() {
            &self.note
        } else if self.cuts.is_whole() && self.cuts.pieces.len() == 1 {
            "Drag the ends to trim. Press S to cut at the red line, and Delete to remove a piece."
        } else if self.cuts.is_whole() {
            "Click a piece and press Delete to remove it, or drag its ends."
        } else {
            ""
        }
    }

    fn paint(&self, dc: HDC) -> Result<()> {
        let (w, h) = self.client();
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let mut back = Bitmap::new(w, h)?;
        fill(back.dc, Rect { left: 0, top: 0, right: w, bottom: h }, 0xf7f7f7);
        let room = self.room();
        fill(back.dc, room, 0x202020);
        if let (Some(p), Some(size)) = (&self.still, self.size) {
            let r = self.fitted(size);
            unsafe {
                SetStretchBltMode(back.dc, HALFTONE);
                let _ = StretchBlt(back.dc, r.left, r.top, r.width(), r.height(), Some(p.dc), 0, 0, p.w, p.h, SRCCOPY);
            }
        }

        for b in self.buttons() {
            let color = match (b.on && b.enabled, b.enabled && self.hover == Some(b.action)) {
                (true, _) => 0xc4e0ff,
                (_, true) => 0xe4e4e4,
                _ => 0xeeeeee,
            };
            fill(back.dc, b.at, color);
            let color = if b.enabled { 0x202020 } else { 0xb0b0b0 };
            let mut at = b.at;
            if b.action == Action::Play {
                let size = self.px(ICON);
                let place = (at.left + self.px(9), at.top + (at.height() - size) / 2);
                icon(&mut back, place, size, self.playing, color);
                at.left += self.px(9 + 6) + size;
                self.write(back.dc, at, &b.text, color, DT_LEFT);
            } else {
                self.write(back.dc, at, &b.text, color, DT_CENTER);
            }
        }

        let strip = self.timeline();
        let (left, right) = (format!("{} / {}", time_text(self.at), time_text(self.cuts.length)), format!("Result: {}", time_text(self.cuts.kept())));
        let row = Rect { left: strip.left, top: room.bottom + self.px(4), right: strip.right, bottom: room.bottom + self.px(26) };
        self.write(back.dc, row, &left, 0x202020, DT_LEFT);
        self.write(back.dc, row, &right, 0x202020, DT_RIGHT);
        let side = self.text_width(&left).max(self.text_width(&right)) + self.px(16);
        self.write(back.dc, Rect { left: row.left + side, right: row.right - side, ..row }, self.hint(), 0x606060, DT_CENTER);

        self.paint_strip(&back, strip);
        unsafe {
            let _ = BitBlt(dc, 0, 0, w, h, Some(back.dc), 0, 0, SRCCOPY);
        }
        Ok(())
    }

    fn paint_strip(&self, back: &Bitmap, strip: Rect) {
        let dc = back.dc;
        fill(dc, strip, 0x909090);
        unsafe {
            let saved = SaveDC(dc);
            IntersectClipRect(dc, strip.left, strip.top, strip.right, strip.bottom);
            if let Some((_, first)) = self.strip.first() {
                let mut x = strip.left;
                while x < strip.right {
                    let middle = self.time_at(x + first.w / 2);
                    if let Some((_, p)) = self.strip.iter().min_by_key(|p| (p.0 - middle).abs()) {
                        let _ = BitBlt(dc, x, strip.top + (strip.height() - p.h) / 2, p.w, p.h, Some(p.dc), 0, 0, SRCCOPY);
                    }
                    x += first.w + 1;
                }
            }
            let places = self.places();
            // What is removed gets dark.
            let mut from = strip.left;
            for (left, right) in places.iter().copied().chain([(strip.right, strip.right)]) {
                darken(back, Rect { left: from, right: left, ..strip }.intersect(&strip));
                from = right;
            }
            for (i, &(left, right)) in places.iter().enumerate() {
                let color = if self.selected == Some(i) { YELLOW } else { BLUE };
                let (line, grip) = (self.px(3), handle_size(left, right, self.px(HANDLE)));
                fill(dc, Rect { left, right, top: strip.top, bottom: strip.top + line }, color);
                fill(dc, Rect { left, right, top: strip.bottom - line, bottom: strip.bottom }, color);
                for x in [left, right - grip] {
                    fill(dc, Rect { left: x, right: x + grip, ..strip }, color);
                    let (middle, half) = ((strip.top + strip.bottom) / 2, self.px(8));
                    let mark = Rect { left: x + grip / 2 - 1, right: x + grip / 2 + 1, top: middle - half, bottom: middle + half };
                    if grip > self.px(6) {
                        fill(dc, mark, 0xffffff);
                    }
                }
                if i > 0 && places[i - 1].1 == left {
                    fill(dc, Rect { left: left - 1, right: left + 1, ..strip }, 0xffffff); // a cut
                }
            }
            let _ = RestoreDC(dc, saved);
            let x = self.x_of(self.at);
            if x >= strip.left - 1 && x <= strip.right + 1 {
                let (half, top) = (self.px(6), strip.top - self.px(14));
                fill(dc, Rect { left: x - 1, right: x + 1, top, bottom: strip.bottom + self.px(4) }, RED);
                let brush = CreateSolidBrush(swap(RED));
                let old = SelectObject(dc, brush.into());
                let pen = SelectObject(dc, GetStockObject(NULL_PEN));
                let points = [(x - half, top), (x + half, top), (x + half, top + half), (x, top + 2 * half), (x - half, top + half)];
                let _ = Polygon(dc, &points.map(|(x, y)| POINT { x, y }));
                SelectObject(dc, pen);
                SelectObject(dc, old);
                let _ = DeleteObject(brush.into());
            }
        }
    }
}

/// From 0x00RRGGBB to the order Windows wants.
fn swap(c: u32) -> COLORREF {
    COLORREF(c >> 16 & 255 | c & 0xff00 | (c & 255) << 16)
}

fn to_win(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn fill(dc: HDC, r: Rect, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(swap(color));
        FillRect(dc, &to_win(r), brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Draws the sign for playing, or for a pause, with smooth edges.
fn icon(back: &mut Bitmap, (left, top): (i32, i32), size: i32, pause: bool, color: u32) {
    let (w, h, n) = (back.w, back.h, size as f32);
    let pixels = back.pixels_mut();
    for (x, y) in (0..size).flat_map(|y| (0..size).map(move |x| (x, y))) {
        let (px, py) = (left + x, top + y);
        if px < 0 || py < 0 || px >= w || py >= h {
            continue;
        }
        // How much of this pixel lies between two places on its row.
        let part = |from: f32, to: f32| ((x + 1) as f32).min(to) - (x as f32).max(from);
        let cover = if pause {
            part(n * 0.12, n * 0.40).max(0.0) + part(n * 0.60, n * 0.88).max(0.0)
        } else {
            let tip = n * 0.92 * (1.0 - ((y as f32 + 0.5) * 2.0 / n - 1.0).abs());
            part(n * 0.08, n * 0.08 + tip).max(0.0)
        };
        let under = &mut pixels[(py * w + px) as usize];
        *under = mix(*under, color, (cover * 255.0) as u32);
    }
}

fn darken(back: &Bitmap, r: Rect) {
    if r.is_empty() {
        return;
    }
    if let Ok(mut black) = Bitmap::new(1, 1) {
        black.pixels_mut()[0] = 0x202020;
        let mix = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 190, ..Default::default() };
        unsafe {
            let _ = GdiAlphaBlend(back.dc, r.left, r.top, r.width(), r.height(), black.dc, 0, 0, 1, 1, mix);
        }
    }
}

fn update() {
    let title = with(|e| (e.hwnd, format!("{} - Snapich video editor", e.path.file_name().unwrap_or_default().to_string_lossy())));
    if let Some((hwnd, title)) = title {
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
        }
    }
    repaint();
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
        if let Some(old) = old {
            let _ = DeleteObject(old.into());
        }
    }
}

// ---- Mouse and keyboard ----

fn point(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

fn mouse_down(p: (i32, i32)) {
    enum Hit {
        Button(Action),
        Video,
        Edge,
        Line,
        Nothing,
    }
    let hit = with(|e| {
        if let Some(b) = e.buttons().into_iter().find(|b| b.at.contains(p)) {
            return if b.enabled { Hit::Button(b.action) } else { Hit::Nothing };
        }
        if e.room().contains(p) {
            return Hit::Video;
        }
        let strip = e.timeline();
        if p.1 < strip.top - e.px(16) {
            return Hit::Nothing;
        }
        // Above the timeline there is only the red line.
        let handle = handle_at(&e.places(), p.0, e.px(HANDLE)).filter(|_| p.1 >= strip.top);
        if let Some((i, edge)) = handle {
            let (start, end) = e.cuts.pieces[i];
            let off = p.0 - e.x_of(if edge == Edge::Start { start } else { end });
            e.drag = Some(Drag::Edge(i, edge, off));
            e.selected = Some(i);
            e.before = Some(e.cuts.clone());
            return Hit::Edge;
        }
        e.drag = Some(Drag::Playhead);
        if p.1 >= strip.top {
            e.selected = e.cuts.piece_at(e.time_at(p.0));
        }
        Hit::Line
    });
    match hit {
        Some(Hit::Button(a)) => act(a),
        Some(Hit::Video) => act(Action::Play),
        Some(Hit::Edge | Hit::Line) => {
            pause();
            if let Some(hwnd) = window() {
                unsafe { SetCapture(hwnd) };
            }
            if matches!(hit, Some(Hit::Line)) {
                mouse_move(p);
            }
        }
        _ => {}
    }
}

fn mouse_move(p: (i32, i32)) {
    let dragging = with(|e| {
        match e.drag {
            Some(Drag::Playhead) => {
                let t = e.time_at(p.0);
                e.go_to(t);
            }
            Some(Drag::Edge(i, edge, off)) => {
                let t = e.time_at(p.0 - off);
                let t = e.cuts.move_edge(i, edge, t);
                // Shows the first or last picture that is kept.
                e.go_to(if edge == Edge::Start { t } else { t - e.step / 2 });
            }
            None => {
                let hover = e.buttons().into_iter().find(|b| b.at.contains(p)).map(|b| b.action);
                if hover != e.hover {
                    e.hover = hover;
                    repaint_window(e.hwnd);
                }
                return false;
            }
        }
        true
    });
    if dragging == Some(true) {
        repaint();
    } else if let Some(hwnd) = window() {
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
        unsafe {
            let _ = TrackMouseEvent(&mut t);
        }
    }
}

fn repaint_window(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn mouse_up() {
    let was = with(|e| {
        if let Some(before) = e.before.take().filter(|b| *b != e.cuts) {
            e.remember(before);
        }
        e.drag.take().is_some()
    });
    if was == Some(true) {
        unsafe {
            let _ = ReleaseCapture();
        }
        repaint();
    }
}

/// Turning the wheel makes the timeline larger around the mouse. With Shift, it moves sideways.
fn wheel(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let (x, y) = point(lp);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    let turns = (wp.0 >> 16) as i16 as f64 / 120.0;
    with(|e| {
        let whole = e.cuts.length;
        let (mut from, mut length) = e.view;
        if held(VK_SHIFT) {
            from -= (turns * length as f64 / 10.0) as i64;
        } else {
            let at = e.time_at(p.x);
            let longer = (length as f64 / 1.25f64.powf(turns)) as i64;
            let shorter = longer.clamp((2 * SECOND).min(whole), whole);
            from = at - ((at - from) as f64 * shorter as f64 / length as f64) as i64;
            length = shorter;
        }
        e.view = (from.clamp(0, whole - length), length);
    });
    repaint();
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

/// Keyboard shortcuts. True if the message has been dealt with.
pub fn handles(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || window() != Some(msg.hwnd) {
        return false;
    }
    let (ctrl, shift) = (held(VK_CONTROL), held(VK_SHIFT));
    // One means one picture.
    let step = |by: i64| {
        pause();
        if let Some(t) = with(|e| e.at + if by.abs() == 1 { by * e.step } else { by }) {
            go_to(t);
            with(|e| e.show_line());
        }
    };
    match VIRTUAL_KEY(msg.wParam.0 as u16) {
        VK_S if ctrl => act(Action::Save),
        VK_Z if ctrl && shift => act(Action::Redo),
        VK_Z if ctrl => act(Action::Undo),
        VK_Y if ctrl => act(Action::Redo),
        VK_W if ctrl => _ = close(),
        _ if ctrl => return false,
        VK_SPACE => act(Action::Play),
        VK_S => act(Action::Cut),
        VK_DELETE | VK_BACK => act(Action::Remove),
        VK_I => act(Action::StartHere),
        VK_O => act(Action::EndHere),
        VK_LEFT => step(if shift { -SECOND } else { -1 }),
        VK_RIGHT => step(if shift { SECOND } else { 1 }),
        VK_HOME => step(i64::MIN / 4),
        VK_END => step(i64::MAX / 4),
        _ => return false,
    }
    true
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
            place_screen();
            repaint();
        }
        WM_GETMINMAXINFO => {
            let dpi = with(|e| e.dpi).unwrap_or(96);
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 820 * dpi / 96, y: 420 * dpi / 96 };
        }
        WM_DPICHANGED => {
            let r = unsafe { *(lp.0 as *const RECT) };
            set_dpi((wp.0 & 0xffff) as i32);
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => mouse_down(point(lp)),
        WM_MOUSEMOVE => mouse_move(point(lp)),
        WM_MOUSELEAVE => {
            with(|e| e.hover = None);
            repaint();
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => mouse_up(),
        WM_MOUSEWHEEL => wheel(hwnd, wp, lp),
        WM_SETCURSOR if lp.0 as u32 & 0xffff == HTCLIENT => unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(hwnd, &mut p);
            let on_handle = with(|e| {
                let over = p.y >= e.timeline().top && handle_at(&e.places(), p.x, e.px(HANDLE)).is_some();
                matches!(e.drag, Some(Drag::Edge(..))) || e.drag.is_none() && over
            });
            SetCursor(LoadCursorW(None, if on_handle == Some(true) { IDC_SIZEWE } else { IDC_ARROW }).ok());
            return LRESULT(1);
        },
        // Leaves out the light background that the screen would show for a moment before its first picture.
        WM_CTLCOLORSTATIC => return LRESULT(unsafe { GetStockObject(NULL_BRUSH) }.0 as isize),
        WM_TIMER => tick(),
        WM_PLAYER => player_event(MF_MEDIA_ENGINE_EVENT(wp.0 as i32)),
        WM_PICTURE => {
            let (time, (pixels, w, h)) = *unsafe { Box::from_raw(lp.0 as *mut (i64, Small)) };
            if let Ok(mut b) = Bitmap::new(w, h) {
                b.pixels_mut().copy_from_slice(&pixels);
                with(|e| {
                    e.step = SECOND / wp.0.max(1) as i64;
                    e.strip.push((time, b));
                });
                repaint();
            }
        }
        WM_STILL => got_still(*unsafe { Box::from_raw(lp.0 as *mut _) }),
        WM_DONE => saved(*unsafe { Box::from_raw(lp.0 as *mut _) }),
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

/// Opens a picture or a video in its editor.
pub fn open_any(path: &Path) {
    if images::is_video(path) {
        open(path)
    } else {
        crate::editor::open(path)
    }
}

/// Opens the newest capture, for the tray menu.
pub fn open_newest() {
    match app::captures_dir().ok().and_then(|d| library::newest(&d)) {
        Some(path) => open_any(&path),
        None => app::message(&app::how_to_capture(), MB_ICONINFORMATION),
    }
}
