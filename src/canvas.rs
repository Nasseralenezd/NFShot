//! The drawing surface shared by the region screen and the editor: the image, what's
//! been drawn on it, pointer handling, the text box, the tools, and the magnifier.
//! Everything is stored in image pixels; `View` says how the image sits on screen.

use ab_glyph::FontArc;
use eframe::egui::{
    self, Align2, Color32, Id, Key, LayerId, Order, Pos2, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use image::RgbaImage;

use crate::bake::{self, Ann, IRect, Pt, Scale, Tool, COLORS};
use crate::ui::{self, Icon};

const DRAG_THRESHOLD: f32 = 4.0;
const LOUPE: f32 = 132.0;
const LOUPE_SPAN: f32 = 17.0; // image pixels shown across the magnifier

/// Where the image's top-left is on screen, and how many image pixels one point covers.
#[derive(Clone, Copy)]
pub struct View {
    pub origin: Pos2,
    pub f: f32,
}

impl View {
    pub fn to_img(self, p: Pos2) -> Pt {
        Pt { x: ((p.x - self.origin.x) * self.f).round(), y: ((p.y - self.origin.y) * self.f).round() }
    }
    pub fn to_scr(self, p: Pt) -> Pos2 {
        Pos2::new(self.origin.x + p.x / self.f, self.origin.y + p.y / self.f)
    }
    pub fn rect(self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.to_scr(Pt { x, y }), Vec2::new(w / self.f, h / self.f))
    }
    pub fn irect(self, r: IRect) -> Rect {
        self.rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
    }
}

pub struct Item {
    pub ann: Ann,
    tex: Option<TextureHandle>,
}

struct TextBox {
    at: Pt,
    text: String,
}

/// What a finished press with the Select tool meant.
pub enum Picked {
    Click(Pt),
    Area(IRect),
}

pub struct Canvas {
    pub frame: RgbaImage,
    pub tex: TextureHandle,
    pub font: Option<FontArc>,
    pub scale: Scale,
    pub tool: Tool,
    pub color: usize,
    pub size: usize,
    pub items: Vec<Item>,
    redo: Vec<Item>,
    drawing: Option<Ann>,
    press: Option<Pt>,
    dragging: bool,
    text: Option<TextBox>,
}

