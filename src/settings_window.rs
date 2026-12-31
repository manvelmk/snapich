//! The settings window: standard Windows controls, created when opened and gone when closed.

use crate::app;
use crate::settings::{Format, Hotkey, Settings};
use crate::{desktop, startup, webcam};
use std::cell::Cell;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_SNAPSHOT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// 1 and 2 are what Enter and Esc send in a dialog.
const SAVE: i32 = 1;
const CANCEL: i32 = 2;
const SELECT: i32 = 10;
const FULL_SCREEN: i32 = 11;
const FOLDER: i32 = 12;
const BROWSE: i32 = 13;
const FORMAT: i32 = 14;
const STARTUP: i32 = 15;
const FPS: i32 = 16;
const SOUND: i32 = 17;
const MICROPHONE: i32 = 18;
const WEBCAM: i32 = 19;
const CAMERA: i32 = 20;
/// Stands for no particular camera.
const ANY_CAMERA: &str = "First webcam found";

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static OWNER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static FONT: Cell<HFONT> = const { Cell::new(HFONT(std::ptr::null_mut())) };
}

pub fn is_open() -> bool {
    !WINDOW.get().is_invalid()
}

/// Gives the window its keyboard navigation. True if the message has been dealt with.
pub fn handles(msg: &MSG) -> bool {
    is_open() && unsafe { IsDialogMessageW(WINDOW.get(), msg) }.as_bool()
}

