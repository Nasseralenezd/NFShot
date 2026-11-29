//! Taking screenshots: full screen, active window, and region (via an overlay).

use std::borrow::Cow;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindowBuilder,
};
use xcap::image::codecs::png::{CompressionType, FilterType, PngEncoder};
use xcap::image::{imageops, ExtendedColorType, ImageEncoder, RgbaImage};
use xcap::{Monitor, Window};

use crate::settings::Action;
use crate::{storage, AppState};

pub const OVERLAY_LABEL: &str = "overlay";

/// A frozen capture waiting for the user to drag out a region.
pub struct PendingRegion {
    pub image: RgbaImage,
    /// PNG of `image`, served to the overlay as nfshot://localhost/region.
    pub png: Vec<u8>,
    /// Windows and controls on that monitor at capture time, for hover-to-select.
    pub windows: Vec<crate::detect::DetectedWindow>,
    pub restore_main: bool,
}

#[derive(Serialize, Clone)]
pub struct ShotTaken {
    pub path: String,
    pub folder: String,
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Developer self-test (env NFSHOT_SELFTEST=1): runs one region capture with a
/// hidden overlay on a monitor *other* than the one with the active window,
/// auto-selects the middle of the frame, saves it, then exits. No input is
/// sent and no window takes focus, so it can run while the PC is in use.
/// NFSHOT_SELFTEST=annotate also draws test annotations and saves through the
/// annotated (composited) path instead of the plain crop.
pub fn selftest() -> bool {
    selftest_mode().is_some()
}

pub fn selftest_mode() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    MODE.get_or_init(|| std::env::var("NFSHOT_SELFTEST").ok()).as_deref()
}

fn monitor_away_from_foreground() -> Result<Monitor, String> {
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

/// Entry point for every capture (hotkey, tray, or dashboard button).
/// `from_ui` means the dashboard asked: hide it first and bring it back after.
pub fn trigger(app: &AppHandle, action: Action, from_ui: bool) {
    let state = app.state::<AppState>();
    if state.recording.load(Ordering::SeqCst) {
        return; // the user is recording a new shortcut in the dashboard
    }
    if state.busy.swap(true, Ordering::SeqCst) {
        return; // a capture (or region overlay) is already in progress
    }
    let app = app.clone();
    thread::spawn(move || {
        let result = run(&app, action, from_ui);
        if let Err(e) = &result {
            let _ = app.emit("shot-error", e.clone());
        }
        // A region capture stays "busy" until the overlay commits or cancels.
        if !(action == Action::Region && result.is_ok()) {
            finish(&app, from_ui);
        }
    });
}

pub fn finish(app: &AppHandle, restore_main: bool) {
    app.state::<AppState>().busy.store(false, Ordering::SeqCst);
    if restore_main {
        show_main(app);
    }
}

/// Shows the dashboard centered on a monitor other than the one with the active
/// window, without activating it, so a game in the foreground keeps focus.
/// Used at startup when NFSHOT_QUIET_START is set.
pub fn show_main_quietly(app: &AppHandle) -> Result<(), String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
    let m = monitor_away_from_foreground()?;
    let w = app.get_webview_window("main").ok_or("No main window")?;
    let size = w.outer_size().map_err(err)?;
    let (mx, my) = (m.x().map_err(err)?, m.y().map_err(err)?);
    let (mw, mh) = (m.width().map_err(err)? as i32, m.height().map_err(err)? as i32);
    let x = mx + (mw - size.width as i32).max(0) / 2;
    let y = my + (mh - size.height as i32).max(0) / 2;
    w.set_position(PhysicalPosition::new(x, y)).map_err(err)?;
    let hwnd = w.hwnd().map_err(err)?;
    // SAFETY: hwnd is our own live window handle.
    unsafe { ShowWindow(hwnd.0 as _, SW_SHOWNOACTIVATE) };
    Ok(())
}

/// Shows the dashboard. When NFShot sits in the tray the dashboard window (and its
/// WebView2 engine, which is most of the app's memory) is destroyed, so it's
/// rebuilt here from tauri.conf.json when needed.
pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // Build off the calling thread: creating a webview synchronously on the main
    // thread inside an event handler can deadlock on Windows.
    let app = app.clone();
    thread::spawn(move || {
        let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main").cloned() else {
            return;
        };
        match WebviewWindowBuilder::from_config(&app, &cfg).and_then(|b| b.build()) {
            Ok(w) => {
                let _ = w.show();
                let _ = w.set_focus();
            }
            Err(e) => eprintln!("NFShot: couldn't open the dashboard: {e}"),
        }
    });
}

fn run(app: &AppHandle, action: Action, from_ui: bool) -> Result<(), String> {
    if from_ui {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
        // Give Windows time to finish the hide animation.
        thread::sleep(Duration::from_millis(300));
    }
    match action {
        Action::Full => {
            let img = monitor_at_cursor(app)?.capture_image().map_err(err)?;
            save_and_announce(app, &img)
        }
        Action::Window => {
            let img = match foreground_window_image() {
                Ok(img) => img,
                Err(_) => monitor_at_cursor(app)?.capture_image().map_err(err)?,
            };
            save_and_announce(app, &img)
        }
        Action::Region => start_region(app, from_ui),
    }
}

fn monitor_at_cursor(_app: &AppHandle) -> Result<Monitor, String> {
    if let Some((x, y)) = cursor_pos() {
        if let Ok(m) = Monitor::from_point(x, y) {
            return Ok(m);
        }
    }
    let monitors = Monitor::all().map_err(err)?;
    let primary = monitors
        .iter()
        .position(|m| m.is_primary().unwrap_or(false))
        .unwrap_or(0);
    monitors.into_iter().nth(primary).ok_or_else(|| "No monitor found".into())
}

