//! User settings (shortcuts and options), stored as JSON in the app config dir.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Full,
    Region,
    Window,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::Full, Action::Region, Action::Window];
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub full: String,
    pub region: String,
    pub window: String,
    pub copy_to_clipboard: bool,
    pub play_sound: bool,
}

impl Default for Settings {
    fn default() -> Self {
        // PrtSc is taken by Snipping Tool on Windows 11 by default, so avoid it.
        Self {
            full: "Ctrl+Shift+Digit1".into(),
            region: "Ctrl+Shift+Digit2".into(),
            window: "Ctrl+Shift+Digit3".into(),
            copy_to_clipboard: true,
            play_sound: true,
        }
    }
}

impl Settings {
    pub fn shortcut(&self, action: Action) -> &str {
        match action {
            Action::Full => &self.full,
            Action::Region => &self.region,
            Action::Window => &self.window,
        }
    }

    pub fn set_shortcut(&mut self, action: Action, keys: String) {
        match action {
            Action::Full => self.full = keys,
            Action::Region => self.region = keys,
            Action::Window => self.window = keys,
        }
    }
}

fn path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

pub fn load(app: &AppHandle) -> Settings {
    path(app)
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let p = path(app)?;
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(p, json).map_err(|e| e.to_string())
}
