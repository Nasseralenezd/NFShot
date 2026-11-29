//! Screen capture and everything that happens after a shot is taken.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::{Deserialize, Serialize};
use xcap::{Monitor, Window};

use crate::detect::DetectedWindow;
use crate::{detect, paths, settings, sound, storage};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Developer self-test (env NFSHOT_SELFTEST=plain|annotate): one region capture
/// on a monitor without the active window, done without opening any window.
pub fn selftest_mode() -> Option<String> {
    std::env::var("NFSHOT_SELFTEST").ok()
}

// xcap 0.6 returns images from its own copy of the `image` crate; convert by raw bytes
// so the two versions never have to match.
fn to_rgba(img: xcap::image::RgbaImage) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    RgbaImage::from_raw(w, h, img.into_raw()).expect("buffer size matches")
}

fn cursor_pos() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes into the POINT we pass.
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

pub fn monitor_at_cursor() -> Result<Monitor, String> {
    if let Some((x, y)) = cursor_pos() {
        if let Ok(m) = Monitor::from_point(x, y) {
            return Ok(m);
        }
    }
    let monitors = Monitor::all().map_err(err)?;
    let i = monitors.iter().position(|m| m.is_primary().unwrap_or(false)).unwrap_or(0);
    monitors.into_iter().nth(i).ok_or_else(|| "No monitor found".into())
}

/// A monitor that doesn't contain the active window (self-tests only).
pub fn monitor_away_from_foreground() -> Result<Monitor, String> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: GetWindowRect only writes into the RECT we pass.
    let ok = unsafe { GetWindowRect(GetForegroundWindow(), &mut r) };
    let (cx, cy) = if ok != 0 { ((r.left + r.right) / 2, (r.top + r.bottom) / 2) } else { (0, 0) };
    Monitor::all()
        .map_err(err)?
        .into_iter()
        .find(|m| {
            let (x, y) = (m.x().unwrap_or(0), m.y().unwrap_or(0));
            let (w, h) = (m.width().unwrap_or(0) as i32, m.height().unwrap_or(0) as i32);
            !(cx >= x && cx < x + w && cy >= y && cy < y + h)
        })
        .ok_or_else(|| "Self-test needs a second monitor that isn't in use".into())
}

pub fn capture_monitor(m: &Monitor) -> Result<RgbaImage, String> {
    m.capture_image().map(to_rgba).map_err(err)
}

pub fn capture_full() -> Result<RgbaImage, String> {
    capture_monitor(&monitor_at_cursor()?)
}

pub fn capture_active_window() -> Result<RgbaImage, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: no arguments; returns a handle or null.
    let hwnd = unsafe { GetForegroundWindow() } as usize as u32;
    let found = (hwnd != 0)
        .then(|| Window::all().ok())
        .flatten()
        .and_then(|all| all.into_iter().find(|w| w.id().map(|id| id == hwnd).unwrap_or(false)))
        .filter(|w| !w.is_minimized().unwrap_or(false));
    match found {
        Some(w) => w.capture_image().map(to_rgba).map_err(err),
        None => capture_full(),
    }
}

/// Saves the shot, makes its dashboard thumbnail, then plays the sound and copies
/// it to the clipboard if those settings are on. Returns the saved path.
pub fn finish_shot(img: &RgbaImage) -> Result<PathBuf, String> {
    let path = storage::save(img)?;
    let _ = storage::write_thumb(&paths::cache_dir(), &path, img);
    let s = settings::load();
    // Tests and measurements: no sound, clipboard untouched.
    let quiet = selftest_mode().is_some() || std::env::var_os("NFSHOT_QUIET").is_some();
    if s.play_sound && !quiet {
        sound::play_shutter();
    }
    if s.copy_to_clipboard && !quiet {
        let _ = copy_to_clipboard(img);
    }
    Ok(path)
}

pub fn copy_to_clipboard(img: &RgbaImage) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(err)?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: Cow::Borrowed(img.as_raw()),
    })
    .map_err(err)
}

// ---------- region hand-off: background process -> overlay process ----------

/// What the overlay process needs: the frozen frame (as a raw RGBA file next to
/// this JSON), where the monitor is, and the windows on it at capture time.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Handoff {
    pub monitor_x: i32,
    pub monitor_y: i32,
    pub width: u32,
    pub height: u32,
    pub windows: Vec<DetectedWindow>,
    pub frame_file: PathBuf,
}

/// Captures the monitor under the cursor (or another one in self-test) and writes
/// the hand-off files. Returns the JSON path to pass to `--overlay`.
pub fn prepare_region() -> Result<PathBuf, String> {
    let m = if selftest_mode().is_some() { monitor_away_from_foreground()? } else { monitor_at_cursor()? };
    let img = capture_monitor(&m)?;
    let (mx, my) = (m.x().map_err(err)?, m.y().map_err(err)?);
    let (w, h) = (img.width(), img.height());
    // Right after the capture, so it matches the frozen frame.
    let windows = detect::on_monitor(mx, my, w as i32, h as i32);

    let dir = paths::cache_dir().join("region");
    fs::create_dir_all(&dir).map_err(err)?;
    // Leftovers from a crashed overlay.
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let _ = fs::remove_file(e.path());
        }
    }
    let stamp = chrono::Local::now().timestamp_millis();
    let frame_file = dir.join(format!("frame-{stamp}.rgba"));
    fs::write(&frame_file, img.as_raw()).map_err(err)?;
    let handoff = Handoff { monitor_x: mx, monitor_y: my, width: w, height: h, windows, frame_file };
    let json = dir.join(format!("frame-{stamp}.json"));
    fs::write(&json, serde_json::to_vec(&handoff).map_err(err)?).map_err(err)?;
    Ok(json)
}

/// Reads the hand-off and deletes its files (they're only needed once).
pub fn take_handoff(json: &Path) -> Result<(Handoff, RgbaImage), String> {
    let h: Handoff = serde_json::from_slice(&fs::read(json).map_err(err)?).map_err(err)?;
    let raw = fs::read(&h.frame_file).map_err(err)?;
    let _ = fs::remove_file(json);
    let _ = fs::remove_file(&h.frame_file);
    let img = RgbaImage::from_raw(h.width, h.height, raw).ok_or("Frame file has the wrong size")?;
    Ok((h, img))
}
