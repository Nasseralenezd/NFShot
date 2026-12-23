//! Actions on saved screenshots: Recycle Bin, move to a folder, copy as files.

use std::fs;
use std::path::{Path, PathBuf};

/// Sends files to the Recycle Bin (never a permanent delete). Files that no longer
/// exist are ignored.
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE,
        SHFILEOPSTRUCTW,
    };
    let present: Vec<&PathBuf> = paths.iter().filter(|p| p.is_absolute() && p.is_file()).collect();
    if present.is_empty() {
        return Ok(());
    }
    // A double-null-terminated list of full paths.
    let mut from: Vec<u16> = Vec::new();
    for p in &present {
        from.extend(p.to_string_lossy().encode_utf16());
        from.push(0);
    }
    from.push(0);
    // SAFETY: zeroed is valid for this plain struct; `from` outlives the call.
    let (code, aborted) = unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        // WANTNUKEWARNING: if a drive has no Recycle Bin, Windows asks instead of
        // silently deleting for good.
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut op);
        (code, op.fAnyOperationsAborted != 0)
    };
    if code != 0 {
        Err(format!("Windows couldn't move the files to the Recycle Bin (code {code})"))
    } else if aborted {
        Err("Nothing was deleted".into())
    } else {
        Ok(())
    }
}

/// A path in `dir` for `name` that doesn't exist yet: "x.png", "x (2).png", ...
fn free_name(dir: &Path, name: &Path) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).expect("a free name exists")
}

/// Moves files into `dir`, never overwriting. Returns how many moved and the first error.
pub fn move_to(paths: &[PathBuf], dir: &Path) -> (usize, Option<String>) {
    let (mut moved, mut error) = (0, None);
    for p in paths {
        if p.parent() == Some(dir) {
            continue;
        }
        let Some(name) = p.file_name() else { continue };
        let to = free_name(dir, Path::new(name));
        // Renaming fails across drives; copy, then remove the original only if the
        // copy has the same size.
        let result = fs::rename(p, &to).or_else(|_| {
            let written = fs::copy(p, &to)?;
            if written != fs::metadata(p)?.len() {
                let _ = fs::remove_file(&to);
                return Err(std::io::Error::other("the copy was incomplete"));
            }
            fs::remove_file(p)
        });
        match result {
            Ok(()) => moved += 1,
            Err(e) => error = error.or(Some(format!("Couldn't move {}: {e}", name.to_string_lossy()))),
        }
    }
    (moved, error)
}

/// Puts the files themselves on the clipboard, to paste into a folder or a chat.
pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set().file_list(paths).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nfshot-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn move_never_overwrites() {
        let (a, b) = (temp("a"), temp("b"));
        fs::write(a.join("x.png"), "new").unwrap();
        fs::write(b.join("x.png"), "old").unwrap();
        let (n, err) = move_to(&[a.join("x.png")], &b);
        assert_eq!((n, err), (1, None));
        assert_eq!(fs::read_to_string(b.join("x.png")).unwrap(), "old");
        assert_eq!(fs::read_to_string(b.join("x (2).png")).unwrap(), "new");
        assert!(!a.join("x.png").exists());
        let _ = (fs::remove_dir_all(a), fs::remove_dir_all(b));
    }

    #[test]
    fn moving_into_the_same_folder_changes_nothing() {
        let a = temp("same");
        fs::write(a.join("x.png"), "1").unwrap();
        assert_eq!(move_to(&[a.join("x.png")], &a), (0, None));
        assert!(a.join("x.png").exists());
        let _ = fs::remove_dir_all(a);
    }

    #[test]
    fn missing_files_are_reported_or_ignored() {
        let a = temp("missing");
        assert!(move_to(&[a.join("gone.png")], &std::env::temp_dir()).1.is_some());
        assert!(recycle(&[a.join("gone.png")]).is_ok());
        let _ = fs::remove_dir_all(a);
    }
}
