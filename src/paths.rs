//! Where NFShot keeps its own files. These match v0.1.0 (Tauri, identifier
//! "com.nfshot.app") so settings, shortcuts and thumbnails carry over on upgrade.

use std::path::PathBuf;

const ID: &str = "com.nfshot.app";

/// %APPDATA%\com.nfshot.app (settings.json, hotkey status)
pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join(ID)
}

/// %LOCALAPPDATA%\com.nfshot.app (thumbnails, region hand-off files)
pub fn cache_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join(ID)
}

pub fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("nfshot.exe"))
}
