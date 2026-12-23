// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! NFShot: one executable, three roles.
//!   nfshot.exe                 background process (tray + shortcuts), opens the dashboard
//!   nfshot.exe --autostart     background process only (started with Windows)
//!   nfshot.exe --dashboard     the dashboard window (exits when closed)
//!   nfshot.exe --overlay FILE  the region overlay (exits after saving or cancelling)

mod bake;
mod canvas;
mod capture;
mod daemon;
mod dashboard;
mod editor;
mod files;
mod detect;
mod hotkeys;
mod ipc;
mod overlay;
mod paths;
mod settings;
mod sound;
mod storage;
mod titlebar;
mod ui;

fn main() {
    capture::trace("process start");
    ui::set_dpi_awareness();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("--dashboard") => dashboard::run(),
        Some("--overlay") => match args.get(1) {
            Some(path) => overlay::run(std::path::Path::new(path)),
            None => 2,
        },
        // Self-test: freeze a monitor without the active window and save through the
        // overlay process, without showing any window.
        _ if capture::selftest_mode().is_some() => match daemon::run_overlay() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("SELFTEST failed: {e}");
                1
            }
        },
        Some("--autostart") => {
            daemon::run(true);
            0
        }
        _ => {
            daemon::run(false);
            0
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    /// A tool once re-saved source files in the wrong encoding, which shipped "Ã—"
    /// instead of "×" in the interface. Fail the build's tests if that comes back.
    #[test]
    fn source_text_is_not_garbled() {
        let bad = ["\u{c3}\u{2014}", "\u{c2}\u{b7}", "\u{e2}\u{20ac}", "\u{feff}"];
        let mut todo = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        let mut seen = 0;
        while let Some(path) = todo.pop() {
            if path.is_dir() {
                todo.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            // This file names the garbled text on purpose.
            if path.file_name().unwrap() == "main.rs" {
                continue;
            }
            seen += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for b in bad {
                assert!(!text.contains(b), "garbled text in {}", path.display());
            }
        }
        assert!(seen > 15, "only looked at {seen} files");
    }
}
