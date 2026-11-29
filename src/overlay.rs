//! Region overlay process (`nfshot.exe --overlay <handoff.json>`): a borderless,
//! topmost window over the frozen frame. Hover highlights windows and panels,
//! click/drag selects, the toolbar draws annotations. The process exits after
//! saving or cancelling, which frees all of its memory.

use std::path::Path;

use ab_glyph::FontArc;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Id, Key, LayerId, Order, Pos2, Rect, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};
use image::RgbaImage;

use crate::bake::{self, Ann, IRect, Pt, Scale, Tool, COLORS};
use crate::capture::{self, Handoff};
use crate::detect::Rect as WRect;
use crate::ui::{self, Icon};

const DRAG_THRESHOLD: f32 = 4.0;
const LOUPE: f32 = 132.0;
const LOUPE_SPAN: f32 = 17.0; // image pixels shown across the magnifier

pub fn run(handoff_path: &Path) -> i32 {
    let (handoff, frame) = match capture::take_handoff(handoff_path) {
        Ok(x) => {
            capture::trace("overlay: hand-off read");
            x
        }
        Err(e) => {
            eprintln!("NFShot: {e}");
            return 1;
        }
    };
    // "smoke" runs the real window code with a hidden window; other modes save
    // without any window at all.
    let smoke = capture::selftest_mode().as_deref() == Some("smoke");
    if let Some(mode) = capture::selftest_mode().filter(|_| !smoke) {
        return selftest(&mode, &handoff, &frame);
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NFShot region")
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        // Placed exactly on the monitor with SetWindowPos on the first frame.
        .with_position([-32000.0, -32000.0])
        .with_inner_size([320.0, 200.0])
        .with_icon(ui::window_icon());
    if smoke {
        viewport = viewport.with_visible(false).with_active(false);
    }
    let options = eframe::NativeOptions { viewport, run_and_return: false, ..Default::default() };
    let result = eframe::run_native(
        "NFShot region",
        options,
        Box::new(move |cc| {
            ui::setup(&cc.egui_ctx);
            let mut o = Overlay::new(&cc.egui_ctx, handoff, frame);
            o.smoke = smoke.then_some(0);
            Ok(Box::new(o))
        }),
    );
    if let Err(e) = result {
        eprintln!("NFShot: overlay failed: {e}");
        return 1;
    }
    0
}

struct Item {
    ann: Ann,
    tex: Option<TextureHandle>,
}

struct TextBox {
    at: Pt,
    text: String,
    focused: bool,
}

struct Overlay {
    h: Handoff,
    frame: RgbaImage,
    tex: TextureHandle,
    font: Option<FontArc>,
    scale: Scale,
    hwnd: isize,
    placed_frames: u32,
    ui_calls: u32,

    tool: Tool,
    color: usize,
    size: usize,
    items: Vec<Item>,
    redo: Vec<Item>,
    drawing: Option<Ann>,
    press: Option<Pt>,
    dragging: bool,
    text: Option<TextBox>,
    done: bool,
    started: std::time::Instant,
    /// Smoke test: frame counter (None in normal use).
    smoke: Option<u32>,
}

impl Overlay {
    fn new(ctx: &egui::Context, h: Handoff, frame: RgbaImage) -> Self {
        let size = [frame.width() as usize, frame.height() as usize];
        let img = egui::ColorImage::from_rgba_unmultiplied(size, frame.as_raw());
        // NEAREST: the frame is shown 1:1, and the magnifier should show real pixels.
        let tex = ctx.load_texture("frame", img, TextureOptions::NEAREST);
        let scale = Scale::for_width(frame.width());
        Overlay {
            h,
            frame,
            tex,
            font: bake::load_font(),
            scale,
            hwnd: 0,
            placed_frames: 0,
            ui_calls: 0,
            tool: Tool::Select,
            color: 0,
            size: 1,
            items: Vec::new(),
            redo: Vec::new(),
            drawing: None,
            press: None,
            dragging: false,
            text: None,
            done: false,
            started: std::time::Instant::now(),
            smoke: None,
        }
    }

    fn full(&self) -> IRect {
        IRect { x: 0, y: 0, w: self.frame.width(), h: self.frame.height() }
    }

    /// Keeps the window exactly over the monitor (a DPI change can resize it).
    fn place_window(&mut self, frame: &eframe::Frame) {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_SHOWWINDOW,
        };
        if self.hwnd == 0 {
            self.hwnd = own_window(frame);
            if self.hwnd == 0 {
                // Never leave an invisible overlay holding the background process "busy".
                if self.started.elapsed() > std::time::Duration::from_secs(3) {
                    eprintln!("NFShot: the region window couldn't be shown");
                    std::process::exit(3);
                }
                return;
            }
        }
        // Frame 1 is painted while the window is still off-screen, so when it moves onto
        // the monitor the frozen screenshot is already there (no black flash).
        if self.ui_calls < 2 || self.placed_frames > 60 {
            return;
        }
        self.placed_frames += 1;
        let (l, t, r, b) = self.h.pad;
        let (x, y) = (self.h.monitor_x - l, self.h.monitor_y - t);
        let (w, h) = (self.h.width as i32 + l + r, self.h.height as i32 + t + b);
        let hwnd = self.hwnd as windows_sys::Win32::Foundation::HWND;
        // SAFETY: our own window handle; plain Win32 positioning calls.
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut r);
            if (r.left, r.top, r.right - r.left, r.bottom - r.top) != (x, y, w, h) {
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            }
            if self.placed_frames == 1 {
                SetForegroundWindow(hwnd);
                capture::trace("overlay: shown on the monitor");
            }
        }
    }

    fn hit_test(&self, p: Pt) -> (WRect, String) {
        let inside = |r: &WRect| p.x >= r.x as f32 && p.y >= r.y as f32 && p.x < (r.x + r.w) as f32 && p.y < (r.y + r.h) as f32;
        for w in &self.h.windows {
            if !inside(&w.rect) {
                continue;
            }
            let best = w.children.iter().filter(|c| inside(c)).min_by_key(|c| c.w as i64 * c.h as i64);
            return (*best.unwrap_or(&w.rect), w.title.clone());
        }
        (WRect { x: 0, y: 0, w: self.frame.width() as i32, h: self.frame.height() as i32 }, "Full screen".into())
    }

    fn save(&mut self, ctx: &egui::Context, region: IRect) {
        if self.done || region.w < 2 || region.h < 2 {
            return;
        }
        self.commit_text(ctx);
        self.done = true;
        // Hide first so the user isn't left looking at a frozen screen while it encodes.
        if self.hwnd != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            // SAFETY: our own window.
            unsafe { ShowWindow(self.hwnd as _, SW_HIDE) };
        }
        let img = if self.items.is_empty() {
            // Nothing drawn: the original pixels, untouched.
            image::imageops::crop_imm(&self.frame, region.x, region.y, region.w, region.h).to_image()
        } else {
            let anns: Vec<Ann> = self.items.iter().map(|i| i.ann.clone()).collect();
            bake::bake(&self.frame, region, &anns, self.font.as_ref())
        };
        if let Err(e) = capture::finish_shot(&img) {
            eprintln!("NFShot: couldn't save: {e}");
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn cancel(&mut self, ctx: &egui::Context) {
        self.done = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn push(&mut self, ctx: &egui::Context, mut ann: Ann) {
        if matches!(ann.tool, Tool::Blur | Tool::Pixelate) {
            ann.patch = bake::make_patch(&self.frame, &ann, self.scale);
            if ann.patch.is_none() {
                return;
            }
        }
        let tex = ann.patch.as_ref().map(|p| {
            let img = egui::ColorImage::from_rgba_unmultiplied([p.img.width() as usize, p.img.height() as usize], p.img.as_raw());
            ctx.load_texture("patch", img, TextureOptions::NEAREST)
        });
        self.items.push(Item { ann, tex });
        self.redo.clear();
    }

    fn next_step(&self) -> u32 {
        self.items.iter().filter(|i| i.ann.tool == Tool::Step).count() as u32 + 1
    }

    fn commit_text(&mut self, ctx: &egui::Context) {
        if let Some(tb) = self.text.take() {
            let text = tb.text.trim().to_string();
            if !text.is_empty() {
                let mut a = Ann::new(Tool::Text, tb.at, COLORS[self.color].1, self.size);
                a.text = text;
                self.push(ctx, a);
            }
        }
    }
}

/// Our window's HWND, straight from eframe (enumerating the process's windows could
/// pick a hidden IME helper window instead).
fn own_window(frame: &eframe::Frame) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn c32a(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

impl eframe::App for Overlay {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.ui_calls += 1;
        if self.smoke.is_none() {
            self.place_window(frame);
        }
        if self.done {
            return;
        }
        if self.smoke.is_some() {
            self.smoke_step(&ctx);
        }
        let screen = ctx.content_rect();
        // The window is the monitor plus a 1 px pad on one edge; the monitor (and the
        // frozen frame) starts `pad` pixels in. One image pixel = one physical pixel.
        let f = ctx.pixels_per_point(); // image px per point
        let origin = screen.min + Vec2::new(self.h.pad.0 as f32 / f, self.h.pad.1 as f32 / f);
        let frame_rect = Rect::from_min_size(origin, Vec2::new(self.frame.width() as f32 / f, self.frame.height() as f32 / f));
        let to_img = |p: Pos2| Pt { x: ((p.x - origin.x) * f).round(), y: ((p.y - origin.y) * f).round() };
        let to_scr = |p: Pt| Pos2::new(origin.x + p.x / f, origin.y + p.y / f);
        if self.ui_calls == 1 {
            capture::trace("overlay: first frame");
        }
        let scr_rect = |r: WRect| Rect::from_min_size(to_scr(Pt { x: r.x as f32, y: r.y as f32 }), Vec2::new(r.w as f32 / f, r.h as f32 / f));

        // ---------- keyboard ----------
        let typing = self.text.is_some();
        if !typing {
            let (esc, enter, undo, redo) = ctx.input(|i| {
                (
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::Enter),
                    i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(Key::Z),
                    i.modifiers.ctrl && (i.key_pressed(Key::Y) || (i.modifiers.shift && i.key_pressed(Key::Z))),
                )
            });
            if esc {
                if self.drawing.take().is_none() && self.press.take().is_none() {
                    return self.cancel(&ctx);
                }
                self.dragging = false;
            }
            if enter {
                return self.save(&ctx, self.full());
            }
            if undo {
                if let Some(i) = self.items.pop() {
                    self.redo.push(i);
                }
            }
            if redo {
                if let Some(i) = self.redo.pop() {
                    self.items.push(i);
                }
            }
        }

        // ---------- pointer ----------
        let (pos, pressed, down, released, right) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.secondary_clicked(),
            )
        });
        if right {
            return self.cancel(&ctx);
        }
        let over_chrome = ctx.is_pointer_over_egui() && self.press.is_none() && self.drawing.is_none();
        let color = COLORS[self.color].1;
        if let Some(pos) = pos {
            let p = to_img(pos);
            if pressed && !over_chrome {
                if self.text.is_some() {
                    self.commit_text(&ctx);
                } else {
                    match self.tool {
                        Tool::Select => {
                            self.press = Some(p);
                            self.dragging = false;
                        }
                        Tool::Text => self.text = Some(TextBox { at: p, text: String::new(), focused: false }),
                        Tool::Step => {
                            let mut a = Ann::new(Tool::Step, p, color, self.size);
                            a.n = self.next_step();
                            self.push(&ctx, a);
                        }
                        t => self.drawing = Some(Ann::new(t, p, color, self.size)),
                    }
                }
            }
            if down {
                if let Some(start) = self.press {
                    if !self.dragging && ((p.x - start.x).hypot(p.y - start.y)) > DRAG_THRESHOLD * f {
                        self.dragging = true;
                    }
                }
                if let Some(d) = self.drawing.as_mut() {
                    d.b = p;
                    if d.tool == Tool::Pen {
                        let last = *d.points.last().unwrap();
                        if (p.x - last.x).hypot(p.y - last.y) >= 2.0 {
                            d.points.push(p);
                        }
                    }
                }
            }
            if released {
                if let Some(start) = self.press.take() {
                    let dragged = std::mem::take(&mut self.dragging);
                    let r = if dragged {
                        let (x, y) = (start.x.min(p.x), start.y.min(p.y));
                        IRect { x: x.max(0.0) as u32, y: y.max(0.0) as u32, w: (start.x - p.x).abs() as u32, h: (start.y - p.y).abs() as u32 }
                    } else {
                        let (r, _) = self.hit_test(p);
                        IRect { x: r.x.max(0) as u32, y: r.y.max(0) as u32, w: r.w.max(0) as u32, h: r.h.max(0) as u32 }
                    };
                    if r.w as f32 >= DRAG_THRESHOLD && r.h as f32 >= DRAG_THRESHOLD {
                        let r = IRect { w: r.w.min(self.frame.width() - r.x), h: r.h.min(self.frame.height() - r.y), ..r };
                        return self.save(&ctx, r);
                    }
                }
                if let Some(a) = self.drawing.take() {
                    let moved = (a.b.x - a.a.x).abs() >= 3.0 || (a.b.y - a.a.y).abs() >= 3.0 || a.points.len() > 2;
                    if moved {
                        self.push(&ctx, a);
                    }
                }
            }
        }

        // ---------- painting ----------
        let painter = ctx.layer_painter(LayerId::background());
        painter.rect_filled(screen, 0.0, Color32::BLACK);
        painter.image(self.tex.id(), frame_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        for item in &self.items {
            draw_ann(&painter, &item.ann, item.tex.as_ref(), self.scale, f, &to_scr, &scr_rect);
        }
        if let Some(d) = &self.drawing {
            if matches!(d.tool, Tool::Blur | Tool::Pixelate) {
                let (x, y, w, h) = d.rect();
                let r = Rect::from_min_size(to_scr(Pt { x, y }), Vec2::new(w / f, h / f));
                painter.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Middle);
            } else {
                draw_ann(&painter, d, None, self.scale, f, &to_scr, &scr_rect);
            }
        }

        let busy = self.dragging || self.drawing.is_some();
        if self.tool == Tool::Select && self.text.is_none() {
            if let Some(pos) = pos {
                let p = to_img(pos);
                let (r, title) = match (self.press, self.dragging) {
                    (Some(s), true) => {
                        let (x, y) = (s.x.min(p.x), s.y.min(p.y));
                        (WRect { x: x as i32, y: y as i32, w: (s.x - p.x).abs() as i32, h: (s.y - p.y).abs() as i32 }, String::new())
                    }
                    _ => self.hit_test(p),
                };
                let sr = scr_rect(r);
                let dim = Color32::from_black_alpha(115);
                for band in [
                    Rect::from_min_max(screen.min, Pos2::new(screen.max.x, sr.min.y)),
                    Rect::from_min_max(Pos2::new(screen.min.x, sr.max.y), screen.max),
                    Rect::from_min_max(Pos2::new(screen.min.x, sr.min.y), Pos2::new(sr.min.x, sr.max.y)),
                    Rect::from_min_max(Pos2::new(sr.max.x, sr.min.y), Pos2::new(screen.max.x, sr.max.y)),
                ] {
                    if band.is_positive() {
                        painter.rect_filled(band, 0.0, dim);
                    }
                }
                let outline = if self.dragging { Stroke::new(1.5, Color32::WHITE) } else { Stroke::new(2.0, ui::ACCENT) };
                painter.rect_stroke(sr, 0.0, outline, StrokeKind::Inside);
                // Title and size label above the box (or just inside it at the top edge).
                let label = if title.is_empty() { format!("{} Ã— {}", r.w, r.h) } else { format!("{title}   {} Ã— {}", r.w, r.h) };
                let galley = painter.layout_no_wrap(label, ui::regular(12.0), Color32::WHITE);
                let lp = if sr.min.y - 24.0 >= screen.min.y { Pos2::new(sr.min.x, sr.min.y - 24.0) } else { sr.min + Vec2::new(6.0, 6.0) };
                let lr = Rect::from_min_size(lp, galley.size() + Vec2::new(14.0, 6.0));
                let lr = lr.translate(Vec2::new((screen.max.x - 4.0 - lr.max.x).min(0.0), 0.0));
                painter.rect_filled(lr, 5.0, ui::ACCENT);
                painter.galley(lr.min + Vec2::new(7.0, 3.0), galley, Color32::WHITE);
            }
        }

        // Magnifier next to the cursor.
        if let Some(pos) = pos {
            if !over_chrome || busy {
                let p = to_img(pos);
                let mut lr = Rect::from_min_size(pos + Vec2::splat(24.0), Vec2::new(LOUPE, LOUPE + 20.0));
                if lr.max.x > screen.max.x {
                    lr = lr.translate(Vec2::new(-LOUPE - 48.0, 0.0));
                }
                if lr.max.y > screen.max.y {
                    lr = lr.translate(Vec2::new(0.0, -LOUPE - 68.0));
                }
                let img_r = Rect::from_min_size(lr.min, Vec2::splat(LOUPE));
                let (w, h) = (self.frame.width() as f32, self.frame.height() as f32);
                let half = (LOUPE_SPAN - 1.0) / 2.0;
                let uv = Rect::from_min_max(
                    Pos2::new((p.x - half) / w, (p.y - half) / h),
                    Pos2::new((p.x + half + 1.0) / w, (p.y + half + 1.0) / h),
                );
                let fg = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("loupe")));
                fg.rect_filled(lr.expand(1.0), 8.0, Color32::from_white_alpha(150));
                fg.rect_filled(img_r, 8.0, Color32::BLACK);
                fg.image(self.tex.id(), img_r, uv, Color32::WHITE);
                let cell = LOUPE / LOUPE_SPAN;
                let c = img_r.min + Vec2::splat(half * cell);
                fg.rect_stroke(Rect::from_min_size(c, Vec2::splat(cell)), 0.0, Stroke::new(1.5, ui::ACCENT), StrokeKind::Middle);
                let guide = Color32::from_rgba_unmultiplied(59, 130, 246, 90);
                fg.line_segment([Pos2::new(img_r.min.x, c.y + cell / 2.0), Pos2::new(img_r.max.x, c.y + cell / 2.0)], Stroke::new(1.0, guide));
                fg.line_segment([Pos2::new(c.x + cell / 2.0, img_r.min.y), Pos2::new(c.x + cell / 2.0, img_r.max.y)], Stroke::new(1.0, guide));
                let tr = Rect::from_min_max(Pos2::new(lr.min.x, img_r.max.y), lr.max);
                fg.rect_filled(tr, 0.0, Color32::from_rgb(20, 20, 20));
                fg.text(tr.center(), Align2::CENTER_CENTER, format!("X {}  Y {}", p.x, p.y), egui::FontId::monospace(11.0), Color32::WHITE);
            }
        }

        // ---------- toolbar + hint (hidden while dragging so they never cover the area) ----------
        if !busy {
            self.toolbar(&ctx);
            let hint = if self.tool == Tool::Select {
                "Click a window or drag an area to save  Â·  Enter saves full screen  Â·  Esc cancels"
            } else {
                "Draw on the screen, then choose Select to pick the area to save  Â·  Enter saves full screen"
            };
            egui::Area::new(Id::unique("hint"))
                .order(Order::Foreground)
                .anchor(Align2::CENTER_TOP, [0.0, 64.0])
                .interactable(false)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(Color32::from_black_alpha(170))
                        .corner_radius(7.0)
                        .inner_margin(egui::Margin::symmetric(12, 5))
                        .show(ui, |ui| ui.label(egui::RichText::new(hint).size(12.0).color(Color32::WHITE)));
                });
        }

        // ---------- text box ----------
        if let Some(tb) = self.text.as_mut() {
            let px = self.scale.font(self.size) / f;
            let mut commit = false;
            let mut cancel = false;
            egui::Area::new(Id::unique("textbox")).order(Order::Foreground).fixed_pos(to_scr(tb.at)).show(&ctx, |ui| {
                let edit = egui::TextEdit::singleline(&mut tb.text)
                    .font(ui::semibold(px))
                    .text_color(c32(color))
                    .desired_width(280.0)
                    .frame(egui::Frame::new().stroke(Stroke::new(1.0, Color32::from_white_alpha(180))).fill(Color32::from_black_alpha(60)));
                let resp = ui.add(edit);
                if !tb.focused {
                    resp.request_focus();
                    tb.focused = true;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                } else if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    commit = true;
                }
            });
            if cancel {
                self.text = None;
            } else if commit {
                self.commit_text(&ctx);
            }
        }

        ctx.set_cursor_icon(if over_chrome { CursorIcon::Default } else { CursorIcon::Crosshair });
    }
}

