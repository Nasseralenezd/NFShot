// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! NFShot: one executable, three roles.
//!   nfshot.exe                 background process (tray + shortcuts), opens the dashboard
//!   nfshot.exe --autostart     background process only (started with Windows)
//!   nfshot.exe --dashboard     the dashboard window (exits when closed)
//!   nfshot.exe --overlay FILE  the region overlay (exits after saving or cancelling)

mod bake;
mod capture;
mod daemon;
mod dashboard;
mod detect;
mod hotkeys;
mod ipc;
mod overlay;
mod paths;
mod settings;
mod sound;
mod storage;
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
