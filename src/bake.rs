//! Annotations (arrows, text, blur, ...) and baking them into the saved image.
//! Everything is in image pixels. Blur/pixelate are computed once as "patches"
//! of real pixels, used both on screen and in the saved file, so they match.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::{imageops, Rgba, RgbaImage};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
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
}

impl Tool {
    pub const DRAWING: [Tool; 10] = [
        Tool::Rect,
        Tool::Ellipse,
        Tool::Arrow,
        Tool::Line,
        Tool::Pen,
        Tool::Text,
        Tool::Highlight,
        Tool::Step,
        Tool::Blur,
        Tool::Pixelate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select area: click a window or drag",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Arrow => "Arrow",
            Tool::Line => "Line",
            Tool::Pen => "Pen",
            Tool::Text => "Text",
            Tool::Highlight => "Highlighter",
            Tool::Step => "Step number",
            Tool::Blur => "Blur",
            Tool::Pixelate => "Pixelate",
        }
    }
}

pub const COLORS: [(&str, [u8; 3]); 6] = [
    ("Red", [0xef, 0x44, 0x44]),
    ("Yellow", [0xfa, 0xcc, 0x15]),
    ("Green", [0x22, 0xc5, 0x5e]),
    ("Blue", [0x3b, 0x82, 0xf6]),
    ("White", [0xff, 0xff, 0xff]),
    ("Black", [0x11, 0x11, 0x11]),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Blurred or pixelated pixels for an area of the frame.
#[derive(Clone)]
pub struct Patch {
    pub at: IRect,
    pub img: RgbaImage,
}

#[derive(Clone)]
pub struct Ann {
    pub tool: Tool,
    pub a: Pt,
    pub b: Pt,
    pub points: Vec<Pt>,
    pub text: String,
    pub n: u32,
    pub color: [u8; 3],
    pub size: usize,
    pub patch: Option<Patch>,
    /// Self-test only: a solid block of `color`.
    pub solid: bool,
}

impl Ann {
    pub fn new(tool: Tool, a: Pt, color: [u8; 3], size: usize) -> Self {
        Ann { tool, a, b: a, points: vec![a], text: String::new(), n: 0, color, size, patch: None, solid: false }
    }

    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let (x, y) = (self.a.x.min(self.b.x), self.a.y.min(self.b.y));
        (x, y, (self.a.x - self.b.x).abs(), (self.a.y - self.b.y).abs())
    }
}

/// Sizes scale with the capture so marks look the same on 1080p and 4K.
#[derive(Clone, Copy)]
pub struct Scale(pub f32);

impl Scale {
    pub fn for_width(w: u32) -> Self {
        Scale((w as f32 / 2560.0).max(1.0))
    }
    pub fn stroke(self, size: usize) -> f32 {
        [3.0, 5.0, 9.0][size] * self.0
    }
    pub fn font(self, size: usize) -> f32 {
        [22.0, 32.0, 48.0][size] * self.0
    }
    pub fn step_radius(self, size: usize) -> f32 {
        [14.0, 18.0, 26.0][size] * self.0
    }
    pub fn blur(self, size: usize) -> f32 {
        [6.0, 10.0, 16.0][size] * self.0
    }
    pub fn pixel(self, size: usize) -> u32 {
        ([8.0, 14.0, 22.0][size] * self.0) as u32
    }
}