pub fn open(owner: HWND, s: &Settings, folder: &str) -> Result<()> {
    unsafe {
        if is_open() {
            let _ = SetForegroundWindow(WINDOW.get());
            return Ok(());
        }
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_HOTKEY_CLASS | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut _),
            lpszClassName: w!("SnapichSettings"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly the second time

        let at = desktop::cursor();
        let (dpi, screen) = (desktop::dpi_at(at), desktop::screen_at(at));
        let px = |v: i32| v * dpi / 96;
        let style = WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: px(460), bottom: px(408) };
        AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi as u32)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.lpszClassName,
            w!("Snapich settings"),
            style,
            screen.left + (screen.width() - w) / 2,
            screen.top + (screen.height() - h) / 2,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        WINDOW.set(hwnd);
        OWNER.set(owner);
        let font = CreateFontW(
            -px(12), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
            DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
        );
        FONT.set(font);

        let add = |class: PCWSTR, text: &str, style: u32, id: i32, x: i32, y: i32, w: i32, h: i32| {
            let control = CreateWindowExW(
                if class == EDIT { WS_EX_CLIENTEDGE } else { WINDOW_EX_STYLE(0) },
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x), px(y), px(w), px(h),
                Some(hwnd),
                Some(HMENU(id as isize as *mut _)),
                Some(instance),
                None,
            )
            .unwrap_or_default();
            SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            control
        };
        const EDIT: PCWSTR = w!("EDIT");
        const BUTTON: PCWSTR = w!("BUTTON");
        const STATIC: PCWSTR = w!("STATIC");
        let tab = WS_TABSTOP.0;
        add(STATIC, "Capture area or window", 0, 0, 16, 20, 150, 20);
        let select = add(HOTKEY_CLASSW, "", tab, SELECT, 172, 17, 272, 24);
        add(STATIC, "Capture full screen", 0, 0, 16, 56, 150, 20);
        let full = add(HOTKEY_CLASSW, "", tab, FULL_SCREEN, 172, 53, 272, 24);
        add(STATIC, "Save captures in", 0, 0, 16, 92, 150, 20);
        add(EDIT, folder, tab | (ES_AUTOHSCROLL | ES_READONLY) as u32, FOLDER, 172, 89, 186, 24);
        add(BUTTON, "Browse", tab, BROWSE, 364, 88, 80, 26);
        add(STATIC, "Picture format", 0, 0, 16, 128, 150, 20);
        let format = add(w!("COMBOBOX"), "", tab | CBS_DROPDOWNLIST as u32, FORMAT, 172, 125, 272, 120);
        add(STATIC, "Video", 0, 0, 16, 164, 150, 20);
        let fps = add(w!("COMBOBOX"), "", tab | CBS_DROPDOWNLIST as u32, FPS, 172, 161, 272, 120);
        for text in [w!("30 frames per second"), w!("60 frames per second (larger files)")] {
            SendMessageW(fps, CB_ADDSTRING, None, Some(LPARAM(text.0 as isize)));
        }
        SendMessageW(fps, CB_SETCURSEL, Some(WPARAM((s.fps == 60) as usize)), None);
        let boxes = [("Record the computer's sound", SOUND, 194), ("Record the microphone", MICROPHONE, 220)];
        for ((text, id, y), on) in boxes.into_iter().zip(s.sound) {
            let b = add(BUTTON, text, tab | BS_AUTOCHECKBOX as u32, id, 172, y, 272, 24);
            SendMessageW(b, BM_SETCHECK, Some(WPARAM(on as usize)), None);
        }
        let webcam = add(BUTTON, "Show the webcam in recordings", tab | BS_AUTOCHECKBOX as u32, WEBCAM, 172, 246, 272, 24);
        SendMessageW(webcam, BM_SETCHECK, Some(WPARAM(s.webcam as usize)), None);
        // Looking for cameras takes a moment, so that waits until the list is opened.
        let camera = add(w!("COMBOBOX"), "", tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0, CAMERA, 172, 274, 272, 240);
        fill_cameras(camera, &s.camera, &[]);
        let startup = add(BUTTON, "Start with Windows", tab | BS_AUTOCHECKBOX as u32, STARTUP, 172, 312, 272, 24);
        SendMessageW(startup, BM_SETCHECK, Some(WPARAM(startup::is_on() as usize)), None);
        add(STATIC, concat!("Snapich ", env!("CARGO_PKG_VERSION")), 0, 0, 16, 370, 250, 20);
        add(BUTTON, "Save", tab | BS_DEFPUSHBUTTON as u32, SAVE, 278, 364, 80, 28);
        add(BUTTON, "Cancel", tab, CANCEL, 364, 364, 80, 28);

        for (control, hotkey) in [(select, s.select), (full, s.full_screen)] {
            SendMessageW(control, HKM_SETHOTKEY, Some(WPARAM(hotkey.0 as usize)), None);
            let _ = SetWindowSubclass(control, Some(accept_print_screen), 0, 0);
        }
        for text in [w!("PNG (exact)"), w!("JPEG (smaller files)")] {
            SendMessageW(format, CB_ADDSTRING, None, Some(LPARAM(text.0 as isize)));
        }
        let index = (s.format == Format::Jpeg) as usize;
        SendMessageW(format, CB_SETCURSEL, Some(WPARAM(index)), None);

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(select));
        Ok(())
    }
}

/// Lists the cameras with `chosen` selected, also if it is not connected now.
fn fill_cameras(list: HWND, chosen: &str, found: &[String]) {
    let missing = (!chosen.is_empty() && !found.iter().any(|f| f == chosen)).then(|| chosen.to_string());
    let all: Vec<&str> = std::iter::once(ANY_CAMERA).chain(found.iter().chain(&missing).map(|s| s.as_str())).collect();
    unsafe {
        SendMessageW(list, CB_RESETCONTENT, None, None);
        for name in &all {
            let name = HSTRING::from(*name);
            SendMessageW(list, CB_ADDSTRING, None, Some(LPARAM(name.as_ptr() as isize)));
        }
        let index = all.iter().skip(1).position(|n| *n == chosen).map_or(0, |i| i + 1);
        SendMessageW(list, CB_SETCURSEL, Some(WPARAM(index)), None);
    }
}