impl Overlay {
    /// Smoke test (hidden window): exercises the real drawing, text box, toolbar and
    /// save code over a few frames, with a magenta marker at a known spot.
    fn smoke_step(&mut self, ctx: &egui::Context) {
        let n = self.smoke.unwrap_or(0);
        self.smoke = Some(n + 1);
        ctx.request_repaint();
        let (w, h) = (self.frame.width(), self.frame.height());
        let mid = IRect { x: w / 4, y: h / 4, w: w / 2, h: h / 2 };
        let at = |dx: f32, dy: f32| Pt { x: mid.x as f32 + dx, y: mid.y as f32 + dy };
        match n {
            5 => {
                let mut marker = Ann::new(Tool::Rect, at(40.0, 40.0), [255, 0, 255], 1);
                marker.b = at(120.0, 120.0);
                marker.solid = true;
                self.push(ctx, marker);
                for (i, tool) in Tool::DRAWING.into_iter().enumerate() {
                    if tool == Tool::Text {
                        continue; // goes through the real text box below
                    }
                    self.color = i % COLORS.len();
                    self.size = i % 3;
                    let a0 = at(160.0 + (i % 5) as f32 * 150.0, 160.0 + (i / 5) as f32 * 200.0);
                    let mut a = Ann::new(tool, a0, COLORS[self.color].1, self.size);
                    a.b = Pt { x: a0.x + 120.0, y: a0.y + 90.0 };
                    a.points = vec![a0, Pt { x: a0.x + 60.0, y: a0.y + 80.0 }, a.b];
                    a.n = self.next_step();
                    self.push(ctx, a);
                }
            }
            8 => {
                self.tool = Tool::Text;
                self.text = Some(TextBox { at: at(160.0, 600.0), text: "Smoke test".into(), focused: false });
            }
            12 => self.commit_text(ctx),
            14 => {
                // Undo/redo round trip, then back to Select.
                if let Some(i) = self.items.pop() {
                    self.redo.push(i);
                }
                if let Some(i) = self.redo.pop() {
                    self.items.push(i);
                }
                self.tool = Tool::Select;
            }
            18 => {
                eprintln!("SMOKE overlay: {} frames, {} annotations, saving", n, self.items.len());
                self.save(ctx, mid);
            }
            _ => {}
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let mut save_full = false;
        let mut cancel = false;
        egui::Area::new(Id::unique("toolbar")).order(Order::Foreground).anchor(Align2::CENTER_TOP, [0.0, 14.0]).show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(22, 22, 22, 240))
                .stroke(Stroke::new(1.0, Color32::from_white_alpha(36)))
                .corner_radius(12.0)
                .inner_margin(egui::Margin::same(5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let fg = Color32::from_rgb(0xe5, 0xe5, 0xe5);
                        if ui::icon_button(ui, Icon::Region, 34.0, self.tool == Tool::Select, fg, Tool::Select.label()).clicked() {
                            self.commit_text(ctx);
                            self.tool = Tool::Select;
                        }
                        separator(ui);
                        for t in Tool::DRAWING {
                            if ui::icon_button(ui, tool_icon(t), 34.0, self.tool == t, fg, t.label()).clicked() {
                                self.commit_text(ctx);
                                self.tool = t;
                            }
                        }
                        separator(ui);
                        for (i, (name, rgb)) in COLORS.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(Vec2::new(28.0, 34.0), egui::Sense::click());
                            let p = ui.painter();
                            if i == self.color {
                                p.circle_stroke(r.center(), 13.0, Stroke::new(2.0, ui::ACCENT));
                                p.circle_stroke(r.center(), 11.0, Stroke::new(2.0, Color32::WHITE));
                            } else {
                                p.circle_stroke(r.center(), 11.0, Stroke::new(2.0, Color32::from_white_alpha(64)));
                            }
                            p.circle_filled(r.center(), 9.5, c32(*rgb));
                            if resp.on_hover_text(*name).clicked() {
                                self.color = i;
                            }
                        }
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 8.0, Color32::from_white_alpha(26));
                        }
                        ui.painter().circle_filled(r.center(), [3.0, 5.0, 7.0][self.size], fg);
                        if resp.on_hover_text(["Size: small", "Size: medium", "Size: large"][self.size]).clicked() {
                            self.size = (self.size + 1) % 3;
                        }
                        separator(ui);
                        if ui::icon_button(ui, Icon::Undo, 34.0, false, fg, "Undo (Ctrl+Z)").clicked() {
                            if let Some(i) = self.items.pop() {
                                self.redo.push(i);
                            }
                        }
                        if ui::icon_button(ui, Icon::Redo, 34.0, false, fg, "Redo (Ctrl+Y)").clicked() {
                            if let Some(i) = self.redo.pop() {
                                self.items.push(i);
                            }
                        }
                        separator(ui);
                        if ui::icon_button(ui, Icon::Check, 34.0, false, Color32::from_rgb(0x4a, 0xde, 0x80), "Save full screen (Enter)").clicked() {
                            save_full = true;
                        }
                        if ui::icon_button(ui, Icon::Close, 34.0, false, Color32::from_rgb(0xf8, 0x71, 0x71), "Cancel (Esc)").clicked() {
                            cancel = true;
                        }
                    });
                });
        });
        if save_full {
            self.save(ctx, self.full());
        } else if cancel {
            self.cancel(ctx);
        }
    }
}

