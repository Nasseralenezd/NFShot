//! The title bar, drawn by the app so the wordmark can sit in it. Windows still does
//! the work: this tells it which parts are the bar, the buttons and the top edge, so
//! dragging, double-click to maximize, snapping, the snap menu on the maximize button,
//! the system menu, the shadow and resizing all behave as they do everywhere else.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::OnceLock;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Vec2};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsZoomed, PostMessageW, SetWindowPos, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, NCCALCSIZE_PARAMS, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXPADDEDBORDER,
    SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_NCCALCSIZE, WM_NCHITTEST,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCOMMAND,
};

use crate::ui;

/// Height of the bar and width of each window button, in points.
pub const HEIGHT: f32 = 40.0;
const BUTTON: f32 = 46.0;

// The window procedure and the drawing code share these (one window per process).
static HOT: AtomicU32 = AtomicU32::new(0);
static DOWN: AtomicU32 = AtomicU32::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Interaction tests: what pressing the close button sends.
pub fn press_close() {
    // SAFETY: posts a message to our own window.
    unsafe { PostMessageW(WINDOW.load(Ordering::Relaxed) as _, WM_SYSCOMMAND, SC_CLOSE as WPARAM, 0) };
}

/// Takes over the title bar of `hwnd`.
pub fn install(hwnd: isize, ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    WINDOW.store(hwnd, Ordering::Relaxed);
    ui::color_window_frame(hwnd);
    let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: our own window, on the thread that owns it; `proc` lives for the process.
    unsafe {
        SetWindowSubclass(hwnd as _, Some(proc), 1, 0);
        SetWindowPos(hwnd as _, std::ptr::null_mut(), 0, 0, 0, 0, flags);
    }
}

/// Thickness of the invisible resize edge, in pixels.
unsafe fn edge(hwnd: HWND) -> i32 {
    let dpi = GetDpiForWindow(hwnd);
    GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
}

/// Which part of the window a client-area point belongs to.
fn part(x: i32, y: i32, width: i32, scale: f32, edge: i32, maximized: bool) -> u32 {
    let bar = (HEIGHT * scale) as i32;
    if y >= bar {
        return HTCLIENT;
    }
    if !maximized && y < edge {
        return if x < edge * 2 {
            HTTOPLEFT
        } else if x >= width - edge * 2 {
            HTTOPRIGHT
        } else {
            HTTOP
        };
    }
    let b = (BUTTON * scale) as i32;
    match (width - 1 - x).div_euclid(b.max(1)) {
        0 => HTCLOSE,
        1 => HTMAXBUTTON,
        2 => HTMINBUTTON,
        _ => HTCAPTION,
    }
}

fn is_button(p: u32) -> bool {
    matches!(p, HTCLOSE | HTMAXBUTTON | HTMINBUTTON)
}

fn set(cell: &AtomicU32, v: u32) {
    if cell.swap(v, Ordering::Relaxed) != v {
        if let Some(c) = CTX.get() {
            c.request_repaint();
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_NCCALCSIZE if w != 0 => {
            // Keep Windows' side and bottom borders, but start the app's own area at the
            // very top. Maximized windows hang over the screen edge by the border width.
            let p = &mut *(l as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            let r = DefSubclassProc(hwnd, msg, w, l);
            p.rgrc[0].top = top + if IsZoomed(hwnd) != 0 { edge(hwnd) } else { 0 };
            r
        }
        WM_NCHITTEST => {
            let r = DefSubclassProc(hwnd, msg, w, l);
            if r != HTCLIENT as LRESULT {
                return r;
            }
            let mut p = POINT { x: (l & 0xffff) as i16 as i32, y: (l >> 16 & 0xffff) as i16 as i32 };
            let mut c: RECT = std::mem::zeroed();
            ScreenToClient(hwnd, &mut p);
            GetClientRect(hwnd, &mut c);
            let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
            part(p.x, p.y, c.right, scale, edge(hwnd), IsZoomed(hwnd) != 0) as LRESULT
        }
        WM_NCMOUSEMOVE => {
            let part = w as u32;
            set(&HOT, if is_button(part) { part } else { 0 });
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            DefSubclassProc(hwnd, msg, w, l)
        }
        WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
            set(&HOT, 0);
            set(&DOWN, 0);
            DefSubclassProc(hwnd, msg, w, l)
        }
        // Windows would draw its own old-style buttons on these, so they stop here.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(w as u32) => {
            set(&DOWN, w as u32);
            0
        }
        WM_NCLBUTTONUP if is_button(w as u32) => {
            if DOWN.load(Ordering::Relaxed) == w as u32 {
                let command = match w as u32 {
                    HTCLOSE => SC_CLOSE,
                    HTMINBUTTON => SC_MINIMIZE,
                    _ if IsZoomed(hwnd) != 0 => SC_RESTORE,
                    _ => SC_MAXIMIZE,
                };
                PostMessageW(hwnd, WM_SYSCOMMAND, command as WPARAM, 0);
            }
            set(&DOWN, 0);
            0
        }
        _ => DefSubclassProc(hwnd, msg, w, l),
    }
}

