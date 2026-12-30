//! Starting with Windows, through the current user's Run key.

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::*;

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("Snapich");
/// Tells a run started this way not to announce itself.
pub const ARGUMENT: &str = "--background";

pub fn is_on() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, NAME, RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

pub fn set(on: bool) -> Result<()> {
    unsafe {
        if !on {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME);
            return if r == ERROR_FILE_NOT_FOUND { Ok(()) } else { r.ok() };
        }
        let exe = std::env::current_exe().map_err(|e| {
            windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string())
        })?;
        let command = HSTRING::from(format!("\"{}\" {ARGUMENT}", exe.display()));
        let bytes = (command.len() as u32 + 1) * 2; // with the terminating zero
        RegSetKeyValueW(HKEY_CURRENT_USER, KEY, NAME, REG_SZ.0, Some(command.as_ptr().cast()), bytes).ok()
    }
}