fn separator(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(9.0, 34.0), egui::Sense::hover());
    ui.painter().line_segment([Pos2::new(r.center().x, r.min.y + 6.0), Pos2::new(r.center().x, r.max.y - 6.0)], Stroke::new(1.0, Color32::from_white_alpha(36)));
}

fn tool_icon(t: Tool) -> Icon {
    match t {
        Tool::Select => Icon::Region,
        Tool::Rect => Icon::Rect,
        Tool::Ellipse => Icon::Ellipse,
        Tool::Arrow => Icon::Arrow,
        Tool::Line => Icon::Line,
        Tool::Pen => Icon::Pen,
        Tool::Text => Icon::Text,
        Tool::Highlight => Icon::Highlight,
        Tool::Step => Icon::Step,
        Tool::Blur => Icon::Blur,
        Tool::Pixelate => Icon::Pixelate,
    }
}

/// Draws one annotation on screen (the saved image is drawn by `bake`).
fn draw_ann(
    p: &egui::Painter,
    a: &Ann,
    tex: Option<&TextureHandle>,
    scale: Scale,
    f: f32,
    to_scr: &dyn Fn(Pt) -> Pos2,
    scr_rect: &dyn Fn(WRect) -> Rect,
) {
    let color = c32(a.color);
    let stroke = Stroke::new(scale.stroke(a.size) / f, color);
    let (x, y, w, h) = a.rect();
    let r = Rect::from_min_size(to_scr(Pt { x, y }), Vec2::new(w / f, h / f));
    match a.tool {
        Tool::Rect if a.solid => {
            p.rect_filled(r, 0.0, color);
        }
        Tool::Rect => {
            p.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
        }
        Tool::Ellipse => {
            let pts: Vec<Pos2> = (0..72)
                .map(|i| {
                    let t = i as f32 / 72.0 * std::f32::consts::TAU;
                    Pos2::new(r.center().x + r.width() / 2.0 * t.cos(), r.center().y + r.height() / 2.0 * t.sin())
                })
                .collect();
            p.add(egui::Shape::closed_line(pts, stroke));
        }
        Tool::Line => {
            p.line_segment([to_scr(a.a), to_scr(a.b)], stroke);
        }
        Tool::Arrow => {
            let (end, head) = bake::arrow_geometry(a, scale);
            p.line_segment([to_scr(a.a), to_scr(end)], stroke);
            p.add(egui::Shape::convex_polygon(head.iter().map(|&q| to_scr(q)).collect(), color, Stroke::NONE));
        }
        Tool::Pen => {
            p.add(egui::Shape::line(a.points.iter().map(|&q| to_scr(q)).collect(), stroke));
        }
        Tool::Highlight => {
            p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(a.color[0], a.color[1], a.color[2], 89));
        }
        Tool::Step => {
            let rad = scale.step_radius(a.size) / f;
            let c = to_scr(a.a);
            p.circle_filled(c, rad, color);
            p.circle_stroke(c, rad, Stroke::new((rad / 7.0).max(1.5), Color32::WHITE));
            p.text(c, Align2::CENTER_CENTER, a.n.to_string(), ui::semibold(rad * 1.15), c32a(bake::step_text_color(a.color)));
        }
        Tool::Text => {
            let px = scale.font(a.size) / f;
            let at = to_scr(a.a);
            let o = (px / 14.0).max(1.0);
            let outline = c32a(bake::text_outline_color(a.color));
            for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
                p.text(at + Vec2::new(dx, dy), Align2::LEFT_TOP, &a.text, ui::semibold(px), outline);
            }
            p.text(at, Align2::LEFT_TOP, &a.text, ui::semibold(px), color);
        }
        Tool::Blur | Tool::Pixelate => {
            if let (Some(patch), Some(tex)) = (&a.patch, tex) {
                let at = patch.at;
                let pr = scr_rect(WRect { x: at.x as i32, y: at.y as i32, w: at.w as i32, h: at.h as i32 });
                p.image(tex.id(), pr, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
        }
        Tool::Select => {}
    }
}