fn clamp_rect(frame: &RgbaImage, x: f32, y: f32, w: f32, h: f32) -> Option<IRect> {
    let x0 = x.max(0.0) as u32;
    let y0 = y.max(0.0) as u32;
    let x1 = ((x + w).max(0.0) as u32).min(frame.width());
    let y1 = ((y + h).max(0.0) as u32).min(frame.height());
    (x1 > x0 + 1 && y1 > y0 + 1).then(|| IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Computes the blur/pixelate pixels for a finished annotation.
pub fn make_patch(frame: &RgbaImage, ann: &Ann, scale: Scale) -> Option<Patch> {
    let (x, y, w, h) = ann.rect();
    let at = clamp_rect(frame, x, y, w, h)?;
    let img = match ann.tool {
        Tool::Blur => {
            // Blur a padded area so the edges aren't darkened, then cut it back out.
            let sigma = scale.blur(ann.size);
            let pad = (sigma * 2.0) as u32;
            let px = at.x.saturating_sub(pad);
            let py = at.y.saturating_sub(pad);
            let pw = (at.x + at.w + pad).min(frame.width()) - px;
            let ph = (at.y + at.h + pad).min(frame.height()) - py;
            let area = imageops::crop_imm(frame, px, py, pw, ph).to_image();
            let blurred = imageops::fast_blur(&area, sigma);
            imageops::crop_imm(&blurred, at.x - px, at.y - py, at.w, at.h).to_image()
        }
        Tool::Pixelate => {
            let b = scale.pixel(ann.size).max(2);
            let area = imageops::crop_imm(frame, at.x, at.y, at.w, at.h).to_image();
            let small = imageops::resize(&area, at.w.div_ceil(b), at.h.div_ceil(b), imageops::FilterType::Triangle);
            let big = imageops::resize(&small, at.w.div_ceil(b) * b, at.h.div_ceil(b) * b, imageops::FilterType::Nearest);
            imageops::crop_imm(&big, 0, 0, at.w, at.h).to_image()
        }
        _ => return None,
    };
    Some(Patch { at, img })
}

/// Text font: Segoe UI Semibold (ships with Windows), shared with the overlay.
pub fn load_font() -> Option<FontArc> {
    for f in ["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf"] {
        let path = std::path::Path::new("C:\\Windows\\Fonts").join(f);
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = FontArc::try_from_vec(bytes) {
                return Some(font);
            }
        }
    }
    None
}

/// The final image: `region` of `frame` with every annotation drawn in.
pub fn bake(frame: &RgbaImage, region: IRect, anns: &[Ann], font: Option<&FontArc>) -> RgbaImage {
    let base = imageops::crop_imm(frame, region.x, region.y, region.w, region.h).to_image();
    let mut pm = Pixmap::new(region.w, region.h).expect("non-empty region");
    // Screenshots are opaque, so straight and premultiplied alpha are the same here.
    pm.data_mut().copy_from_slice(base.as_raw());
    let scale = Scale::for_width(frame.width());
    let t = Transform::from_translate(-(region.x as f32), -(region.y as f32));
    let (ox, oy) = (region.x as f32, region.y as f32);

    for a in anns {
        let color = tiny_skia::Color::from_rgba8(a.color[0], a.color[1], a.color[2], 255);
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        paint.set_color(color);
        let stroke = Stroke { width: scale.stroke(a.size), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        let (x, y, w, h) = a.rect();
        match a.tool {
            Tool::Rect if a.solid => {
                if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
                    pm.fill_rect(r, &paint, t, None);
                }
            }
            Tool::Rect => {
                if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
                    pm.stroke_path(&PathBuilder::from_rect(r), &paint, &stroke, t, None);
                }
            }
            Tool::Ellipse => {
                if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) {
                    if let Some(p) = PathBuilder::from_oval(r) {
                        pm.stroke_path(&p, &paint, &stroke, t, None);
                    }
                }
            }
            Tool::Line => {
                let mut pb = PathBuilder::new();
                pb.move_to(a.a.x, a.a.y);
                pb.line_to(a.b.x, a.b.y);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &paint, &stroke, t, None);
                }
            }
            Tool::Arrow => {
                let (shaft_end, head) = arrow_geometry(a, scale);
                let mut pb = PathBuilder::new();
                pb.move_to(a.a.x, a.a.y);
                pb.line_to(shaft_end.x, shaft_end.y);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &paint, &stroke, t, None);
                }
                let mut pb = PathBuilder::new();
                pb.move_to(head[0].x, head[0].y);
                pb.line_to(head[1].x, head[1].y);
                pb.line_to(head[2].x, head[2].y);
                pb.close();
                if let Some(p) = pb.finish() {
                    pm.fill_path(&p, &paint, FillRule::Winding, t, None);
                }
            }
            Tool::Pen => {
                let mut pb = PathBuilder::new();
                for (i, p) in a.points.iter().enumerate() {
                    if i == 0 {
                        pb.move_to(p.x, p.y);
                    } else {
                        pb.line_to(p.x, p.y);
                    }
                }
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &paint, &stroke, t, None);
                }
            }
            Tool::Highlight => {
                paint.set_color(tiny_skia::Color::from_rgba8(a.color[0], a.color[1], a.color[2], 89));
                if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
                    pm.fill_rect(r, &paint, t, None);
                }
            }
            Tool::Step => {
                let r = scale.step_radius(a.size);
                if let Some(p) = PathBuilder::from_circle(a.a.x, a.a.y, r) {
                    pm.fill_path(&p, &paint, FillRule::Winding, t, None);
                    let mut white = Paint { anti_alias: true, ..Default::default() };
                    white.set_color_rgba8(255, 255, 255, 255);
                    let ring = Stroke { width: (r / 7.0).max(2.0), ..Default::default() };
                    pm.stroke_path(&p, &white, &ring, t, None);
                }
                if let Some(font) = font {
                    let fg = step_text_color(a.color);
                    draw_text_centered(&mut pm, font, &a.n.to_string(), a.a.x - ox, a.a.y - oy, r * 1.15, fg);
                }
            }
            Tool::Text => {
                if let Some(font) = font {
                    let px = scale.font(a.size);
                    let outline = text_outline_color(a.color);
                    let o = (px / 14.0).max(1.0);
                    for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (-o, -o), (o, o), (-o, o), (o, -o)] {
                        draw_text(&mut pm, font, &a.text, a.a.x - ox + dx, a.a.y - oy + dy, px, outline);
                    }
                    draw_text(&mut pm, font, &a.text, a.a.x - ox, a.a.y - oy, px, [a.color[0], a.color[1], a.color[2], 255]);
                }
            }
            Tool::Blur | Tool::Pixelate => {
                if let Some(patch) = &a.patch {
                    blit(&mut pm, &patch.img, patch.at.x as i64 - region.x as i64, patch.at.y as i64 - region.y as i64);
                }
            }
            Tool::Select => {}
        }
    }
    RgbaImage::from_raw(region.w, region.h, pm.take()).expect("same size")
}