fn color_image(img: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

impl Canvas {
    pub fn new(ctx: &egui::Context, frame: RgbaImage, options: TextureOptions) -> Self {
        Canvas {
            tex: ctx.load_texture("canvas", color_image(&frame), options),
            scale: Scale::for_width(frame.width()),
            frame,
            font: bake::load_font(),
            tool: Tool::Select,
            color: 0,
            size: 1,
            items: Vec::new(),
            redo: Vec::new(),
            drawing: None,
            press: None,
            dragging: false,
            text: None,
        }
    }

    pub fn full(&self) -> IRect {
        IRect { x: 0, y: 0, w: self.frame.width(), h: self.frame.height() }
    }

    pub fn typing(&self) -> bool {
        self.text.is_some()
    }

    /// True while a shape or an area is being dragged out.
    pub fn busy(&self) -> bool {
        self.dragging || self.drawing.is_some()
    }

    pub fn anns(&self) -> Vec<Ann> {
        self.items.iter().map(|i| i.ann.clone()).collect()
    }

    pub fn push(&mut self, ctx: &egui::Context, mut ann: Ann) {
        if matches!(ann.tool, Tool::Blur | Tool::Pixelate) {
            ann.patch = bake::make_patch(&self.frame, &ann, self.scale);
            if ann.patch.is_none() {
                return;
            }
        }
        let tex = ann.patch.as_ref().map(|p| ctx.load_texture("patch", color_image(&p.img), TextureOptions::LINEAR));
        self.items.push(Item { ann, tex });
        self.redo.clear();
    }

    pub fn undo(&mut self) {
        self.redo.extend(self.items.pop());
    }

    pub fn redo(&mut self) {
        self.items.extend(self.redo.pop());
    }

    pub fn next_step(&self) -> u32 {
        self.items.iter().filter(|i| i.ann.tool == Tool::Step).count() as u32 + 1
    }

    pub fn open_text(&mut self, at: Pt, text: &str) {
        self.text = Some(TextBox { at, text: text.into() });
    }

    pub fn commit_text(&mut self, ctx: &egui::Context) {
        if let Some(tb) = self.text.take() {
            let text = tb.text.trim().to_string();
            if !text.is_empty() {
                let mut a = Ann::new(Tool::Text, tb.at, COLORS[self.color].1, self.size);
                a.text = text;
                self.push(ctx, a);
            }
        }
    }

    /// Undo/redo keys. Returns true if Escape was used up cancelling a drag.
    pub fn keys(&mut self, ctx: &egui::Context) -> bool {
        if self.typing() {
            return false;
        }
        let (esc, undo, redo) = ctx.input(|i| {
            (
                i.key_pressed(Key::Escape),
                i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(Key::Z),
                i.modifiers.ctrl && (i.key_pressed(Key::Y) || (i.modifiers.shift && i.key_pressed(Key::Z))),
            )
        });
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if esc && (self.drawing.is_some() || self.press.is_some()) {
            self.drawing = None;
            self.press = None;
            self.dragging = false;
            return true;
        }
        false
    }

    fn clamp(&self, p: Pt) -> Pt {
        Pt { x: p.x.clamp(0.0, self.frame.width() as f32), y: p.y.clamp(0.0, self.frame.height() as f32) }
    }

    fn area(&self, a: Pt, b: Pt) -> IRect {
        let (a, b) = (self.clamp(a), self.clamp(b));
        IRect { x: a.x.min(b.x) as u32, y: a.y.min(b.y) as u32, w: (a.x - b.x).abs() as u32, h: (a.y - b.y).abs() as u32 }
    }

    /// The area being dragged out with the Select tool, if any.
    pub fn dragged_area(&self, view: View, pos: Option<Pos2>) -> Option<IRect> {
        match (self.press, self.dragging, pos) {
            (Some(s), true, Some(p)) => Some(self.area(s, view.to_img(p))),
            _ => None,
        }
    }

    /// Handles drawing and selecting. `blocked` is true when the pointer is over a control.
    pub fn pointer(&mut self, ctx: &egui::Context, view: View, blocked: bool) -> Option<Picked> {
        let (pos, pressed, down, released) =
            ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
        let p = view.to_img(pos?);
        let color = COLORS[self.color].1;
        let inside = view.irect(self.full()).contains(pos?);
        if pressed && !blocked {
            if self.typing() {
                self.commit_text(ctx);
            } else if inside {
                match self.tool {
                    Tool::Select => {
                        self.press = Some(p);
                        self.dragging = false;
                    }
                    Tool::Text => self.open_text(p, ""),
                    Tool::Step => {
                        let mut a = Ann::new(Tool::Step, p, color, self.size);
                        a.n = self.next_step();
                        self.push(ctx, a);
                    }
                    t => self.drawing = Some(Ann::new(t, p, color, self.size)),
                }
            }
        }
        if down {
            if let Some(s) = self.press {
                self.dragging |= (p.x - s.x).hypot(p.y - s.y) > DRAG_THRESHOLD * view.f;
            }
            if let Some(d) = self.drawing.as_mut() {
                d.b = p;
                if d.tool == Tool::Pen {
                    let last = *d.points.last().expect("a pen line starts with a point");
                    if (p.x - last.x).hypot(p.y - last.y) >= 2.0 {
                        d.points.push(p);
                    }
                }
            }
        }
        if released {
            if let Some(a) = self.drawing.take() {
                if (a.b.x - a.a.x).abs() >= 3.0 || (a.b.y - a.a.y).abs() >= 3.0 || a.points.len() > 2 {
                    self.push(ctx, a);
                }
            }
            if let Some(s) = self.press.take() {
                if !std::mem::take(&mut self.dragging) {
                    return Some(Picked::Click(p));
                }
                let r = self.area(s, p);
                if r.w >= 4 && r.h >= 4 {
                    return Some(Picked::Area(r));
                }
            }
        }
        None
    }

    pub fn paint(&self, p: &egui::Painter, view: View) {
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        p.image(self.tex.id(), view.irect(self.full()), uv, Color32::WHITE);
        for item in &self.items {
            draw_ann(p, &item.ann, item.tex.as_ref(), self.scale, view);
        }
        if let Some(d) = &self.drawing {
            if matches!(d.tool, Tool::Blur | Tool::Pixelate) {
                let (x, y, w, h) = d.rect();
                p.rect_stroke(view.rect(x, y, w, h), 0.0, Stroke::new(2.0, ui::AMBER), StrokeKind::Middle);
            } else {
                draw_ann(p, d, None, self.scale, view);
            }
        }
    }

    /// The box for typing text onto the image. Enter keeps it, Escape drops it.
    pub fn text_box(&mut self, ctx: &egui::Context, view: View) {
        let px = self.scale.font(self.size) / view.f;
        let color = c32(COLORS[self.color].1);
        let Some(tb) = self.text.as_mut() else { return };
        let (mut commit, mut cancel) = (false, false);
        egui::Area::new(Id::unique("textbox")).order(Order::Foreground).fixed_pos(view.to_scr(tb.at)).show(ctx, |ui| {
            let frame = egui::Frame::new().stroke(Stroke::new(1.5, ui::AMBER)).fill(ui::FILM.gamma_multiply(0.35));
            let edit = egui::TextEdit::singleline(&mut tb.text).font(ui::annotation(px)).text_color(color).desired_width(280.0).frame(frame);
            let resp = ui.add(edit);
            (cancel, commit) = ui.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
            // The box opens on mouse-down, and letting go counts as a click elsewhere,
            // which takes the keyboard away. Keep it for as long as the box is open.
            if !resp.has_focus() && !cancel && !commit {
                resp.request_focus();
            }
        });
        if cancel {
            self.text = None;
        } else if commit {
            self.commit_text(ctx);
        }
    }

    /// The row of tools, colors, size and undo/redo.
    pub fn tools(&mut self, ui: &mut egui::Ui, select: (Icon, &str)) {
        ui.spacing_mut().item_spacing.x = 2.0;
        let ctx = ui.ctx().clone();
        let mut choose = None;
        if ui::tool_button(ui, select.0, self.tool == Tool::Select, select.1).clicked() {
            choose = Some(Tool::Select);
        }
        gap(ui);
        for t in Tool::DRAWING {
            if ui::tool_button(ui, tool_icon(t), self.tool == t, t.label()).clicked() {
                choose = Some(t);
            }
        }
        if let Some(t) = choose {
            self.commit_text(&ctx);
            self.tool = t;
        }
        gap(ui);
        for (i, (name, rgb)) in COLORS.iter().enumerate() {
            let on = i == self.color;
            let (r, resp) = ui.allocate_exact_size(Vec2::new(26.0, 34.0), egui::Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *name));
            let p = ui.painter();
            let swatch = Rect::from_center_size(r.center(), Vec2::splat(if on { 16.0 } else { 18.0 }));
            p.rect_filled(swatch, 3.0, c32(*rgb));
            if on {
                p.rect_stroke(swatch.expand(3.0), 5.0, Stroke::new(2.0, ui::BONE), StrokeKind::Middle);
            } else {
                p.rect_stroke(swatch, 3.0, Stroke::new(1.0, Color32::from_white_alpha(if resp.hovered() { 170 } else { 60 })), StrokeKind::Inside);
            }
            if resp.has_focus() {
                p.rect_stroke(swatch.expand(6.0), 6.0, Stroke::new(2.0, ui::AMBER), StrokeKind::Middle);
            }
            if resp.on_hover_text(*name).clicked() {
                self.color = i;
            }
        }
        let tip = ["Size: small", "Size: medium", "Size: large"][self.size];
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
        if resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(r, 6.0, ui::RAISED_HOVER);
        }
        ui.painter().circle_filled(r.center(), [3.0, 5.0, 8.0][self.size], ui::BONE);
        ui::focus_ring(ui, &resp, r);
        if resp.on_hover_text(tip).clicked() {
            self.size = (self.size + 1) % 3;
        }
        gap(ui);
        ui.add_enabled_ui(!self.items.is_empty(), |ui| {
            if ui::tool_button(ui, Icon::Undo, false, "Undo (Ctrl+Z)").clicked() {
                self.undo();
            }
        });
        ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
            if ui::tool_button(ui, Icon::Redo, false, "Redo (Ctrl+Y)").clicked() {
                self.redo();
            }
        });
    }

    /// The magnifier that follows the cursor: real pixels, a crosshair, and coordinates.
    pub fn loupe(&self, ctx: &egui::Context, view: View, pos: Pos2, bounds: Rect) {
        let p = view.to_img(pos);
        let mut lr = Rect::from_min_size(pos + Vec2::splat(24.0), Vec2::new(LOUPE, LOUPE + 22.0));
        if lr.max.x > bounds.max.x {
            lr = lr.translate(Vec2::new(-LOUPE - 48.0, 0.0));
        }
        if lr.max.y > bounds.max.y {
            lr = lr.translate(Vec2::new(0.0, -LOUPE - 70.0));
        }
        let img_r = Rect::from_min_size(lr.min, Vec2::splat(LOUPE));
        let (w, h) = (self.frame.width() as f32, self.frame.height() as f32);
        let half = (LOUPE_SPAN - 1.0) / 2.0;
        let uv = Rect::from_min_max(
            Pos2::new((p.x - half) / w, (p.y - half) / h),
            Pos2::new((p.x + half + 1.0) / w, (p.y + half + 1.0) / h),
        );
        let fg = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("loupe")));
        fg.rect_filled(lr.expand(2.0), 0.0, ui::FILM);
        fg.image(self.tex.id(), img_r, uv, Color32::WHITE);
        let cell = LOUPE / LOUPE_SPAN;
        let c = img_r.min + Vec2::splat(half * cell);
        let (cx, cy) = (c.x + cell / 2.0, c.y + cell / 2.0);
        let guide = Stroke::new(1.0, ui::AMBER.gamma_multiply(0.5));
        fg.line_segment([Pos2::new(img_r.min.x, cy), Pos2::new(img_r.max.x, cy)], guide);
        fg.line_segment([Pos2::new(cx, img_r.min.y), Pos2::new(cx, img_r.max.y)], guide);
        fg.rect_stroke(Rect::from_min_size(c, Vec2::splat(cell)), 0.0, Stroke::new(1.5, ui::AMBER), StrokeKind::Middle);
        let y = (img_r.max.y + lr.max.y) / 2.0;
        fg.text(Pos2::new(lr.center().x, y), Align2::CENTER_CENTER, format!("X {}   Y {}", p.x, p.y), ui::semibold(14.0), ui::AMBER);
    }
}