/// The standard hotkey box ignores Print Screen, the most natural key for this program.
extern "system" fn accept_print_screen(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize,
) -> LRESULT {
    unsafe {
        if (msg == WM_KEYUP || msg == WM_SYSKEYUP) && wp.0 == VK_SNAPSHOT.0 as usize {
            use windows::Win32::UI::Input::KeyboardAndMouse::*;
            let held = |k: VIRTUAL_KEY, bit: u8| if GetKeyState(k.0 as i32) < 0 { bit } else { 0 };
            let modifiers = held(VK_SHIFT, 1) | held(VK_CONTROL, 2) | held(VK_MENU, 4);
            let hotkey = Hotkey::new(modifiers, VK_SNAPSHOT.0 as u8);
            return SendMessageW(hwnd, HKM_SETHOTKEY, Some(WPARAM(hotkey.0 as usize)), None);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

fn item(hwnd: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), id) }.unwrap_or_default()
}

fn text(control: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(control) as usize + 1];
        let len = GetWindowTextW(control, &mut buf);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn save(hwnd: HWND) {
    let send = |id, msg| unsafe { SendMessageW(item(hwnd, id), msg, None, None).0 };
    let folder = text(item(hwnd, FOLDER));
    let is_default = crate::output::captures_dir("").is_ok_and(|d| d.display().to_string() == folder);
    let new = Settings {
        select: Hotkey(send(SELECT, HKM_GETHOTKEY) as u16),
        full_screen: Hotkey(send(FULL_SCREEN, HKM_GETHOTKEY) as u16),
        folder: if is_default { String::new() } else { folder },
        format: if send(FORMAT, CB_GETCURSEL) == 1 { Format::Jpeg } else { Format::Png },
        fps: if send(FPS, CB_GETCURSEL) == 1 { 60 } else { 30 },
        sound: [SOUND, MICROPHONE].map(|id| send(id, BM_GETCHECK) == 1),
        webcam: send(WEBCAM, BM_GETCHECK) == 1,
        camera: Some(text(item(hwnd, CAMERA))).filter(|c| c != ANY_CAMERA).unwrap_or_default(),
        webcam_place: app::webcam_place(),
    };
    unsafe {
        let start = send(STARTUP, BM_GETCHECK) == 1;
        let result = app::change_settings(OWNER.get(), new).and_then(|_| {
            if start == startup::is_on() {
                return Ok(());
            }
            startup::set(start).map_err(|e| format!("Could not change starting with Windows: {}", e.message()))
        });
        match result {
            Ok(()) => _ = DestroyWindow(hwnd),
            Err(e) => _ = MessageBoxW(Some(hwnd), &HSTRING::from(e), w!("Snapich"), MB_ICONWARNING),
        }
    }
}

fn browse(hwnd: HWND) -> Result<()> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        let current = HSTRING::from(text(item(hwnd, FOLDER)));
        if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&current, None) {
            let _ = dialog.SetFolder(&folder);
        }
        dialog.Show(Some(hwnd))?; // an error here means the user cancelled
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = SetWindowTextW(item(hwnd, FOLDER), PCWSTR(path.0));
        CoTaskMemFree(Some(path.0 as *const _));
        result
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => match (wp.0 & 0xffff) as i32 {
            SAVE => save(hwnd),
            CANCEL => unsafe { _ = DestroyWindow(hwnd) },
            BROWSE => _ = browse(hwnd),
            CAMERA if (wp.0 >> 16) as u32 == CBN_DROPDOWN => {
                let list = item(hwnd, CAMERA);
                let chosen = Some(text(list)).filter(|c| c != ANY_CAMERA).unwrap_or_default();
                fill_cameras(list, &chosen, &webcam::names());
            }
            _ => {}
        },
        WM_CLOSE => unsafe { _ = DestroyWindow(hwnd) },
        WM_DESTROY => {
            WINDOW.set(HWND::default());
            unsafe {
                let _ = DeleteObject(FONT.replace(HFONT::default()).into());
            }
            app::settings_closed(OWNER.get());
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