/// Where the arrow's line stops (so it doesn't poke through the head) and the head triangle.
pub fn arrow_geometry(a: &Ann, scale: Scale) -> (Pt, [Pt; 3]) {
    let ang = (a.b.y - a.a.y).atan2(a.b.x - a.a.x);
    let head = scale.stroke(a.size) * 3.2 + 8.0 * scale.0;
    let end = Pt { x: a.b.x - ang.cos() * head * 0.6, y: a.b.y - ang.sin() * head * 0.6 };
    let p1 = Pt { x: a.b.x - head * (ang - 0.45).cos(), y: a.b.y - head * (ang - 0.45).sin() };
    let p2 = Pt { x: a.b.x - head * (ang + 0.45).cos(), y: a.b.y - head * (ang + 0.45).sin() };
    (end, [a.b, p1, p2])
}

pub fn text_outline_color(c: [u8; 3]) -> [u8; 4] {
    if c == [0x11, 0x11, 0x11] { [255, 255, 255, 217] } else { [0, 0, 0, 179] }
}

pub fn step_text_color(c: [u8; 3]) -> [u8; 4] {
    if c == [0xff, 0xff, 0xff] || c == [0xfa, 0xcc, 0x15] { [17, 17, 17, 255] } else { [255, 255, 255, 255] }
}

fn blend(pm: &mut Pixmap, x: i64, y: i64, c: [u8; 4], coverage: f32) {
    if x < 0 || y < 0 || x >= pm.width() as i64 || y >= pm.height() as i64 {
        return;
    }
    let a = coverage.clamp(0.0, 1.0) * c[3] as f32 / 255.0;
    if a <= 0.0 {
        return;
    }
    let i = ((y as u32 * pm.width() + x as u32) * 4) as usize;
    let d = pm.data_mut();
    for k in 0..3 {
        d[i + k] = (c[k] as f32 * a + d[i + k] as f32 * (1.0 - a)).round() as u8;
    }
    d[i + 3] = 255;
}

/// Draws a line of text with its top-left at (x, y) in pixmap pixels.
pub fn draw_text(pm: &mut Pixmap, font: &FontArc, text: &str, x: f32, y: f32, px: f32, c: [u8; 4]) {
    let sf = font.as_scaled(PxScale::from(px));
    let mut pen_x = x;
    let baseline = y + sf.ascent();
    let mut prev = None;
    for ch in text.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += sf.kern(p, id);
        }
        let glyph = id.with_scale_and_position(PxScale::from(px), ab_glyph::point(pen_x, baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let b = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| blend(pm, b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, c, cov));
        }
        pen_x += sf.h_advance(id);
        prev = Some(id);
    }
}

