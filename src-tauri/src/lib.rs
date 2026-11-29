mod capture;
mod detect;
mod hotkeys;
mod settings;
mod sound;
mod storage;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::ShortcutState;
use tauri_plugin_opener::OpenerExt;

/// Passed by the Windows "Run at sign-in" entry, so NFShot starts in the tray.
const AUTOSTART_ARG: &str = "--autostart";

use settings::{Action, Settings};

pub struct AppState {
    pub settings: Mutex<Settings>,
    /// Shortcut id -> action, for the shortcuts that registered successfully.
    pub registered: Mutex<HashMap<u32, Action>>,
    /// Why a shortcut couldn't be registered (e.g. another app owns it).
    pub errors: Mutex<HashMap<Action, String>>,
    pub pending_region: Mutex<Option<capture::PendingRegion>>,
    pub busy: AtomicBool,
    /// True while the dashboard is recording a new key combo.
    pub recording: AtomicBool,
}

// ---------- commands: gallery ----------

#[tauri::command]
fn get_months() -> Result<storage::MonthsResponse, String> {
    storage::list_months()
}

#[tauri::command]
async fn list_shots(app: AppHandle, folder: String) -> Result<Vec<storage::ShotInfo>, String> {
    // async: runs off the main thread, since missing thumbnails get generated here.
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    storage::list_shots(&folder, &cache)
}

#[tauri::command]
fn take_shot(app: AppHandle, mode: Action) {
    capture::trigger(&app, mode, true);
}

