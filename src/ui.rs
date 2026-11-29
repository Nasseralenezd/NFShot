//! Shared look for the dashboard and the overlay: fonts, colours, logo, icons,
//! and a few Win32 helpers for windows.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Painter, Pos2, Rect, Stroke, Vec2};

pub const BG: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x1a);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x22, 0x22, 0x21);
pub const SURFACE: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x28);
pub const THUMB: Color32 = Color32::from_rgb(0x31, 0x31, 0x2f);
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xeb, 0xe6);
pub const TEXT2: Color32 = Color32::from_rgb(0xa9, 0xa8, 0xa2);
pub const TEXT3: Color32 = Color32::from_rgb(0x7d, 0x7c, 0x77);
pub const BORDER: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);
pub const HOVER: Color32 = Color32::from_rgba_premultiplied(15, 15, 15, 15);
pub const ACTIVE: Color32 = Color32::from_rgba_premultiplied(26, 26, 26, 26);
pub const ACCENT: Color32 = Color32::from_rgb(0x3b, 0x82, 0xf6);
pub const DANGER: Color32 = Color32::from_rgb(0xef, 0x70, 0x70);

pub const SEMIBOLD: &str = "semibold";

/// Makes coordinates match physical pixels on every monitor. Must run first.
pub fn set_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    // SAFETY: process-wide setting, called before any window exists.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Segoe UI (regular + semibold), the Windows system font, with egui's fonts as fallback.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let read = |f: &str| std::fs::read(std::path::Path::new("C:\\Windows\\Fonts").join(f)).ok();
    if let Some(bytes) = read("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    let semibold = read("seguisb.ttf").or_else(|| read("segoeuib.ttf"));
    let mut semi_family = vec![];
    if let Some(bytes) = semibold {
        fonts.font_data.insert("segoe-semibold".into(), FontData::from_owned(bytes).into());
        semi_family.push("segoe-semibold".to_string());
    }
    semi_family.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), semi_family);
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = BG;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.hyperlink_color = ACCENT;
    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.interaction.tooltip_delay = 0.4;
    });
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn regular(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

pub fn load_png(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let img = image::load_from_memory(bytes).expect("embedded image").to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    ctx.load_texture(name, color, egui::TextureOptions::LINEAR)
}

pub fn window_icon() -> egui::IconData {
    let img = image::load_from_memory(include_bytes!("../assets/logo-256.png")).expect("embedded logo").to_rgba8();
    let (w, h) = img.dimensions();
    egui::IconData { rgba: img.into_raw(), width: w, height: h }
}

/// Restores and focuses the first visible top-level window owned by `pid`.
pub fn bring_process_to_front(pid: u32) {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    struct Find {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let f = &mut *(lp as *mut Find);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == f.pid && IsWindowVisible(hwnd) != 0 {
            f.hwnd = hwnd;
            return 0;
        }
        1
    }
    let mut f = Find { pid, hwnd: std::ptr::null_mut() };
    // SAFETY: the callback only writes into `f`, which outlives the call.
    unsafe {
        EnumWindows(Some(each), &mut f as *mut Find as LPARAM);
        if !f.hwnd.is_null() {
            ShowWindow(f.hwnd, SW_RESTORE);
            SetForegroundWindow(f.hwnd);
        }
    }
}

// ---------- line icons (24-unit grid, like the old SVGs) ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Region,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Text,
    Highlight,
    Step,
    Blur,
    Pixelate,
    Undo,
    Redo,
    Check,
    Close,
    Photo,
    Gear,
    Folder,
    Left,
    Right,
}

pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - Vec2::splat(12.0 * s);
    let pt = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
    let st = Stroke::new(1.8 * s.max(0.75), color);
    let line = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::line(pts.iter().map(|&(x, y)| pt(x, y)).collect(), st));
    };
    let closed = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::closed_line(pts.iter().map(|&(x, y)| pt(x, y)).collect(), st));
    };
    let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32| {
        let pts: Vec<Pos2> = (0..40)
            .map(|i| {
                let t = i as f32 / 40.0 * std::f32::consts::TAU;
                pt(cx + rx * t.cos(), cy + ry * t.sin())
            })
            .collect();
        p.add(egui::Shape::closed_line(pts, st));
    };
    match icon {
        Icon::Region => {
            line(&[(4.0, 8.0), (4.0, 4.0), (8.0, 4.0)]);
            line(&[(16.0, 4.0), (20.0, 4.0), (20.0, 8.0)]);
            line(&[(20.0, 16.0), (20.0, 20.0), (16.0, 20.0)]);
            line(&[(8.0, 20.0), (4.0, 20.0), (4.0, 16.0)]);
        }
        Icon::Rect => closed(&[(4.0, 5.0), (20.0, 5.0), (20.0, 19.0), (4.0, 19.0)]),
        Icon::Ellipse => ellipse(12.0, 12.0, 8.5, 6.5),
        Icon::Arrow => {
            line(&[(5.0, 19.0), (19.0, 5.0)]);
            line(&[(10.0, 5.0), (19.0, 5.0), (19.0, 14.0)]);
        }
        Icon::Line => line(&[(5.0, 19.0), (19.0, 5.0)]),
        Icon::Pen => closed(&[(4.0, 20.0), (8.0, 19.0), (19.0, 8.0), (16.0, 5.0), (5.0, 16.0)]),
        Icon::Text => {
            line(&[(5.0, 7.0), (5.0, 4.0), (19.0, 4.0), (19.0, 7.0)]);
            line(&[(12.0, 4.0), (12.0, 20.0)]);
            line(&[(9.0, 20.0), (15.0, 20.0)]);
        }
        Icon::Highlight => {
            closed(&[(15.0, 4.0), (20.0, 9.0), (12.0, 17.0), (7.0, 17.0), (7.0, 12.0)]);
            line(&[(4.0, 21.0), (20.0, 21.0)]);
        }
        Icon::Step => {
            ellipse(12.0, 12.0, 8.5, 8.5);
            line(&[(10.5, 9.0), (12.5, 7.8), (12.5, 16.0)]);
        }
        Icon::Blur => {
            for i in 0..12 {
                let t0 = i as f32 / 12.0 * std::f32::consts::TAU;
                let t1 = t0 + 0.28;
                line(&[(12.0 + 8.5 * t0.cos(), 12.0 + 8.5 * t0.sin()), (12.0 + 8.5 * t1.cos(), 12.0 + 8.5 * t1.sin())]);
            }
            ellipse(12.0, 12.0, 3.5, 3.5);
        }
        Icon::Pixelate => {
            for (x, y) in [(4.0, 4.0), (15.0, 4.0), (9.5, 9.5), (4.0, 15.0), (15.0, 15.0)] {
                closed(&[(x, y), (x + 5.0, y), (x + 5.0, y + 5.0), (x, y + 5.0)]);
            }
        }
        Icon::Undo => {
            line(&[(9.0, 14.0), (4.0, 9.0), (9.0, 4.0)]);
            let arc: Vec<(f32, f32)> = std::iter::once((4.0, 9.0))
                .chain((0..=12).map(|i| {
                    let t = -std::f32::consts::FRAC_PI_2 + i as f32 / 12.0 * std::f32::consts::PI;
                    (14.0 + 6.0 * t.cos(), 15.0 + 6.0 * t.sin())
                }))
                .chain(std::iter::once((11.0, 21.0)))
                .collect();
            line(&arc);
        }
        Icon::Redo => {
            line(&[(15.0, 14.0), (20.0, 9.0), (15.0, 4.0)]);
            let arc: Vec<(f32, f32)> = std::iter::once((20.0, 9.0))
                .chain((0..=12).map(|i| {
                    let t = -std::f32::consts::FRAC_PI_2 - i as f32 / 12.0 * std::f32::consts::PI;
                    (10.0 + 6.0 * t.cos(), 15.0 + 6.0 * t.sin())
                }))
                .chain(std::iter::once((13.0, 21.0)))
                .collect();
            line(&arc);
        }
        Icon::Check => line(&[(5.0, 12.5), (9.5, 17.0), (19.0, 7.0)]),
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Photo => {
            closed(&[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0)]);
            ellipse(9.0, 10.0, 1.6, 1.6);
            line(&[(21.0, 16.0), (16.0, 11.0), (8.0, 19.0)]);
        }
        Icon::Gear => {
            ellipse(12.0, 12.0, 3.0, 3.0);
            ellipse(12.0, 12.0, 7.5, 7.5);
            for i in 0..8 {
                let t = i as f32 / 8.0 * std::f32::consts::TAU;
                line(&[(12.0 + 7.5 * t.cos(), 12.0 + 7.5 * t.sin()), (12.0 + 9.8 * t.cos(), 12.0 + 9.8 * t.sin())]);
            }
        }
        Icon::Folder => closed(&[(3.0, 7.0), (3.0, 5.0), (9.0, 5.0), (11.0, 7.0), (21.0, 7.0), (21.0, 19.0), (3.0, 19.0)]),
        Icon::Left => line(&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)]),
        Icon::Right => line(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
    }
}

/// A square icon button (toolbar / nav style). Returns the click response.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, size: f32, active: bool, color: Color32, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    let bg = if active {
        ACCENT
    } else if resp.hovered() {
        Color32::from_white_alpha(26)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8.0, bg);
    let fg = if active { Color32::WHITE } else { color };
    paint_icon(ui.painter(), rect.shrink(size * 0.24), icon, fg);
    resp.on_hover_text(tooltip)
}