pub fn text_width(font: &FontArc, text: &str, px: f32) -> f32 {
    let sf = font.as_scaled(PxScale::from(px));
    text.chars().map(|c| sf.h_advance(sf.glyph_id(c))).sum()
}

fn draw_text_centered(pm: &mut Pixmap, font: &FontArc, text: &str, cx: f32, cy: f32, px: f32, c: [u8; 4]) {
    let sf = font.as_scaled(PxScale::from(px));
    let w = text_width(font, text, px);
    let h = sf.ascent() - sf.descent();
    draw_text(pm, font, text, cx - w / 2.0, cy - h / 2.0, px, c);
}

fn blit(pm: &mut Pixmap, img: &RgbaImage, dx: i64, dy: i64) {
    let (pw, ph) = (pm.width() as i64, pm.height() as i64);
    let d = pm.data_mut();
    for (x, y, Rgba(px)) in img.enumerate_pixels() {
        let (tx, ty) = (dx + x as i64, dy + y as i64);
        if tx >= 0 && ty >= 0 && tx < pw && ty < ph {
            let i = ((ty * pw + tx) * 4) as usize;
            d[i..i + 4].copy_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> RgbaImage {
        // A gradient so blur/pixelate change something measurable.
        RgbaImage::from_fn(800, 600, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8, 255]))
    }

    #[test]
    fn solid_marker_lands_exactly_where_drawn() {
        let f = frame();
        let region = IRect { x: 100, y: 50, w: 400, h: 300 };
        let mut m = Ann::new(Tool::Rect, Pt { x: 140.0, y: 90.0 }, [255, 0, 255], 1);
        m.b = Pt { x: 220.0, y: 170.0 };
        m.solid = true;
        let out = bake(&f, region, &[m], None);
        assert_eq!(out.dimensions(), (400, 300));
        assert_eq!(out.get_pixel(80, 80).0, [255, 0, 255, 255], "inside the marker");
        assert_eq!(out.get_pixel(10, 10).0, f.get_pixel(110, 60).0, "outside is the untouched frame");
    }

    #[test]
    fn every_tool_bakes_without_panicking() {
        let f = frame();
        let s = Scale::for_width(f.width());
        let font = load_font();
        let mut anns = Vec::new();
        for (i, tool) in Tool::DRAWING.into_iter().enumerate() {
            let x = 20.0 + (i as f32 % 5.0) * 150.0;
            let y = 40.0 + (i / 5) as f32 * 200.0;
            let mut a = Ann::new(tool, Pt { x, y }, [0xef, 0x44, 0x44], 1);
            a.b = Pt { x: x + 120.0, y: y + 90.0 };
            a.points = vec![a.a, Pt { x: x + 60.0, y: y + 80.0 }, a.b];
            a.text = "NFShot".into();
            a.n = i as u32 + 1;
            a.patch = make_patch(&f, &a, s);
            anns.push(a);
        }
        let out = bake(&f, IRect { x: 0, y: 0, w: 800, h: 600 }, &anns, font.as_ref());
        assert_eq!(out.dimensions(), (800, 600));
        assert_ne!(out.as_raw(), f.as_raw(), "something was drawn");
    }

    #[test]
    fn saved_blur_uses_the_same_pixels_as_the_screen_patch() {
        let f = frame();
        let s = Scale::for_width(f.width());
        for tool in [Tool::Blur, Tool::Pixelate] {
            let mut a = Ann::new(tool, Pt { x: 200.0, y: 150.0 }, [0, 0, 0], 1);
            a.b = Pt { x: 360.0, y: 260.0 };
            a.patch = make_patch(&f, &a, s);
            let patch = a.patch.clone().unwrap();
            let region = IRect { x: 100, y: 100, w: 500, h: 400 };
            let out = bake(&f, region, &[a], None);
            // Every patch pixel shows up in the saved image at the same place.
            for (x, y, p) in patch.img.enumerate_pixels() {
                let got = out.get_pixel(patch.at.x + x - region.x, patch.at.y + y - region.y);
                assert_eq!(got.0, [p[0], p[1], p[2], 255]);
            }
            assert_ne!(patch.img.get_pixel(5, 5).0, f.get_pixel(205, 155).0, "{tool:?} changed the pixels");
        }
    }
}