#[tauri::command]
fn open_shot(app: AppHandle, path: String) -> Result<(), String> {
    let p = storage::ensure_inside_root(&path)?;
    app.opener()
        .open_path(p.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_shot(app: AppHandle, path: String) -> Result<(), String> {
    let p = storage::ensure_inside_root(&path)?;
    app.opener().reveal_item_in_dir(p).map_err(|e| e.to_string())
}

#[tauri::command]
fn copy_shot(path: String) -> Result<(), String> {
    let p = storage::ensure_inside_root(&path)?;
    let img = xcap::image::open(p).map_err(|e| e.to_string())?.to_rgba8();
    capture::copy_to_clipboard(&img)
}

#[tauri::command]
fn open_root(app: AppHandle) -> Result<(), String> {
    let root = storage::root()?;
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(root.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

// ---------- commands: shortcuts and settings ----------

#[derive(Serialize)]
struct ShortcutRow {
    action: Action,
    keys: String,
    error: Option<String>,
}

#[derive(Serialize)]
struct SettingsView {
    shortcuts: Vec<ShortcutRow>,
    copy_to_clipboard: bool,
    play_sound: bool,
    start_with_windows: bool,
}

#[tauri::command]
fn get_settings(app: AppHandle, state: State<AppState>) -> SettingsView {
    let s = state.settings.lock().unwrap().clone();
    let errors = state.errors.lock().unwrap();
    SettingsView {
        shortcuts: Action::ALL
            .into_iter()
            .map(|a| ShortcutRow {
                action: a,
                keys: s.shortcut(a).to_string(),
                error: errors.get(&a).cloned(),
            })
            .collect(),
        copy_to_clipboard: s.copy_to_clipboard,
        play_sound: s.play_sound,
        // Read from Windows itself, so it's right even if the entry was removed elsewhere.
        start_with_windows: app.autolaunch().is_enabled().unwrap_or(false),
    }
}

#[tauri::command]
fn set_play_sound(app: AppHandle, state: State<AppState>, on: bool) -> Result<(), String> {
    let updated = {
        let mut s = state.settings.lock().unwrap();
        s.play_sound = on;
        s.clone()
    };
    if on {
        sound::play_shutter(); // let the user hear what they turned on
    }
    settings::save(&app, &updated)
}

#[tauri::command]
fn set_start_with_windows(app: AppHandle, on: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    let result = if on { launcher.enable() } else { launcher.disable() };
    result.map_err(|e| format!("Couldn't change the startup setting: {e}"))
}

// Sync (not async) on purpose: runs on the main thread, like the plugin.
#[tauri::command]
fn set_shortcut(app: AppHandle, action: Action, keys: String) -> Result<(), String> {
    hotkeys::change(&app, action, keys)
}

#[tauri::command]
fn reset_shortcuts(app: AppHandle) -> Result<(), String> {
    hotkeys::reset(&app)
}

#[tauri::command]
fn set_recording(state: State<AppState>, on: bool) {
    state.recording.store(on, Ordering::SeqCst);
}

#[tauri::command]
fn set_copy_to_clipboard(app: AppHandle, state: State<AppState>, on: bool) -> Result<(), String> {
    let updated = {
        let mut s = state.settings.lock().unwrap();
        s.copy_to_clipboard = on;
        s.clone()
    };
    settings::save(&app, &updated)
}

// ---------- commands: region overlay ----------

#[derive(Serialize)]
struct RegionInfo {
    width: u32,
    height: u32,
    selftest: bool,
    /// "annotate" when the self-test should exercise the annotation path.
    selftest_mode: Option<String>,
    windows: Vec<detect::DetectedWindow>,
}

#[tauri::command]
fn region_info(state: State<AppState>) -> Result<RegionInfo, String> {
    let guard = state.pending_region.lock().unwrap();
    let p = guard.as_ref().ok_or("No region capture in progress")?;
    Ok(RegionInfo {
        width: p.image.width(),
        height: p.image.height(),
        selftest: capture::selftest(),
        selftest_mode: capture::selftest_mode().map(str::to_string),
        windows: p.windows.clone(),
    })
}

/// Serves the frozen region frame to the overlay from memory.
fn region_protocol(
    app: &AppHandle,
) -> tauri::http::Response<std::borrow::Cow<'static, [u8]>> {
    let png = app
        .state::<AppState>()
        .pending_region
        .lock()
        .unwrap()
        .as_ref()
        .map(|p| p.png.clone());
    let builder = tauri::http::Response::builder()
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store");
    match png {
        Some(bytes) => builder
            .status(200)
            .header("Content-Type", "image/png")
            .body(std::borrow::Cow::Owned(bytes)),
        None => builder.status(404).body(std::borrow::Cow::Borrowed(&[][..])),
    }
    .unwrap()
}

#[tauri::command]
fn region_ready(app: AppHandle) {
    if capture::selftest() {
        return;
    }
    if let Some(w) = app.get_webview_window(capture::OVERLAY_LABEL) {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[tauri::command]
fn region_commit(app: AppHandle, x: u32, y: u32, width: u32, height: u32) -> Result<(), String> {
    capture::commit_region(&app, x, y, width, height)
}

/// The overlay sends the finished PNG (selection + annotations) as raw bytes.
/// Decoding and saving run off the main thread; any failure still closes the
/// overlay so it can never be left covering the screen.
#[tauri::command]
fn region_commit_png(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let bytes: Vec<u8> = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        // Fallback IPC (postMessage) delivers the bytes as a JSON array of numbers.
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(items)) => {
            items.iter().filter_map(|v| v.as_u64().map(|n| n as u8)).collect()
        }
        _ => {
            capture::cancel_region(&app);
            return Err("Expected image bytes".into());
        }
    };
    std::thread::spawn(move || {
        let result = match xcap::image::load_from_memory(&bytes) {
            Ok(img) => capture::commit_image(&app, img.to_rgba8()),
            Err(e) => {
                capture::cancel_region(&app);
                Err(format!("Couldn't read the annotated image: {e}"))
            }
        };
        if let Err(e) = result {
            let _ = app.emit("shot-error", e);
        }
    });
    Ok(())
}

#[tauri::command]
fn region_cancel(app: AppHandle, reason: Option<String>) {
    if let Some(r) = reason.filter(|r| r != "escape" && r != "right-click") {
        eprintln!("NFShot: region capture cancelled: {r}");
    }
    capture::cancel_region(&app);
}

// ---------- app ----------

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open NFShot", true, None::<&str>)?;
    let full = MenuItem::with_id(app, "full", "Full screen", true, None::<&str>)?;
    let region = MenuItem::with_id(app, "region", "Region", true, None::<&str>)?;
    let window = MenuItem::with_id(app, "window", "Active window", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &sep, &full, &region, &window, &sep2, &quit])?;

    let mut builder = TrayIconBuilder::with_id("nfshot")
        .tooltip("NFShot")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => capture::show_main(app),
            // Small delay so the tray menu has closed before capturing.
            "full" => delayed_trigger(app, Action::Full),
            "region" => delayed_trigger(app, Action::Region),
            "window" => delayed_trigger(app, Action::Window),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                capture::show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn delayed_trigger(app: &AppHandle, action: Action) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        capture::trigger(&app, action, false);
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .register_uri_scheme_protocol("nfshot", |ctx, _request| {
            region_protocol(ctx.app_handle())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_ARG]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let action = app
                        .state::<AppState>()
                        .registered
                        .lock()
                        .unwrap()
                        .get(&shortcut.id())
                        .copied();
                    if let Some(action) = action {
                        capture::trigger(app, action, false);
                    }
                })
                .build(),
        )
        .setup(|app| {
            let handle = app.handle().clone();
            app.manage(AppState {
                settings: Mutex::new(settings::load(&handle)),
                registered: Mutex::new(HashMap::new()),
                errors: Mutex::new(HashMap::new()),
                pending_region: Mutex::new(None),
                busy: AtomicBool::new(false),
                recording: AtomicBool::new(false),
            });
            if capture::selftest() {
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    capture::trigger(&h, Action::Region, false);
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    eprintln!("SELFTEST timed out");
                    h.exit(2);
                });
                return Ok(());
            }
            hotkeys::register_all(&handle);
            build_tray(&handle)?;
            // The window starts hidden (see tauri.conf.json) so self-test runs stay invisible.
            if std::env::args().any(|a| a == AUTOSTART_ARG) {
                // Started at Windows sign-in: tray only. Drop the hidden dashboard so no
                // WebView2 engine runs until the user opens it.
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.destroy();
                }
            } else if std::env::var_os("NFSHOT_QUIET_START").is_some() {
                // Open on the other monitor without stealing focus; stay in the tray if that fails.
                let _ = capture::show_main_quietly(&handle);
                // Dev aid: NFSHOT_START_VIEW=settings opens the Settings page with no clicks.
                if std::env::var("NFSHOT_START_VIEW").as_deref() == Ok("settings") {
                    let h = handle.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        if let Some(w) = h.get_webview_window("main") {
                            let _ = w.eval("document.getElementById('nav-shortcuts').click()");
                        }
                    });
                }
            } else {
                capture::show_main(&handle);
            }
            Ok(())
        })
        // Closing the dashboard really closes it (freeing its WebView2 engine);
        // NFShot keeps running in the tray because exit is prevented in run() below.
        .invoke_handler(tauri::generate_handler![
            get_months,
            list_shots,
            take_shot,
            open_shot,
            reveal_shot,
            copy_shot,
            open_root,
            get_settings,
            set_shortcut,
            reset_shortcuts,
            set_recording,
            set_copy_to_clipboard,
            set_start_with_windows,
            set_play_sound,
            region_info,
            region_ready,
            region_commit,
            region_commit_png,
            region_cancel,
        ])
        .build(tauri::generate_context!())
        .expect("error while building NFShot")
        .run(|_app, event| {
            // Closing the last window must not quit: the tray and hotkeys stay alive.
            // Quit from the tray calls app.exit(0), which carries an exit code.
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
