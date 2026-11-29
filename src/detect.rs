//! Finds the windows (and the controls inside them) visible on a monitor, so the
//! region overlay can highlight whatever is under the cursor and capture it with
//! one click. Rects are in physical pixels relative to the monitor's top-left,
//! which is the same space as the captured image.

use std::ffi::c_void;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowLongW, GetWindowRect,
    GetWindowTextW, IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

const MAX_CHILDREN: usize = 400;
const MIN_SIZE: i32 = 12;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DetectedWindow {
    pub title: String,
    pub rect: Rect,
    /// Visible child controls (e.g. a browser's page area, an app's panels).
    pub children: Vec<Rect>,
}

/// Visible windows on the monitor, topmost first (Windows z-order).
pub fn on_monitor(mx: i32, my: i32, mw: i32, mh: i32) -> Vec<DetectedWindow> {
    let monitor = RECT { left: mx, top: my, right: mx + mw, bottom: my + mh };
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into the Vec we pass, which outlives the call.
    unsafe { EnumWindows(Some(collect), &mut handles as *mut Vec<HWND> as LPARAM) };

    let mut out = Vec::new();
    for hwnd in handles {
        // SAFETY: plain Win32 queries on handles Windows just gave us.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || is_cloaked(hwnd) {
                continue;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TRANSPARENT != 0 {
                continue; // click-through overlays (game/recording HUDs)
            }
            let class = class_name(hwnd);
            if class == "Progman" || class == "WorkerW" {
                continue; // the desktop; the overlay falls back to the full monitor
            }
            let Some(bounds) = frame_bounds(hwnd) else { continue };
            let title = window_text(hwnd);
            // Invisible layered windows that blanket the whole screen (overlays with
            // no title) would otherwise swallow every hover.
            if ex & WS_EX_LAYERED != 0 && title.is_empty() && covers(&bounds, &monitor) {
                continue;
            }
            let Some(clipped) = clip(&bounds, &monitor) else { continue };

            let mut kids: Vec<HWND> = Vec::new();
            EnumChildWindows(hwnd, Some(collect), &mut kids as *mut Vec<HWND> as LPARAM);
            let mut children = Vec::new();
            for child in kids.into_iter().take(MAX_CHILDREN * 2) {
                if IsWindowVisible(child) == 0 {
                    continue;
                }
                if GetWindowLongW(child, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
                    continue;
                }
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if GetWindowRect(child, &mut r) == 0 {
                    continue;
                }
                let Some(c) = clip(&r, &clipped) else { continue };
                if same(&c, &clipped) {
                    continue;
                }
                let rel = relative(&c, mx, my);
                if !children.contains(&rel) {
                    children.push(rel);
                }
                if children.len() >= MAX_CHILDREN {
                    break;
                }
            }
            out.push(DetectedWindow { title, rect: relative(&clipped, mx, my), children });
        }
    }
    out
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let v = &mut *(lparam as *mut Vec<HWND>);
    v.push(hwnd);
    1
}

unsafe fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as _,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    );
    hr == 0 && cloaked != 0
}

/// The visible frame, without the invisible resize border Windows 10/11 adds.
unsafe fn frame_bounds(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as _,
        &mut r as *mut RECT as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr == 0 || GetWindowRect(hwnd, &mut r) != 0 {
        Some(r)
    } else {
        None
    }
}

unsafe fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn clip(r: &RECT, to: &RECT) -> Option<RECT> {
    let c = RECT {
        left: r.left.max(to.left),
        top: r.top.max(to.top),
        right: r.right.min(to.right),
        bottom: r.bottom.min(to.bottom),
    };
    (c.right - c.left >= MIN_SIZE && c.bottom - c.top >= MIN_SIZE).then_some(c)
}

fn covers(r: &RECT, m: &RECT) -> bool {
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

fn same(a: &RECT, b: &RECT) -> bool {
    (a.left - b.left).abs() <= 2
        && (a.top - b.top).abs() <= 2
        && (a.right - b.right).abs() <= 2
        && (a.bottom - b.bottom).abs() <= 2
}

fn relative(r: &RECT, mx: i32, my: i32) -> Rect {
    Rect { x: r.left - mx, y: r.top - my, w: r.right - r.left, h: r.bottom - r.top }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: r, bottom: b }
    }

    #[test]
    fn clipping_and_relative_coords() {
        let mon = rect(1920, 0, 3840, 1080);
        // Window hanging off the left edge of a second monitor.
        let c = clip(&rect(1800, 100, 2400, 700), &mon).unwrap();
        assert_eq!(relative(&c, 1920, 0), Rect { x: 0, y: 100, w: 480, h: 600 });
        // Entirely on another monitor, or too small: dropped.
        assert!(clip(&rect(0, 0, 800, 600), &mon).is_none());
        assert!(clip(&rect(2000, 10, 2005, 400), &mon).is_none());
    }

    #[test]
    fn finds_windows_on_the_primary_monitor() {
        // Smoke test against the real desktop: must not crash, rects must be in bounds.
        for w in on_monitor(0, 0, 1920, 1080) {
            assert!(w.rect.x >= 0 && w.rect.y >= 0 && w.rect.w >= MIN_SIZE && w.rect.h >= MIN_SIZE);
            for c in &w.children {
                assert!(c.x >= w.rect.x && c.y >= w.rect.y);
                assert!(c.x + c.w <= w.rect.x + w.rect.w && c.y + c.h <= w.rect.y + w.rect.h);
            }
        }
    }
}
