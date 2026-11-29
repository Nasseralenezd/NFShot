//! Global shortcut registration. All functions here are called on the main
//! thread (setup and sync commands), and locks are never held while calling
//! into the global-shortcut plugin.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::settings::{self, Action};
use crate::AppState;

pub fn parse(keys: &str) -> Result<Shortcut, String> {
    let sc: Shortcut = keys
        .parse()
        .map_err(|e| format!("\"{keys}\" isn't a valid shortcut ({e})"))?;
    let key = format!("{:?}", sc.key);
    if sc.mods.is_empty() && (key.starts_with("Key") || key.starts_with("Digit")) {
        return Err("Add Ctrl, Alt, or Shift so normal typing doesn't take screenshots".into());
    }
    Ok(sc)
}

fn label(action: Action) -> &'static str {
    match action {
        Action::Full => "Full screen",
        Action::Region => "Region",
        Action::Window => "Active window",
    }
}

/// Registers every shortcut from settings. Failures are recorded so the
/// dashboard can show them instead of failing silently.
pub fn register_all(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = state.settings.lock().unwrap().clone();
    for action in Action::ALL {
        let result = parse(settings.shortcut(action)).and_then(|sc| {
            app.global_shortcut()
                .register(sc)
                .map(|_| sc)
                .map_err(|e| format!("Couldn't register this shortcut: {e}"))
        });
        match result {
            Ok(sc) => {
                state.registered.lock().unwrap().insert(sc.id(), action);
                state.errors.lock().unwrap().remove(&action);
            }
            Err(e) => {
                state.errors.lock().unwrap().insert(action, e);
            }
        }
    }
}

pub fn change(app: &AppHandle, action: Action, keys: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let new = parse(&keys)?;
    let current = state.settings.lock().unwrap().clone();

    for other in Action::ALL.into_iter().filter(|a| *a != action) {
        if parse(current.shortcut(other)).ok().map(|s| s.id()) == Some(new.id()) {
            return Err(format!("{} already uses this shortcut", label(other)));
        }
    }

    let old = parse(current.shortcut(action)).ok();
    let old_registered = old
        .map(|o| state.registered.lock().unwrap().contains_key(&o.id()))
        .unwrap_or(false);

    if old.map(|o| o.id()) == Some(new.id()) && old_registered {
        return Ok(());
    }

    if let (Some(o), true) = (old, old_registered) {
        let _ = app.global_shortcut().unregister(o);
        state.registered.lock().unwrap().remove(&o.id());
    }

    if app.global_shortcut().register(new).is_err() {
        // Put the old one back so the user isn't left without a shortcut.
        if let (Some(o), true) = (old, old_registered) {
            if app.global_shortcut().register(o).is_ok() {
                state.registered.lock().unwrap().insert(o.id(), action);
            }
        }
        return Err("Couldn't use that shortcut. Another app may already be using it.".into());
    }

    state.registered.lock().unwrap().insert(new.id(), action);
    state.errors.lock().unwrap().remove(&action);
    let updated = {
        let mut s = state.settings.lock().unwrap();
        s.set_shortcut(action, keys);
        s.clone()
    };
    settings::save(app, &updated)
}

pub fn reset(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _ = app.global_shortcut().unregister_all();
    state.registered.lock().unwrap().clear();
    state.errors.lock().unwrap().clear();
    let updated = {
        let mut s = state.settings.lock().unwrap();
        let defaults = settings::Settings::default();
        s.full = defaults.full;
        s.region = defaults.region;
        s.window = defaults.window;
        s.clone()
    };
    settings::save(app, &updated)?;
    register_all(app);
    Ok(())
}