// ---------- self-test: same saving code, no window ----------

fn selftest(mode: &str, h: &Handoff, frame: &RgbaImage) -> i32 {
    let (w, hgt) = (frame.width(), frame.height());
    let middle = IRect { x: w / 4, y: hgt / 4, w: w / 2, h: hgt / 2 };
    let (region, img) = if mode == "annotate" {
        let s = Scale::for_width(w);
        let at = |dx: f32, dy: f32, ww: f32, hh: f32, tool: Tool| {
            let mut a = Ann::new(tool, Pt { x: middle.x as f32 + dx, y: middle.y as f32 + dy }, [0xef, 0x44, 0x44], 1);
            a.b = Pt { x: a.a.x + ww, y: a.a.y + hh };
            a
        };
        let mut marker = at(40.0, 40.0, 80.0, 80.0, Tool::Rect);
        marker.solid = true;
        marker.color = [255, 0, 255];
        let mut anns = vec![
            marker,
            at(200.0, 40.0, 200.0, 120.0, Tool::Rect),
            at(200.0, 200.0, 200.0, 120.0, Tool::Ellipse),
            at(450.0, 40.0, 200.0, 150.0, Tool::Arrow),
            at(450.0, 220.0, 200.0, 0.0, Tool::Line),
            at(40.0, 350.0, 300.0, 60.0, Tool::Highlight),
        ];
        let mut pen = at(700.0, 40.0, 120.0, 0.0, Tool::Pen);
        pen.points = vec![pen.a, Pt { x: pen.a.x + 60.0, y: pen.a.y + 50.0 }, pen.b];
        anns.push(pen);
        let mut text = at(40.0, 450.0, 0.0, 0.0, Tool::Text);
        text.text = "NFShot test".into();
        anns.push(text);
        let mut step = at(700.0, 200.0, 0.0, 0.0, Tool::Step);
        step.n = 1;
        anns.push(step);
        for (dx, tool) in [(40.0, Tool::Blur), (300.0, Tool::Pixelate)] {
            let mut a = at(dx, 550.0, 200.0, 120.0, tool);
            a.patch = bake::make_patch(frame, &a, s);
            anns.push(a);
        }
        (middle, bake::bake(frame, middle, &anns, bake::load_font().as_ref()))
    } else {
        let r = h
            .windows
            .first()
            .map(|w| IRect { x: w.rect.x as u32, y: w.rect.y as u32, w: w.rect.w as u32, h: w.rect.h as u32 })
            .unwrap_or(middle);
        (r, image::imageops::crop_imm(frame, r.x, r.y, r.w, r.h).to_image())
    };
    match capture::finish_shot(&img) {
        Ok(path) => {
            eprintln!(
                "SELFTEST {mode}: {} windows detected; saved region {},{} {}x{} -> {}",
                h.windows.len(),
                region.x,
                region.y,
                region.w,
                region.h,
                path.display()
            );
            0
        }
        Err(e) => {
            eprintln!("SELFTEST {mode} failed: {e}");
            1
        }
    }
}
