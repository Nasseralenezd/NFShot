//! Region screen process (`nfshot.exe --overlay <handoff.json>`): a borderless,
//! topmost window over the frozen frame. Hover marks windows and panels, click or
//! drag picks, the tools draw. The process exits after saving or cancelling, which
//! frees all of its memory.

use std::path::Path;

use eframe::egui::{self, Align2, CursorIcon, Id, Key, LayerId, Order, Stroke, StrokeKind, TextureOptions, Vec2};
use image::RgbaImage;

use crate::bake::{self, Ann, IRect, Pt, Scale, Tool, COLORS};
use crate::canvas::{self, Canvas, Picked, View};
use crate::capture::{self, Handoff};
use crate::ui::{self, Icon, Kind};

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
        viewport = viewport.with_visible(false).with_active(false).with_inner_size([handoff.width as f32, handoff.height as f32]);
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

struct Overlay {
    h: Handoff,
    canvas: Canvas,
    hwnd: isize,
    placed_frames: u32,
    ui_calls: u32,
    done: bool,
    started: std::time::Instant,
    /// Smoke test: frame counter (None in normal use), and where the pointer pretends to be.
    smoke: Option<u32>,
    smoke_pos: Option<egui::Pos2>,
}

impl Overlay {
    fn new(ctx: &egui::Context, h: Handoff, frame: RgbaImage) -> Self {
        Overlay {
            h,
            // NEAREST: the frame is shown 1:1, and the magnifier should show real pixels.
            canvas: Canvas::new(ctx, frame, TextureOptions::NEAREST),
            hwnd: 0,
            placed_frames: 0,
            ui_calls: 0,
            done: false,
            started: std::time::Instant::now(),
            smoke: None,
            smoke_pos: None,
        }
    }

