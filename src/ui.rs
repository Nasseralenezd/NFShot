//! Shared look for the dashboard, editor and region screen: a photographer's contact
//! sheet. Darkroom blacks, bone text, amber numbers and times, and grease-pencil red that is
//! only ever used to mark what's picked. Also the icons and a few Win32 helpers.

use eframe::egui::{
    self, Align2, Color32, FontData, FontDefinitions, FontFamily, Painter, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, Role, WidgetInfo,
};

/// Window ground.
pub const BG: Color32 = Color32::from_rgb(0x1b, 0x1a, 0x18);
/// Side rail.
pub const RAIL: Color32 = Color32::from_rgb(0x12, 0x11, 0x10);
/// Film black: the ground behind a picture in the preview and editor, and labels.
pub const FILM: Color32 = Color32::from_rgb(0x06, 0x06, 0x06);
/// Buttons, active rows.
pub const RAISED: Color32 = Color32::from_rgb(0x2b, 0x29, 0x25);
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x3a, 0x37, 0x31);
/// Bone: main text and the primary button.
pub const BONE: Color32 = Color32::from_rgb(0xf2, 0xef, 0xe6);
pub const MUTED: Color32 = Color32::from_rgb(0xa8, 0xa2, 0x96);
pub const RULE: Color32 = Color32::from_rgb(0x34, 0x31, 0x2c);
/// Edge print: frame numbers, times, measurements, keyboard focus.
pub const AMBER: Color32 = Color32::from_rgb(0xe7, 0xa9, 0x3b);
/// Grease pencil: what's picked. Nothing else is this red.
pub const PENCIL: Color32 = Color32::from_rgb(0xe4, 0x37, 0x2b);
/// Error text (lighter than the pencil, so it reads at small sizes).
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x9b, 0x8a);

const SEMIBOLD: &str = "semibold";
const ANNOTATION: &str = "annotation";

/// Makes coordinates match physical pixels on every monitor. Must run first.
pub fn set_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    // SAFETY: process-wide setting, called before any window exists.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Barlow Semi Condensed for the interface, with Segoe UI behind it for scripts it
/// doesn't cover (window titles, folder names). Text drawn on shots stays Segoe UI
/// Semibold, the face `bake` saves with.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |name: &str, data: FontData| {
        fonts.font_data.insert(name.into(), data.into());
        name.to_string()
    };
    let medium = add("barlow-medium", FontData::from_static(include_bytes!("../assets/fonts/BarlowSemiCondensed-Medium.ttf")));
    let semi = add("barlow-semibold", FontData::from_static(include_bytes!("../assets/fonts/BarlowSemiCondensed-SemiBold.ttf")));
    let windows = |f: &str| std::fs::read(std::path::Path::new("C:\\Windows\\Fonts").join(f)).ok();
    let segoe = windows("segoeui.ttf").map(|b| add("segoe", FontData::from_owned(b)));
    let segoe_semi = windows("seguisb.ttf").or_else(|| windows("segoeuib.ttf")).map(|b| add("segoe-semibold", FontData::from_owned(b)));
    let family = |first: Vec<Option<String>>| -> Vec<String> { first.into_iter().flatten().chain(base.iter().cloned()).collect() };
    fonts.families.insert(FontFamily::Proportional, family(vec![Some(medium), segoe.clone()]));
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), family(vec![Some(semi), segoe_semi.clone(), segoe.clone()]));
    fonts.families.insert(FontFamily::Name(ANNOTATION.into()), family(vec![segoe_semi, segoe]));
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = RAISED;
    v.extreme_bg_color = RAIL;
    v.override_text_color = Some(BONE);
    v.selection.bg_fill = AMBER.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, BONE);
    v.text_cursor.stroke = Stroke::new(2.0, AMBER);
    v.popup_shadow = egui::Shadow::NONE;
    v.window_stroke = Stroke::new(1.0, RULE);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.expansion = 0.0;
    }
    v.widgets.inactive.bg_fill = RAISED_HOVER; // scroll bar handle
    v.widgets.hovered.bg_fill = MUTED;
    v.widgets.active.bg_fill = BONE;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.interaction.tooltip_delay = 0.35;
        s.interaction.selectable_labels = false;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.floating_allocated_width = 0.0;
        s.spacing.scroll.floating_width = 4.0;
        s.spacing.scroll.dormant_handle_opacity = 0.7;
        s.spacing.scroll.fade.strength = 0.0;
        for (style, size) in [(egui::TextStyle::Body, 15.0), (egui::TextStyle::Button, 15.0), (egui::TextStyle::Small, 13.0)] {
            s.text_styles.insert(style, regular(size));
        }
    });
}

pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn regular(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}

/// The face used for text drawn on screenshots (matches the saved image).
pub fn annotation(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(ANNOTATION.into()))
}

/// Whether Windows is set to show animations (Settings > Accessibility).
pub fn animations_on() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on: i32 = 1;
    // SAFETY: writes one BOOL into `on`.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut _, 0) };
    on != 0
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Our window's HWND, straight from eframe (enumerating the process's windows could
/// pick a hidden IME helper window instead).
pub fn own_window(frame: &eframe::Frame) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Dark frame and border colors for a window whose title bar the app draws.
pub fn color_window_frame(hwnd: isize) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let bgr = |c: Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
    for (what, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, 1), (DWMWA_CAPTION_COLOR, bgr(RAIL)), (DWMWA_BORDER_COLOR, bgr(RULE))] {
        // SAFETY: our own window; reads one u32. Windows 10 ignores the two colors.
        unsafe { DwmSetWindowAttribute(hwnd as _, what as u32, &value as *const u32 as *const _, 4) };
    }
}

/// The blue "nf" mark followed directly by "Shot", on one baseline. `at` is its left middle.
pub fn wordmark(ui: &Ui, logo: &egui::TextureHandle, at: Pos2, opacity: f32) {
    let s = logo.size_vec2();
    let h = 14.0;
    let mark = Rect::from_min_size(Pos2::new(at.x, at.y - h / 2.0), Vec2::new(h * s.x / s.y, h));
    egui::Image::new((logo.id(), mark.size())).tint(Color32::WHITE.gamma_multiply(opacity)).paint_at(ui, mark);
    let color = BONE.gamma_multiply(opacity);
    let g = ui.painter().layout_no_wrap("Shot".into(), semibold(20.0), color);
    let base = g.rows.first().and_then(|r| r.glyphs.first()).map(|gl| gl.pos.y).unwrap_or(g.size().y * 0.8);
    ui.painter().galley(Pos2::new(mark.max.x + 2.0, mark.max.y - base), g, color);
}

// ---------- pencil ----------

/// A ring drawn by hand round `r` with a grease pencil. `t` (0..1) is how much of it
/// has been drawn; `seed` makes each frame's ring slightly different but steady.
pub fn pencil_ring(p: &Painter, r: Rect, t: f32, seed: u64) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return;
    }
    // Six independent numbers in -1..1 from the seed (splitmix64).
    let mut state = seed;
    let mut hand = || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    };
    let (tilt, lean, bulge, from, over, k) = (hand(), hand(), hand(), hand(), hand(), hand() * 3.0);
    // Pushed about in points, not percent, so it stays clear of the edge print below.
    let c = r.center() + Vec2::new(1.5 * lean, 0.0);
    let half = r.size() / 2.0 + Vec2::new(6.5 + 1.5 * bulge, 7.5 - 1.5 * bulge);
    let tilt = 5.0 * tilt.signum() * (0.35 + 0.65 * tilt.abs());
    let tau = std::f32::consts::TAU;
    let point = |a: f32, turn: f32, wobble: f32| {
        // Between an ellipse and a rounded box, so it clears the frame's corners less.
        let (s, co) = a.sin_cos();
        let e = 2.0 / 2.5;
        let (x, y) = (co.signum() * co.abs().powf(e), s.signum() * s.abs().powf(e));
        let hand = 1.0 + wobble * (0.014 * (2.0 * a + k).sin() + 0.008 * (3.0 * a + k * 2.0).sin()) + (0.03 + 0.012 * over) * (turn - 0.5);
        // Tilted, and fuller on one side than the other.
        Pos2::new(c.x + half.x * x * hand + 3.0 * lean * y, c.y + half.y * y * hand + tilt * x + 2.0 * bulge * y * x)
    };
    // Starts somewhere along the top and runs past its own start, the way a hand does.
    let (start, sweep) = (-1.75 + 0.75 * from, tau * (1.07 + 0.04 * over));
    for (width, wobble, alpha) in [(4.0, 1.0, 1.0), (2.2, -0.5, 0.75)] {
        let n = (90.0 * t).ceil().max(2.0) as usize;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let u = t * i as f32 / n as f32;
                point(start + sweep * u, u, wobble)
            })
            .collect();
        p.add(Shape::line(pts, Stroke::new(width, PENCIL.gamma_multiply(alpha))));
    }
}

