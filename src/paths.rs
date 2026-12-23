//! Where NFShot keeps its own files. These match v0.1.0 (Tauri, identifier
//! "com.nfshot.app") so settings, shortcuts and thumbnails carry over on upgrade.

use std::path::PathBuf;

const ID: &str = "com.nfshot.app";

/// NFSHOT_DATA points both folders at a throwaway place, so tests never read or
/// change the user's real settings and thumbnails.
fn test_dir(sub: &str) -> Option<PathBuf> {
    std::env::var_os("NFSHOT_DATA").map(|d| PathBuf::from(d).join(sub))
}

/// %APPDATA%\com.nfshot.app (settings.json, hotkey status)
pub fn config_dir() -> PathBuf {
    test_dir("config").unwrap_or_else(|| dirs::config_dir().unwrap_or_else(std::env::temp_dir).join(ID))
}

/// %LOCALAPPDATA%\com.nfshot.app (thumbnails, region hand-off files)
pub fn cache_dir() -> PathBuf {
    test_dir("cache").unwrap_or_else(|| dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join(ID))
}

pub fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("nfshot.exe"))
}
