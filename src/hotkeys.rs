//! Global shortcuts, owned by the background process (main thread only).

use std::collections::HashMap;
use std::str::FromStr;

use global_hotkey::hotkey::HotKey;
use global_hotkey::GlobalHotKeyManager;

use crate::settings::{self, Action, HotkeyErrors, Settings};

/// Parses a stored shortcut ("Ctrl+Shift+Digit1", "PrintScreen", ...).
pub fn parse(keys: &str) -> Result<HotKey, String> {
    let hk = HotKey::from_str(keys).map_err(|e| format!("\"{keys}\" isn't a valid shortcut ({e})"))?;
    let key = format!("{:?}", hk.key);
    if hk.mods.is_empty() && (key.starts_with("Key") || key.starts_with("Digit")) {
        return Err("Add Ctrl, Alt, or Shift so normal typing doesn't take screenshots".into());
    }
    Ok(hk)
}

pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    /// Registered hotkey id -> action.
    registered: HashMap<u32, (Action, HotKey)>,
    pub errors: HotkeyErrors,
}

impl Hotkeys {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            manager: GlobalHotKeyManager::new().map_err(|e| e.to_string())?,
            registered: HashMap::new(),
            errors: HotkeyErrors::new(),
        })
    }

    pub fn action_for(&self, id: u32) -> Option<Action> {
        self.registered.get(&id).map(|(a, _)| *a)
    }

    pub fn register_all(&mut self, s: &Settings) {
        for action in Action::ALL {
            let result = parse(s.shortcut(action)).and_then(|hk| {
                self.manager
                    .register(hk)
                    .map(|_| hk)
                    .map_err(|e| format!("Couldn't register this shortcut: {e}"))
            });
            match result {
                Ok(hk) => {
                    self.registered.insert(hk.id(), (action, hk));
                    self.errors.remove(&action);
                }
                Err(e) => {
                    self.errors.insert(action, e);
                }
            }
        }
        settings::save_hotkey_errors(&self.errors);
    }

    pub fn unregister_all(&mut self) {
        for (_, (_, hk)) in self.registered.drain() {
            let _ = self.manager.unregister(hk);
        }
    }

    /// Changes one shortcut. On failure the old one is put back.
    pub fn change(&mut self, s: &mut Settings, action: Action, keys: String) -> Result<(), String> {
        let new = parse(&keys)?;
        for other in Action::ALL.into_iter().filter(|a| *a != action) {
            if parse(s.shortcut(other)).ok().map(|h| h.id()) == Some(new.id()) {
                return Err(format!("{} already uses this shortcut", other.label()));
            }
        }
        let old = self
            .registered
            .iter()
            .find(|(_, (a, _))| *a == action)
            .map(|(id, (_, hk))| (*id, *hk));
        if old.map(|(id, _)| id) == Some(new.id()) {
            return Ok(());
        }
        if let Some((id, hk)) = old {
            let _ = self.manager.unregister(hk);
            self.registered.remove(&id);
        }
        if let Err(e) = self.manager.register(new) {
            if let Some((id, hk)) = old {
                if self.manager.register(hk).is_ok() {
                    self.registered.insert(id, (action, hk));
                }
            }
            return Err(format!("Couldn't use that shortcut. Another app may already be using it. ({e})"));
        }
        self.registered.insert(new.id(), (action, new));
        self.errors.remove(&action);
        settings::save_hotkey_errors(&self.errors);
        s.set_shortcut(action, keys);
        settings::save(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcuts_saved_by_v010() {
        for keys in ["PrintScreen", "Ctrl+PrintScreen", "Ctrl+Shift+Digit3", "Ctrl+Shift+Digit1", "Alt+Shift+KeyS", "Ctrl+F9"] {
            assert!(parse(keys).is_ok(), "{keys} should parse");
        }
    }

    #[test]
    fn rejects_bare_letters() {
        assert!(parse("KeyA").is_err());
        assert!(parse("Digit1").is_err());
    }
}
