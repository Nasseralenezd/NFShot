//! The background process: tray icon, global shortcuts, and quick captures.
//! It never creates a graphics context, so it stays at a few MB. The dashboard
//! and the region overlay run as separate `nfshot.exe` processes that exit when
//! closed, which frees all of their memory.

use std::cell::RefCell;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
    PostMessageW, RegisterClassW, TranslateMessage, ASFW_ANY, HWND_MESSAGE, MSG, WM_APP, WM_COPYDATA,
    WNDCLASSW,
};

use crate::hotkeys::Hotkeys;
use crate::settings::{self, Action};
use crate::{capture, ipc, paths, ui};

enum Cmd {
    OpenDashboard,
    Capture(Action, Duration),
    Quit,
}

struct State {
    hotkeys: Hotkeys,
    dashboard: Option<Child>,
    queue: Vec<Cmd>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

static BUSY: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);

/// Returns false if another NFShot background process already runs (it was asked
/// to open its dashboard instead, unless `autostart`).
pub fn run(autostart: bool) -> bool {
    let name = ipc::wide("Local\\NFShot.Daemon");
    // SAFETY: named mutex used only as a single-instance marker; kept for the process lifetime.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if !autostart {
            ipc::send(ipc::OPEN_DASHBOARD, "");
        }
        return false;
    }

    let Some(_window) = create_ipc_window() else {
        eprintln!("NFShot: couldn't create the message window");
        return false;
    };

    let mut hotkeys = match Hotkeys::new() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("NFShot: global shortcuts unavailable: {e}");
            return false;
        }
    };
    hotkeys.register_all(&settings::load());

    // Tray icon and menu.
    let open = MenuItem::new("Open NFShot", true, None);
    let full = MenuItem::new("Full screen", true, None);
    let region = MenuItem::new("Region", true, None);
    let window = MenuItem::new("Active window", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &open,
        &PredefinedMenuItem::separator(),
        &full,
        &region,
        &window,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let ids: [(MenuId, Option<Cmd>); 5] = [
        (open.id().clone(), Some(Cmd::OpenDashboard)),
        (full.id().clone(), Some(Cmd::Capture(Action::Full, TRAY_DELAY))),
        (region.id().clone(), Some(Cmd::Capture(Action::Region, TRAY_DELAY))),
        (window.id().clone(), Some(Cmd::Capture(Action::Window, TRAY_DELAY))),
        (quit.id().clone(), Some(Cmd::Quit)),
    ];
    let _tray = TrayIconBuilder::new()
        .with_icon(tray_icon())
        .with_tooltip("NFShot")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build();

    STATE.with(|s| {
        *s.borrow_mut() = Some(State { hotkeys, dashboard: None, queue: Vec::new() });
    });
    if !autostart {
        push(Cmd::OpenDashboard);
        drain_queue();
    }

    // Message loop: the tray and hotkey windows live on this thread.
    loop {
        // SAFETY: standard Win32 message loop.
        let got = unsafe {
            let mut msg: MSG = std::mem::zeroed();
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            r
        };
        if got <= 0 {
            break;
        }

        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state == HotKeyState::Pressed {
                let action = STATE.with(|s| s.borrow().as_ref().and_then(|s| s.hotkeys.action_for(ev.id)));
                if let Some(a) = action {
                    push(Cmd::Capture(a, Duration::ZERO));
                }
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == ev.id) {
                push(match cmd {
                    Some(Cmd::OpenDashboard) => Cmd::OpenDashboard,
                    Some(Cmd::Capture(a, d)) => Cmd::Capture(*a, *d),
                    _ => Cmd::Quit,
                });
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                push(Cmd::OpenDashboard);
            }
        }
        if drain_queue() {
            break;
        }
    }
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.hotkeys.unregister_all();
        }
    });
    true
}

/// Lets the tray menu close before the screen is captured.
const TRAY_DELAY: Duration = Duration::from_millis(250);

fn push(cmd: Cmd) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.queue.push(cmd);
        }
    });
}

/// Runs queued commands outside of any message handler. Returns true on Quit.
fn drain_queue() -> bool {
    let cmds = STATE.with(|s| s.borrow_mut().as_mut().map(|st| std::mem::take(&mut st.queue)).unwrap_or_default());
    for cmd in cmds {
        match cmd {
            Cmd::Quit => return true,
            Cmd::OpenDashboard => open_dashboard(),
            Cmd::Capture(action, delay) => start_capture(action, delay),
        }
    }
    false
}