/// Draws the bar: wordmark on the left, window buttons on the right.
pub fn show(root: &mut egui::Ui, logo: &TextureHandle) {
    egui::Panel::top("titlebar").exact_size(HEIGHT).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(ui::RAIL)).show(root, |ui| {
        let r = ui.max_rect();
        let (focused, maximized) = ui.input(|i| (i.focused, i.viewport().maximized.unwrap_or(false)));
        let tint = if focused { 1.0 } else { 0.6 };
        ui::wordmark(ui, logo, Pos2::new(r.min.x + 26.0, r.center().y + 1.0), tint);

        let (hot, down) = (HOT.load(Ordering::Relaxed), DOWN.load(Ordering::Relaxed));
        let p = ui.painter();
        for (n, part) in [HTCLOSE, HTMAXBUTTON, HTMINBUTTON].into_iter().enumerate() {
            let b = Rect::from_min_size(Pos2::new(r.max.x - (n as f32 + 1.0) * BUTTON, r.min.y), Vec2::new(BUTTON, HEIGHT));
            let mut fg = if focused { ui::BONE } else { ui::MUTED };
            if hot == part {
                // Close turns the red every Windows app uses for it.
                let bg = match (part == HTCLOSE, down == part) {
                    (true, false) => Color32::from_rgb(0xc4, 0x2b, 0x1c),
                    (true, true) => Color32::from_rgb(0x9f, 0x24, 0x18),
                    (false, false) => ui::RAISED,
                    (false, true) => ui::RULE,
                };
                p.rect_filled(b, 0.0, bg);
                fg = Color32::WHITE;
            }
            let (c, s) = (b.center(), Stroke::new(1.2, fg));
            let at = |x: f32, y: f32| c + Vec2::new(x, y);
            if part == HTCLOSE {
                p.line_segment([at(-5.0, -5.0), at(5.0, 5.0)], s);
                p.line_segment([at(5.0, -5.0), at(-5.0, 5.0)], s);
            } else if part == HTMINBUTTON {
                p.line_segment([at(-5.0, 0.0), at(5.0, 0.0)], s);
            } else if maximized {
                p.rect_stroke(Rect::from_min_max(at(-5.0, -2.5), at(2.5, 5.0)), 1.0, s, StrokeKind::Middle);
                p.line(vec![at(-2.5, -2.5), at(-2.5, -5.0), at(5.0, -5.0), at(5.0, 2.5), at(2.5, 2.5)], s);
            } else {
                p.rect_stroke(Rect::from_center_size(c, Vec2::splat(10.0)), 1.0, s, StrokeKind::Middle);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_the_bar() {
        let at = |x, y| part(x, y, 1100, 1.0, 8, false);
        assert_eq!(at(1099, 20), HTCLOSE);
        assert_eq!(at(1053, 20), HTMAXBUTTON);
        assert_eq!(at(1000, 20), HTMINBUTTON);
        assert_eq!(at(300, 20), HTCAPTION, "anywhere else drags the window");
        assert_eq!(at(300, 41), HTCLIENT, "below the bar is the app");
        assert_eq!((at(300, 3), at(2, 3), at(1098, 3)), (HTTOP, HTTOPLEFT, HTTOPRIGHT), "the top edge resizes");
        assert_eq!(part(1099, 0, 1100, 1.0, 8, true), HTCLOSE, "maximized: the corner pixel closes");
        assert_eq!(part(1600, 50, 1650, 1.5, 12, false), HTCLOSE, "scales with the monitor");
    }
}
