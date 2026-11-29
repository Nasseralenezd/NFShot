//! User settings, stored as JSON in %APPDATA%\com.nfshot.app\settings.json
//! (same file and format as v0.1.0).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Full,
    Region,
    Window,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::Full, Action::Region, Action::Window];

    pub fn label(self) -> &'static str {
        match self {
            Action::Full => "Full screen",
            Action::Region => "Region",
            Action::Window => "Active window",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Action::Full => "The whole monitor your mouse is on",
            Action::Region => "Pick a window, panel, or area, and draw on it",
            Action::Window => "The window you're working in",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Action::Full => "full",
            Action::Region => "region",
            Action::Window => "window",
        }
    }

    pub fn parse(s: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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

fn path() -> PathBuf {
    paths::config_dir().join("settings.json")
}

pub fn load() -> Settings {
    fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let p = path();
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(p, json).map_err(|e| e.to_string())
}

/// Why a shortcut couldn't be registered, written by the background process and
/// read by the dashboard (they're separate processes).
pub type HotkeyErrors = BTreeMap<Action, String>;

fn status_path() -> PathBuf {
    paths::config_dir().join("hotkey-status.json")
}

pub fn save_hotkey_errors(errors: &HotkeyErrors) {
    let p = status_path();
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(errors) {
        let _ = fs::write(p, json);
    }
}

pub fn load_hotkey_errors() -> HotkeyErrors {
    fs::read_to_string(status_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_v010_settings_file() {
        // The exact file v0.1.0 wrote on this PC (no play_sound field yet).
        let v010 = r#"{ "full": "PrintScreen", "region": "Ctrl+PrintScreen",
                        "window": "Ctrl+Shift+Digit3", "copy_to_clipboard": true }"#;
        let s: Settings = serde_json::from_str(v010).unwrap();
        assert_eq!(s.full, "PrintScreen");
        assert_eq!(s.region, "Ctrl+PrintScreen");
        assert!(s.play_sound, "missing fields fall back to defaults");
    }
}