    /// Keeps the window exactly over the monitor (a DPI change can resize it).
    fn place_window(&mut self, frame: &eframe::Frame) {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_SHOWWINDOW,
        };
        if self.hwnd == 0 {
            self.hwnd = ui::own_window(frame);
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

    /// The window or panel under a point, clipped to the frame, and its title.
    fn hit_test(&self, p: Pt) -> (IRect, String) {
        let full = self.canvas.full();
        for w in &self.h.windows {
            let inside = |r: &crate::detect::Rect| {
                p.x >= r.x as f32 && p.y >= r.y as f32 && p.x < (r.x + r.w) as f32 && p.y < (r.y + r.h) as f32
            };
            if !inside(&w.rect) {
                continue;
            }
            let r = w.children.iter().filter(|c| inside(c)).min_by_key(|c| c.w as i64 * c.h as i64).unwrap_or(&w.rect);
            let (x, y) = (r.x.max(0) as u32, r.y.max(0) as u32);
            let (x1, y1) = (((r.x + r.w).max(0) as u32).min(full.w), ((r.y + r.h).max(0) as u32).min(full.h));
            return (IRect { x, y, w: x1.saturating_sub(x), h: y1.saturating_sub(y) }, w.title.clone());
        }
        (full, "Full screen".into())
    }

    fn save(&mut self, ctx: &egui::Context, region: IRect) {
        if self.done || region.w < 2 || region.h < 2 {
            return;
        }
        self.canvas.commit_text(ctx);
        self.done = true;
        // Hide first so the user isn't left looking at a frozen screen while it encodes.
        if self.hwnd != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            // SAFETY: our own window.
            unsafe { ShowWindow(self.hwnd as _, SW_HIDE) };
        }
        let c = &self.canvas;
        let img = bake::bake(&c.frame, region, &c.anns(), c.font.as_ref());
        if let Err(e) = capture::finish_shot(&img) {
            eprintln!("NFShot: couldn't save: {e}");
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn cancel(&mut self, ctx: &egui::Context) {
        self.done = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let (mut save_full, mut cancel) = (false, false);
        let hint = if self.canvas.tool == Tool::Select {
            "Click a window or drag an area to save it. Enter saves the full screen."
        } else {
            "Draw first, then use Select to pick what to save. Enter saves the full screen."
        };
        egui::Area::new(Id::unique("toolbar")).order(Order::Foreground).fade_in(false).anchor(Align2::CENTER_TOP, [0.0, 16.0]).show(ctx, |ui| {
            egui::Frame::new().fill(ui::RAIL).corner_radius(8.0).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        self.canvas.tools(ui, (Icon::Region, "Select what to save"));
                        ui.add_space(10.0);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        save_full = ui::button(ui, Some(Icon::Check), "Full screen", Kind::Primary, false, "Save the whole screen (Enter)").clicked();
                        cancel = ui::button(ui, Some(Icon::Close), "Cancel", Kind::Normal, true, "Cancel (Esc)").clicked();
                    });
                    ui.add_space(-2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(hint).size(14.0).color(ui::MUTED));
                    });
                });
            });
        });
        if save_full {
            self.save(ctx, self.canvas.full());
        } else if cancel {
            self.cancel(ctx);
        }
    }

    /// Smoke test (hidden window): exercises the real drawing, text box, toolbar and
    /// save code over a few frames, with a magenta marker at a known spot.
    fn smoke_step(&mut self, ctx: &egui::Context) {
        let n = self.smoke.unwrap_or(0);
        self.smoke = Some(n + 1);
        ctx.request_repaint();
        // Hover first, then the drawing, each photographed if NFSHOT_SHOTS is set.
        if n == 0 {
            self.smoke_pos = Some(egui::pos2(self.h.width as f32 * 0.55, self.h.height as f32 * 0.6) / ctx.pixels_per_point());
        }
        let photo = match n {
            4 => Some("overlay-hover.png"),
            13 => Some("overlay-draw.png"),
            _ => None,
        };
        if let (Some(name), Some(dir)) = (photo, std::env::var_os("NFSHOT_SHOTS")) {
            let path = Path::new(&dir).join(name);
            ctx.request_screenshot(move |img| {
                let raw = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(i) = RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, raw) {
                    let _ = i.save(path);
                }
            });
        }
        let c = &mut self.canvas;
        let (w, h) = (c.frame.width(), c.frame.height());
        let mid = IRect { x: w / 4, y: h / 4, w: w / 2, h: h / 2 };
        let at = |dx: f32, dy: f32| Pt { x: mid.x as f32 + dx, y: mid.y as f32 + dy };
        match n {
            5 => {
                let mut marker = Ann::new(Tool::Rect, at(40.0, 40.0), [255, 0, 255], 1);
                marker.b = at(120.0, 120.0);
                marker.solid = true;
                c.push(ctx, marker);
                for (i, tool) in Tool::DRAWING.into_iter().enumerate().filter(|(_, t)| *t != Tool::Text) {
                    (c.color, c.size) = (i % COLORS.len(), i % 3);
                    let a0 = at(160.0 + (i % 5) as f32 * 150.0, 160.0 + (i / 5) as f32 * 200.0);
                    let mut a = Ann::new(tool, a0, COLORS[c.color].1, c.size);
                    a.b = Pt { x: a0.x + 120.0, y: a0.y + 90.0 };
                    a.points = vec![a0, Pt { x: a0.x + 60.0, y: a0.y + 80.0 }, a.b];
                    a.n = c.next_step();
                    c.push(ctx, a);
                }
            }
            8 => {
                c.tool = Tool::Text;
                c.open_text(at(160.0, 600.0), "Smoke test");
            }
            12 => c.commit_text(ctx),
            15 => {
                c.undo();
                c.redo();
                c.tool = Tool::Select;
            }
            18 => {
                eprintln!("SMOKE overlay: {n} frames, {} annotations, saving", c.items.len());
                self.save(ctx, mid);
            }
            _ => {}
        }
    }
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
        } else {
            self.smoke_step(&ctx);
        }
        if self.done {
            return;
        }
        if self.ui_calls == 1 {
            capture::trace("overlay: first frame");
        }
        let screen = ctx.content_rect();
        // The window is the monitor plus a 1 px pad on one edge; the monitor (and the
        // frozen frame) starts `pad` pixels in. One image pixel = one physical pixel.
        let f = ctx.pixels_per_point();
        let view = View { origin: screen.min + Vec2::new(self.h.pad.0 as f32 / f, self.h.pad.1 as f32 / f), f };

        let typing = self.canvas.typing();
        let used = self.canvas.keys(&ctx);
        let (esc, enter, right, pos) =
            ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter), i.pointer.secondary_clicked(), i.pointer.latest_pos()));
        let pos = self.smoke_pos.or(pos);
        if right || (esc && !used && !typing) {
            return self.cancel(&ctx);
        }
        // Enter on a focused toolbar button presses that button instead.
        if enter && !typing && ctx.memory(|m| m.focused()).is_none() {
            return self.save(&ctx, self.canvas.full());
        }

        let blocked = ctx.is_pointer_over_egui() && !self.canvas.busy();
        match self.canvas.pointer(&ctx, view, blocked) {
            Some(Picked::Area(r)) => return self.save(&ctx, r),
            Some(Picked::Click(p)) => return self.save(&ctx, self.hit_test(p).0),
            None => {}
        }

        let painter = ctx.layer_painter(LayerId::background());
        painter.rect_filled(screen, 0.0, ui::FILM);
        self.canvas.paint(&painter, view);
        let selecting = self.canvas.tool == Tool::Select && !self.canvas.typing();
        if let (true, false, Some(pos)) = (selecting, blocked, pos) {
            let (r, title) = match self.canvas.dragged_area(view, Some(pos)) {
                Some(r) => (r, String::new()),
                None => self.hit_test(view.to_img(pos)),
            };
            let sr = view.irect(r);
            canvas::dim_outside(&painter, screen, sr);
            painter.rect_stroke(sr, 0.0, Stroke::new(3.0, ui::PENCIL), StrokeKind::Inside);
            let size = format!("{} × {}", r.w, r.h);
            let name: String = title.chars().take(60).collect();
            canvas::area_label(&painter, screen, sr, if name.is_empty() { size } else { format!("{name}   {size}") });
        }
        // For exact edges while picking. With a drawing tool it would hide the drawing.
        if let (true, false, Some(pos)) = (selecting, blocked, pos) {
            self.canvas.loupe(&ctx, view, pos, screen);
        }
        // Hidden while dragging so it never covers what's being picked.
        if !self.canvas.busy() {
            self.toolbar(&ctx);
        }
        self.canvas.text_box(&ctx, view);
        ctx.set_cursor_icon(if blocked { CursorIcon::Default } else { CursorIcon::Crosshair });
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
