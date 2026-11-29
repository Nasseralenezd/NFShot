//! Messages from the dashboard (or a second launch) to the background process,
//! sent as WM_COPYDATA to its hidden message-only window.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, SendMessageTimeoutW, HWND_MESSAGE, SMTO_ABORTIFHUNG, WM_COPYDATA,
};

use crate::paths;

pub const WINDOW_CLASS: &str = "NFShot.Daemon";

pub const OPEN_DASHBOARD: usize = 1;
/// payload: "<action>\n<keys>"
pub const SET_SHORTCUT: usize = 2;
pub const RESET_SHORTCUTS: usize = 3;
/// payload: "1" while the dashboard records a new shortcut, "0" after
pub const RECORDING: usize = 4;
/// payload: "full" | "region" | "window"
pub const CAPTURE: usize = 5;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn daemon_window() -> Option<HWND> {
    let class = wide(WINDOW_CLASS);
    // SAFETY: looks up a message-only window by class name.
    let hwnd = unsafe { FindWindowExW(HWND_MESSAGE, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Sends a request and returns the background process's answer (1 = ok, 0 = failed),
/// or None if it isn't running or didn't answer.
pub fn send(code: usize, payload: &str) -> Option<isize> {
    let hwnd = daemon_window()?;
    let bytes = payload.as_bytes();
    let cds = COPYDATASTRUCT { dwData: code, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
    let mut result: usize = 0;
    // SAFETY: cds and its data live for the duration of this synchronous call.
    let ok = unsafe {
        SendMessageTimeoutW(hwnd, WM_COPYDATA, 0, &cds as *const _ as isize, SMTO_ABORTIFHUNG, 5000, &mut result)
    };
    (ok != 0).then_some(result as isize)
}

fn last_error_path() -> PathBuf {
    paths::config_dir().join("last-error.txt")
}

/// Detail for the most recent failed request (written by the background process).
pub fn write_last_error(msg: &str) {
    let _ = std::fs::create_dir_all(paths::config_dir());
    let _ = std::fs::write(last_error_path(), msg);
}

pub fn read_last_error() -> String {
    std::fs::read_to_string(last_error_path()).unwrap_or_else(|_| "Something went wrong".into())
}