// ---------- controls ----------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Normal,
}

static CONTROLS: std::sync::Mutex<Option<std::collections::HashMap<String, (Rect, u64)>>> = std::sync::Mutex::new(None);

/// Interaction tests: start noting where each named control is.
pub fn remember_controls() {
    *CONTROLS.lock().expect("not poisoned") = Some(Default::default());
}

fn note(ui: &Ui, name: &str, r: Rect) {
    if let Some(m) = CONTROLS.lock().expect("not poisoned").as_mut() {
        let frame = ui.ctx().cumulative_frame_nr();
        m.retain(|_, (_, f)| *f + 1 >= frame);
        m.insert(name.to_string(), (r, frame));
    }
}

/// Where a control was on the last frame.
pub fn seen(name: &str) -> Option<Rect> {
    CONTROLS.lock().expect("not poisoned").as_ref()?.get(name).map(|(r, _)| *r)
}

pub fn focus_ring(ui: &Ui, resp: &Response, r: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 6.0, Stroke::new(2.0, AMBER), StrokeKind::Outside);
    }
}

/// The one button shape used everywhere: icon and/or label, 36 high.
pub fn button(ui: &mut Ui, icon: Option<Icon>, label: &str, kind: Kind, icon_only: bool, tip: &str) -> Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(label.into(), semibold(15.0), Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
    let w = if icon_only { 36.0 } else { 14.0 + icon_w + if icon.is_some() { 8.0 } else { 0.0 } + galley.size().x + 14.0 };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    note(ui, label, r);
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let down = enabled && resp.is_pointer_button_down_on();
    let (bg, fg) = match kind {
        _ if !enabled => (RAISED, MUTED.gamma_multiply(0.55)),
        Kind::Primary if down => (MUTED, RAIL),
        Kind::Primary if hot => (Color32::WHITE, RAIL),
        Kind::Primary => (BONE, RAIL),
        Kind::Normal if down => (RULE, BONE),
        Kind::Normal if hot => (RAISED_HOVER, BONE),
        Kind::Normal => (RAISED, BONE),
    };
    let p = ui.painter();
    p.rect_filled(r, 6.0, bg);
    if let Some(i) = icon {
        let x = if icon_only { r.center().x } else { r.min.x + 14.0 + 9.0 };
        paint_icon(p, Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(18.0)), i, fg);
    }
    if !icon_only {
        p.galley(Pos2::new(r.max.x - 14.0 - galley.size().x, r.center().y - galley.size().y / 2.0), galley, fg);
    }
    focus_ring(ui, &resp, r);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// A square tool button for the drawing toolbars; the active tool is bone.
pub fn tool_button(ui: &mut Ui, icon: Icon, active: bool, tip: &str) -> Response {
    let enabled = ui.is_enabled();
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, active, tip));
    note(ui, tip, r);
    let bg = if active {
        BONE
    } else if resp.hovered() {
        RAISED_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active {
        RAIL
    } else if enabled {
        BONE
    } else {
        MUTED.gamma_multiply(0.5)
    };
    ui.painter().rect_filled(r, 6.0, bg);
    paint_icon(ui.painter(), r.shrink(8.0), icon, fg);
    focus_ring(ui, &resp, r);
    resp.on_hover_text(tip)
}