fn gap(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(11.0, 34.0), egui::Sense::hover());
    let x = r.center().x;
    ui.painter().line_segment([Pos2::new(x, r.min.y + 7.0), Pos2::new(x, r.max.y - 7.0)], Stroke::new(1.0, ui::RAISED_HOVER));
}

/// Darkens everything in `all` except `keep`.
pub fn dim_outside(p: &egui::Painter, all: Rect, keep: Rect) {
    let k = keep.intersect(all);
    for band in [
        Rect::from_min_max(all.min, Pos2::new(all.max.x, k.min.y)),
        Rect::from_min_max(Pos2::new(all.min.x, k.max.y), all.max),
        Rect::from_min_max(Pos2::new(all.min.x, k.min.y), Pos2::new(k.min.x, k.max.y)),
        Rect::from_min_max(Pos2::new(k.max.x, k.min.y), Pos2::new(all.max.x, k.max.y)),
    ] {
        if band.is_positive() {
            p.rect_filled(band, 0.0, Color32::from_black_alpha(130));
        }
    }
}

/// Amber edge print naming an area, above it when there's room.
pub fn area_label(p: &egui::Painter, all: Rect, r: Rect, label: String) {
    let g = p.layout_no_wrap(label, ui::semibold(14.0), ui::AMBER);
    let size = g.size() + Vec2::new(16.0, 6.0);
    let at = if r.min.y - size.y - 4.0 >= all.min.y { Pos2::new(r.min.x, r.min.y - size.y - 4.0) } else { r.min + Vec2::splat(6.0) };
    let lr = Rect::from_min_size(at, size);
    let lr = lr.translate(Vec2::new((all.max.x - 4.0 - lr.max.x).min(0.0), 0.0));
    p.rect_filled(lr, 0.0, ui::FILM);
    p.galley(lr.min + Vec2::new(8.0, 3.0), g, ui::AMBER);
}

fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn c32a(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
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
    view: View,
) {
    let f = view.f;
    let to_scr = |q: Pt| view.to_scr(q);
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
            p.text(c, Align2::CENTER_CENTER, a.n.to_string(), ui::annotation(rad * 1.15), c32a(bake::step_text_color(a.color)));
        }
        Tool::Text => {
            let px = scale.font(a.size) / f;
            let at = to_scr(a.a);
            let o = (px / 14.0).max(1.0);
            let outline = c32a(bake::text_outline_color(a.color));
            for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
                p.text(at + Vec2::new(dx, dy), Align2::LEFT_TOP, &a.text, ui::annotation(px), outline);
            }
            p.text(at, Align2::LEFT_TOP, &a.text, ui::annotation(px), color);
        }
        Tool::Blur | Tool::Pixelate => {
            if let (Some(patch), Some(tex)) = (&a.patch, tex) {
                let at = patch.at;
                let pr = view.irect(at);
                p.image(tex.id(), pr, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
        }
        Tool::Select => {}
    }
}