fn cursor_pos() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes into the POINT we pass.
    let ok = unsafe { GetCursorPos(&mut p) };
    (ok != 0).then_some((p.x, p.y))
}

fn foreground_window_image() -> Result<RgbaImage, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: no arguments; returns a handle or null.
    let hwnd = unsafe { GetForegroundWindow() } as usize as u32;
    if hwnd == 0 {
        return Err("No active window".into());
    }
    let window = Window::all()
        .map_err(err)?
        .into_iter()
        .find(|w| w.id().map(|id| id == hwnd).unwrap_or(false))
        .ok_or("Couldn't find the active window")?;
    if window.is_minimized().unwrap_or(false) {
        return Err("The active window is minimized".into());
    }
    window.capture_image().map_err(err)
}

pub fn save_and_announce(app: &AppHandle, img: &RgbaImage) -> Result<(), String> {
    let path = storage::save(img)?;
    // Make the dashboard thumbnail now, while the image is already in memory.
    if let Ok(cache) = app.path().app_cache_dir() {
        let _ = storage::write_thumb(&cache, &path, img);
    }
    let state = app.state::<AppState>();
    let (copy, sound) = {
        let s = state.settings.lock().unwrap();
        (s.copy_to_clipboard, s.play_sound)
    };
    if sound && !selftest() {
        crate::sound::play_shutter();
    }
    if copy && !selftest() {
        let _ = copy_to_clipboard(img);
    }
    let folder = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let _ = app.emit(
        "shot-taken",
        ShotTaken { path: path.to_string_lossy().to_string(), folder },
    );
    Ok(())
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

fn start_region(app: &AppHandle, restore_main: bool) -> Result<(), String> {
    let monitor = if selftest() { monitor_away_from_foreground()? } else { monitor_at_cursor(app)? };
    let img = monitor.capture_image().map_err(err)?;
    let (mx, my) = (monitor.x().map_err(err)?, monitor.y().map_err(err)?);
    let (w, h) = (img.width(), img.height());

    // Encode the frozen frame in memory; the overlay loads it through the
    // nfshot:// protocol (see lib.rs), so no temp file or file-scope rules are involved.
    let mut png = Vec::with_capacity((w * h) as usize);
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
        .write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8)
        .map_err(err)?;

    // Taken right after the capture, so it matches the frozen frame.
    let windows = crate::detect::on_monitor(mx, my, w as i32, h as i32);
    if selftest() {
        let kids: usize = windows.iter().map(|w| w.children.len()).sum();
        eprintln!("SELFTEST detected {} windows, {} controls", windows.len(), kids);
    }

    *app.state::<AppState>().pending_region.lock().unwrap() =
        Some(PendingRegion { image: img, png, windows, restore_main });

    if let Some(old) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = old.destroy();
    }
    let win = WebviewWindowBuilder::new(app, OVERLAY_LABEL, WebviewUrl::App("overlay.html".into()))
        .title("NFShot region")
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .visible(false)
        .build()
        .map_err(err)?;
    let _ = win.set_position(PhysicalPosition::new(mx, my));
    let _ = win.set_size(PhysicalSize::new(w, h));

    if selftest() {
        return Ok(()); // the overlay stays hidden in self-test mode
    }
    // The overlay shows itself once the image has loaded; this is a safety net
    // so a slow or broken page never leaves an invisible window holding focus.
    let app2 = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(2500));
        if let Some(w) = app2.get_webview_window(OVERLAY_LABEL) {
            if !w.is_visible().unwrap_or(true) {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
    });
    Ok(())
}

/// Crops the frozen frame to the selection (in image pixels) and saves it.
pub fn commit_region(app: &AppHandle, x: u32, y: u32, w: u32, h: u32) -> Result<(), String> {
    let pending = app.state::<AppState>().pending_region.lock().unwrap().take();
    close_overlay(app);
    let Some(p) = pending else {
        finish(app, false);
        return Err("No region capture in progress".into());
    };
    let (iw, ih) = (p.image.width(), p.image.height());
    let x = x.min(iw.saturating_sub(1));
    let y = y.min(ih.saturating_sub(1));
    let w = w.min(iw - x).max(1);
    let h = h.min(ih - y).max(1);
    let cropped = imageops::crop_imm(&p.image, x, y, w, h).to_image();
    let result = save_and_announce(app, &cropped);
    finish(app, p.restore_main);
    if selftest() {
        eprintln!("SELFTEST commit {x},{y} {w}x{h} of {iw}x{ih} -> {:?}", result);
        app.exit(if result.is_ok() { 0 } else { 1 });
    }
    result
}

/// Saves an image the overlay composited itself (the selection with the user's
/// annotations drawn in). Cleans up exactly like `commit_region`.
pub fn commit_image(app: &AppHandle, img: RgbaImage) -> Result<(), String> {
    let pending = app.state::<AppState>().pending_region.lock().unwrap().take();
    close_overlay(app);
    let Some(p) = pending else {
        finish(app, false);
        return Err("No region capture in progress".into());
    };
    let result = save_and_announce(app, &img);
    finish(app, p.restore_main);
    if selftest() {
        eprintln!("SELFTEST annotated commit {}x{} -> {:?}", img.width(), img.height(), result);
        app.exit(if result.is_ok() { 0 } else { 1 });
    }
    result
}

pub fn cancel_region(app: &AppHandle) {
    let pending = app.state::<AppState>().pending_region.lock().unwrap().take();
    close_overlay(app);
    let restore = pending.as_ref().map(|p| p.restore_main).unwrap_or(false);
    finish(app, restore);
    if selftest() {
        eprintln!("SELFTEST cancelled");
        app.exit(1);
    }
}

fn close_overlay(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = w.destroy();
    }
}