/// A row in the side rail. Narrow rails show the icon (or `short` text) alone.
pub fn rail_item(ui: &mut Ui, icon: Icon, label: &str, short: Option<&str>, count: Option<usize>, active: bool, narrow: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
    note(ui, label, r);
    let p = ui.painter();
    if active {
        p.rect_filled(r, 6.0, RAISED);
    } else if resp.hovered() {
        p.rect_filled(r, 6.0, BG);
    }
    let fg = if active || resp.hovered() { BONE } else { lerp_color(MUTED, BONE, 0.45) };
    if narrow {
        match short {
            Some(s) => {
                p.text(r.center(), Align2::CENTER_CENTER, s, semibold(15.0), fg);
            }
            None => paint_icon(p, Rect::from_center_size(r.center(), Vec2::splat(20.0)), icon, fg),
        }
    } else {
        paint_icon(p, Rect::from_center_size(Pos2::new(r.min.x + 22.0, r.center().y), Vec2::splat(20.0)), icon, fg);
        let count_w = count.map(|n| p.text(Pos2::new(r.max.x - 12.0, r.center().y), Align2::RIGHT_CENTER, n.to_string(), regular(15.0), MUTED).width() + 20.0).unwrap_or(12.0);
        let g = elided(ui, label, if active { semibold(15.0) } else { regular(15.0) }, fg, r.width() - 44.0 - count_w);
        ui.painter().galley(Pos2::new(r.min.x + 44.0, r.center().y - g.size().y / 2.0), g, fg);
    }
    focus_ring(ui, &resp, r.shrink(2.0));
    if narrow { resp.on_hover_text(label) } else { resp }
}

/// A row in a right-click menu: icon, what it does, and the key that does the same.
pub fn menu_item(ui: &mut Ui, icon: Icon, label: &str, key: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    note(ui, &format!("menu: {label}"), r);
    if enabled && (resp.hovered() || resp.has_focus()) {
        ui.painter().rect_filled(r, 4.0, RAISED_HOVER);
    }
    let p = ui.painter();
    paint_icon(p, Rect::from_center_size(Pos2::new(r.min.x + 19.0, r.center().y), Vec2::splat(18.0)), icon, BONE);
    p.text(Pos2::new(r.min.x + 38.0, r.center().y), Align2::LEFT_CENTER, label, semibold(15.0), BONE);
    p.text(Pos2::new(r.max.x - 10.0, r.center().y), Align2::RIGHT_CENTER, key, regular(14.0), MUTED);
    focus_ring(ui, &resp, r);
    resp.clicked()
}

/// One line of text cut with "…" to fit `width`.
pub fn elided(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// An on/off switch. Returns true when it was flipped.
pub fn switch(ui: &mut Ui, label: &str, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(44.0, 24.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, label));
    note(ui, label, r);
    let t = if animations_on() { ui.ctx().animate_bool_with_time(resp.id, on, 0.15) } else { on as u8 as f32 };
    let p = ui.painter();
    p.rect_filled(r, 12.0, lerp_color(RAISED_HOVER, AMBER, t));
    p.circle_filled(Pos2::new(r.min.x + 12.0 + t * 20.0, r.center().y), 8.0, lerp_color(BONE, RAIL, t));
    focus_ring(ui, &resp, r);
    resp.clicked()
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
    Copy,
    Crop,
    Move,
    Reveal,
    Trash,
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
        Icon::Copy => {
            closed(&[(8.0, 8.0), (20.0, 8.0), (20.0, 20.0), (8.0, 20.0)]);
            line(&[(4.0, 15.0), (4.0, 4.0), (15.0, 4.0)]);
        }
        Icon::Crop => {
            line(&[(7.0, 2.0), (7.0, 17.0), (22.0, 17.0)]);
            line(&[(2.0, 7.0), (17.0, 7.0), (17.0, 22.0)]);
        }
        Icon::Move => {
            line(&[(21.0, 11.0), (21.0, 7.0), (11.0, 7.0), (9.0, 5.0), (3.0, 5.0), (3.0, 19.0), (11.0, 19.0)]);
            line(&[(13.0, 16.0), (22.0, 16.0)]);
            line(&[(18.0, 12.0), (22.0, 16.0), (18.0, 20.0)]);
        }
        Icon::Reveal => {
            line(&[(10.0, 5.0), (4.0, 5.0), (4.0, 20.0), (19.0, 20.0), (19.0, 14.0)]);
            line(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]);
            line(&[(20.0, 4.0), (11.0, 13.0)]);
        }
        Icon::Trash => {
            line(&[(4.0, 7.0), (20.0, 7.0)]);
            line(&[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)]);
            line(&[(6.0, 7.0), (7.0, 20.0), (17.0, 20.0), (18.0, 7.0)]);
            line(&[(10.5, 11.0), (10.5, 16.0)]);
            line(&[(13.5, 11.0), (13.5, 16.0)]);
        }
        Icon::Left => line(&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)]),
        Icon::Right => line(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
    }
}