fn open_dashboard() {
    STATE.with(|s| {
        let mut guard = s.borrow_mut();
        let Some(st) = guard.as_mut() else { return };
        if let Some(child) = st.dashboard.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                ui::bring_process_to_front(child.id());
                return;
            }
        }
        // SAFETY: lets the child process take focus for its new window.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        st.dashboard = Command::new(paths::exe()).arg("--dashboard").spawn().ok();
    });
}

fn start_capture(action: Action, delay: Duration) {
    // "Recording a shortcut" only makes sense while the dashboard runs; if it closed
    // or crashed without saying so, don't keep ignoring shortcuts.
    if RECORDING.load(Ordering::SeqCst) {
        let dashboard_alive = STATE.with(|s| {
            s.borrow_mut()
                .as_mut()
                .and_then(|st| st.dashboard.as_mut())
                .map(|c| matches!(c.try_wait(), Ok(None)))
                .unwrap_or(false)
        });
        if dashboard_alive {
            return;
        }
        RECORDING.store(false, Ordering::SeqCst);
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let result = match action {
            Action::Full => capture::capture_full().and_then(|img| capture::finish_shot(&img).map(|_| ())),
            Action::Window => capture::capture_active_window().and_then(|img| capture::finish_shot(&img).map(|_| ())),
            Action::Region => run_overlay(),
        };
        if let Err(e) = result {
            eprintln!("NFShot: capture failed: {e}");
        }
        BUSY.store(false, Ordering::SeqCst);
    });
}

/// Freezes the screen, then runs the overlay process and waits for it to finish.
pub fn run_overlay() -> Result<(), String> {
    let handoff = capture::prepare_region()?;
    // SAFETY: lets the overlay process take focus (needed for Esc/Enter/typing).
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let status = Command::new(paths::exe())
        .arg("--overlay")
        .arg(&handoff)
        .status()
        .map_err(|e| format!("Couldn't start the region overlay: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Region overlay exited with {status}"))
    }
}

fn tray_icon() -> tray_icon::Icon {
    let img = image::load_from_memory(include_bytes!("../assets/tray-32.png"))
        .expect("embedded tray icon")
        .to_rgba8();
    let (w, h) = img.dimensions();
    tray_icon::Icon::from_rgba(img.into_raw(), w, h).expect("valid tray icon")
}

// ---------- IPC window ----------

fn create_ipc_window() -> Option<HWND> {
    let class = ipc::wide(ipc::WINDOW_CLASS);
    // SAFETY: registers a class with our window procedure and creates a
    // message-only window (never visible) that receives WM_COPYDATA.
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        (!hwnd.is_null()).then_some(hwnd)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg != WM_COPYDATA {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cds = &*(lparam as *const COPYDATASTRUCT);
    let payload = if cds.lpData.is_null() || cds.cbData == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)).into_owned()
    };
    let result = handle_request(cds.dwData, &payload);
    // Messages sent from another process are handled inside GetMessage, which then
    // keeps waiting. Post ourselves a message so the loop wakes up and runs the queue.
    PostMessageW(hwnd, WM_APP, 0, 0);
    result as LRESULT
}

fn handle_request(code: usize, payload: &str) -> isize {
    match code {
        ipc::OPEN_DASHBOARD => {
            // Opened after this message returns, from the main loop.
            push(Cmd::OpenDashboard);
            1
        }
        ipc::CAPTURE => match Action::parse(payload) {
            Some(a) => {
                push(Cmd::Capture(a, Duration::ZERO));
                1
            }
            None => 0,
        },
        ipc::RECORDING => {
            RECORDING.store(payload == "1", Ordering::SeqCst);
            1
        }
        ipc::SET_SHORTCUT => {
            let Some((action, keys)) = payload.split_once('\n') else { return 0 };
            let Some(action) = Action::parse(action) else { return 0 };
            with_hotkeys(|hk| {
                let mut s = settings::load();
                hk.change(&mut s, action, keys.to_string())
            })
        }
        ipc::RESET_SHORTCUTS => with_hotkeys(|hk| {
            hk.unregister_all();
            let mut s = settings::load();
            let d = settings::Settings::default();
            s.full = d.full;
            s.region = d.region;
            s.window = d.window;
            settings::save(&s)?;
            hk.register_all(&s);
            Ok(())
        }),
        _ => 0,
    }
}

fn with_hotkeys(f: impl FnOnce(&mut Hotkeys) -> Result<(), String>) -> isize {
    STATE.with(|s| {
        let Ok(mut guard) = s.try_borrow_mut() else { return 0 };
        let Some(st) = guard.as_mut() else { return 0 };
        match f(&mut st.hotkeys) {
            Ok(()) => 1,
            Err(e) => {
                ipc::write_last_error(&e);
                0
            }
        }
    })
}
