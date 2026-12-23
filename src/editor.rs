//! Editing a saved shot inside the dashboard: the region screen's drawing tools plus
//! crop. The original file is never changed; saving makes a new shot.

use eframe::egui::{self, Align, CursorIcon, Key, Layout, Rect, Stroke, StrokeKind, TextureOptions, Vec2};
use image::RgbaImage;

use crate::bake::{self, IRect, Tool};
use crate::canvas::{self, Canvas, Picked, View};
use crate::ui::{self, Icon, Kind};

pub struct Editor {
    pub canvas: Canvas,
    pub crop: Option<IRect>,
    title: String,
    /// Cancel was pressed once with unsaved drawing; the next press discards it.
    confirm: bool,
    pub saving: bool,
}

pub enum Outcome {
    Open,
    Close,
    Save(Box<dyn FnOnce() -> RgbaImage + Send>),
}

impl Editor {
    pub fn new(ctx: &egui::Context, img: RgbaImage, title: String) -> Self {
        Editor { canvas: Canvas::new(ctx, img, TextureOptions::LINEAR), crop: None, title, confirm: false, saving: false }
    }

    fn changed(&self) -> bool {
        self.crop.is_some() || !self.canvas.items.is_empty()
    }

    /// Called when the window is closing. With unsaved work, the first try only asks.
    pub fn may_leave(&mut self) -> bool {
        if self.saving {
            return false;
        }
        if !self.changed() && !self.canvas.typing() {
            return true;
        }
        std::mem::replace(&mut self.confirm, true)
    }

    pub fn save(&mut self, ctx: &egui::Context) -> Outcome {
        self.canvas.commit_text(ctx);
        self.saving = true;
        let c = &self.canvas;
        let (frame, region, anns, font) = (c.frame.clone(), self.crop.unwrap_or(c.full()), c.anns(), c.font.clone());
        Outcome::Save(Box::new(move || bake::bake(&frame, region, &anns, font.as_ref())))
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Outcome {
        let ctx = ui.ctx().clone();
        let mut out = Outcome::Open;
        let (mut cancel, mut save) = (false, false);

        // ---------- title row and tools ----------
        egui::Frame::new().fill(ui::RAIL).inner_margin(egui::Margin::symmetric(24, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_height(36.0);
                ui.label(egui::RichText::new("Edit").font(ui::semibold(24.0)));
                ui.label(egui::RichText::new(&self.title).color(ui::MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(self.changed() && !self.saving, |ui| {
                        let label = if self.saving { "Saving…" } else { "Save a copy" };
                        save = ui::button(ui, Some(Icon::Check), label, Kind::Primary, false, "Keeps the original and saves this as a new shot (Ctrl+S)").clicked();
                    });
                    let label = if self.confirm { "Discard changes" } else { "Cancel" };
                    cancel = ui::button(ui, None, label, Kind::Normal, false, "").clicked();
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| self.canvas.tools(ui, (Icon::Crop, "Crop: drag the part to keep")));
        });

        // ---------- the picture, fitted ----------
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, ui::FILM);
        let room = area.shrink2(Vec2::new(24.0, 20.0)).with_max_y(area.max.y - 44.0);
        let (iw, ih) = (self.canvas.frame.width() as f32, self.canvas.frame.height() as f32);
        // Never enlarge past 1:1 in physical pixels.
        let f = (iw / room.width()).max(ih / room.height()).max(ctx.pixels_per_point());
        let view = View { origin: room.center() - Vec2::new(iw, ih) / f / 2.0, f };

        let typing = self.canvas.typing();
        let used = self.canvas.keys(&ctx);
        let (esc, ctrl_s, pos) =
            ctx.input(|i| (i.key_pressed(Key::Escape), i.modifiers.ctrl && i.key_pressed(Key::S), i.pointer.latest_pos()));
        let over_picture = pos.is_some_and(|p| area.contains(p)) && !egui::Popup::is_any_open(&ctx);
        let before = self.canvas.items.len();
        match self.canvas.pointer(&ctx, view, !over_picture && !self.canvas.busy()) {
            Some(Picked::Area(r)) => self.crop = Some(r),
            Some(Picked::Click(_)) => self.crop = None,
            None => {}
        }
        if self.canvas.items.len() != before || self.canvas.busy() {
            self.confirm = false;
        }

        let p = ui.painter().with_clip_rect(area);
        self.canvas.paint(&p, view);
        let crop = self.canvas.dragged_area(view, pos).or(self.crop);
        if let Some(r) = crop {
            let sr = view.irect(r);
            canvas::dim_outside(&p, view.irect(self.canvas.full()), sr);
            p.rect_stroke(sr, 0.0, Stroke::new(2.0, ui::PENCIL), StrokeKind::Outside);
            canvas::area_label(&p, area, sr, format!("{} × {}", r.w, r.h));
        }
        let hint = match (self.canvas.tool, crop.is_some()) {
            (Tool::Select, false) => "Drag to crop, or pick a tool and draw.",
            (Tool::Select, true) => "Only the bright part is kept. Click the picture to undo the crop.",
            _ => "Your original stays as it is. Saving makes a new shot.",
        };
        let base = Rect::from_min_max(egui::pos2(area.min.x, area.max.y - 40.0), area.max);
        let (hint, color) = if self.confirm {
            ("Your changes aren't saved. Save a copy, or press Discard changes to lose them.", ui::BONE)
        } else {
            (hint, ui::MUTED)
        };
        p.text(base.center(), egui::Align2::CENTER_CENTER, hint, ui::regular(15.0), color);

        self.canvas.text_box(&ctx, view);
        if over_picture {
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }

        // ---------- leaving ----------
        if (cancel || (esc && !used && !typing)) && !self.saving {
            if self.changed() && !self.confirm {
                self.confirm = true;
            } else {
                out = Outcome::Close;
            }
        }
        if (save || (ctrl_s && self.changed())) && !self.saving {
            out = self.save(&ctx);
        }
        out
    }
}
