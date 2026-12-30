//! Getting a finished capture to the clipboard and to disk.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

const CF_DIB: u32 = 8;

pub fn copy_dib(owner: HWND, dib: &[u8]) -> windows::core::Result<()> {
    unsafe {
        // Another program may hold the clipboard for a moment.
        let mut tries = 0;
        while let Err(e) = OpenClipboard(Some(owner)) {
            tries += 1;
            if tries == 20 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let result = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, dib.len())?;
            let p = GlobalLock(mem);
            if p.is_null() {
                let e = windows::core::Error::from_thread();
                let _ = GlobalFree(Some(mem));
                return Err(e);
            }
            std::ptr::copy_nonoverlapping(dib.as_ptr(), p.cast(), dib.len());
            let _ = GlobalUnlock(mem);
            let set = EmptyClipboard()
                .and_then(|_| SetClipboardData(CF_DIB, Some(HANDLE(mem.0))).map(|_| ()));
            if set.is_err() {
                let _ = GlobalFree(Some(mem)); // Windows only owns it on success
            }
            set
        })();
        let _ = CloseClipboard();
        result
    }
}

/// `Pictures\Snapich`, created if needed. Follows a Pictures folder moved to OneDrive.
pub fn captures_dir() -> std::io::Result<PathBuf> {
    let dir = unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .map_err(std::io::Error::other)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        PathBuf::from(s.map_err(std::io::Error::other)?).join("Snapich")
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Saves under a name that is not taken yet; never overwrites.
pub fn save_png(name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let dir = captures_dir()?;
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = dir.join(format!("{name}{suffix}.png"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes) {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}
