//! Getting a finished capture to the clipboard and to disk.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

pub const CF_DIB: u32 = 8;
pub const CF_HDROP: u32 = 15;

/// Replaces the clipboard's contents with these blocks, each a format and its bytes.
pub fn copy(owner: HWND, blocks: &[(u32, Vec<u8>)]) -> windows::core::Result<()> {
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
        let result = EmptyClipboard().and_then(|_| blocks.iter().try_for_each(|(f, b)| put(*f, b)));
        let _ = CloseClipboard();
        result
    }
}

/// Adds one block to the clipboard, which must be open.
unsafe fn put(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(mem);
        if p.is_null() {
            let e = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
        let _ = GlobalUnlock(mem);
        let set = SetClipboardData(format, Some(HANDLE(mem.0))).map(|_| ());
        if set.is_err() {
            let _ = GlobalFree(Some(mem)); // Windows only owns it on success
        }
        set
    }
}

/// The chosen folder, or `Pictures\Snapich` (following a Pictures folder moved to OneDrive).
/// Created if needed.
pub fn captures_dir(chosen: &str) -> std::io::Result<PathBuf> {
    let dir = if chosen.is_empty() { default_dir()? } else { PathBuf::from(chosen) };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn default_dir() -> std::io::Result<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .map_err(std::io::Error::other)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s.map_err(std::io::Error::other)?).join("Snapich"))
    }
}

pub fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Where unfinished recordings are kept, so that a crash does not lose them.
pub fn work_dir() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or(ErrorKind::NotFound)?;
    let dir = PathBuf::from(base).join("Snapich").join("recording");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A path for a new file that is not taken yet.
pub fn free_path(dir: &Path, name: &str, extension: &str) -> PathBuf {
    (1..)
        .map(|n| if n == 1 { String::new() } else { format!(" ({n})") })
        .map(|suffix| dir.join(format!("{name}{suffix}.{extension}")))
        .find(|p| !p.exists())
        .unwrap()
}

/// Saves under a name that is not taken yet; never overwrites.
pub fn save(dir: &Path, name: &str, extension: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = dir.join(format!("{name}{suffix}.{extension}"));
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
