//! Dashboard process (`nfshot.exe --dashboard`). Sidebar with This month,
//! Settings and History; screenshots grouped by day in a 3-column grid; a
//! full-size preview. The process exits when the window closes, freeing its
//! memory (graphics drivers don't unload otherwise).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, Id, Key, Layout, Order, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};

use crate::settings::{self, Action, HotkeyErrors, Settings};
use crate::storage::{self, MonthsResponse, ShotInfo};
use crate::ui::{self, Icon};
use crate::{capture, ipc, paths};

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

pub fn run() -> i32 {
    // Smoke test (NFSHOT_SMOKE=dashboard): the real dashboard in a hidden window.
    let smoke = std::env::var("NFSHOT_SMOKE").as_deref() == Ok("dashboard");
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NFShot")
        .with_inner_size([1100.0, 720.0])
        .with_min_inner_size([760.0, 480.0])
        .with_icon(ui::window_icon());
    if smoke {
        viewport = viewport.with_visible(false).with_active(false);
    }
    let options = eframe::NativeOptions { viewport, run_and_return: false, ..Default::default() };
    let result = eframe::run_native(
        "NFShot",
        options,
        Box::new(move |cc| {
            ui::setup(&cc.egui_ctx);
            let mut d = Dashboard::new(&cc.egui_ctx);
            d.smoke = smoke.then(|| (Instant::now(), 0));
            Ok(Box::new(d))
        }),
    );
    if let Err(e) = result {
        eprintln!("NFShot: dashboard failed: {e}");
        return 1;
    }
    0
}

// ---------- background loading (keeps the window responsive) ----------

enum Job {
    Months,
    Shots(String),
    Thumb(String, PathBuf),
    Full(String),
}

enum Loaded {
    Months(MonthsResponse),
    Shots(String, Vec<ShotInfo>),
    Image(String, Option<egui::ColorImage>),
    Full(String, Option<egui::ColorImage>),
}

fn spawn_loader(ctx: egui::Context) -> (Sender<Job>, Receiver<Loaded>) {
    let (job_tx, job_rx) = channel::<Job>();
    let (out_tx, out_rx) = channel::<Loaded>();
    std::thread::spawn(move || {
        for job in job_rx {
            let out = match job {
                Job::Months => match storage::list_months() {
                    Ok(m) => Loaded::Months(m),
                    Err(_) => continue,
                },
                Job::Shots(folder) => Loaded::Shots(folder.clone(), storage::list_shots(&folder, &paths::cache_dir()).unwrap_or_default()),
                Job::Thumb(key, path) => Loaded::Image(key, decode(&path, Some(640))),
                Job::Full(path) => Loaded::Full(path.clone(), decode(std::path::Path::new(&path), None)),
            };
            if out_tx.send(out).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (job_tx, out_rx)
}

fn decode(path: &std::path::Path, max_w: Option<u32>) -> Option<egui::ColorImage> {
    let mut img = image::open(path).ok()?.to_rgba8();
    if let Some(mw) = max_w {
        if img.width() > mw {
            let h = (img.height() as u64 * mw as u64 / img.width() as u64).max(1) as u32;
            img = image::imageops::thumbnail(&img, mw, h);
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

// ---------- state ----------

#[derive(Clone, PartialEq)]
enum View {
    Month(String),
    Settings,
}

enum Thumb {
    Loading,
    Ready(TextureHandle),
    Failed,
}

struct Recording {
    action: Action,
}

struct Dashboard {
    logo: TextureHandle,
    jobs: Sender<Job>,
    loaded: Receiver<Loaded>,

    view: View,
    months: Option<MonthsResponse>,
    shots: Vec<ShotInfo>,
    shots_folder: String,
    thumbs: HashMap<String, Thumb>,
    last_poll: Instant,
    poll_pending: bool,

    preview: Option<usize>,
    full: Option<(String, Option<TextureHandle>)>,

    settings: Settings,
    errors: HotkeyErrors,
    row_errors: HashMap<Action, String>,
    start_with_windows: bool,
    recording: Option<Recording>,

    toast: Option<(String, bool, Instant)>,
    /// Smoke test: start time and frame count (None in normal use).
    smoke: Option<(Instant, u32)>,
}

impl Dashboard {
    fn new(ctx: &egui::Context) -> Self {
        let (jobs, loaded) = spawn_loader(ctx.clone());
        let _ = jobs.send(Job::Months);
        let current = storage::month_folder_name(&Local::now());
        let _ = jobs.send(Job::Shots(current.clone()));
        let start_with_windows = autostart::is_enabled();
        autostart::repair_path_if_installed();
        Dashboard {
            logo: ui::load_png(ctx, "logo-mark", include_bytes!("../assets/logo-mark.png")),
            jobs,
            loaded,
            view: View::Month(current),
            months: None,
            shots: Vec::new(),
            shots_folder: String::new(),
            thumbs: HashMap::new(),
            last_poll: Instant::now(),
            poll_pending: true,
            preview: None,
            full: None,
            settings: settings::load(),
            errors: settings::load_hotkey_errors(),
            row_errors: HashMap::new(),
            start_with_windows,
            recording: None,
            toast: None,
            smoke: None,
        }
    }

    /// Smoke test steps: This month (thumbnails load) -> Settings -> preview -> report.
    fn smoke_step(&mut self, ctx: &egui::Context) {
        let Some((start, frames)) = self.smoke.as_mut() else { return };
        *frames += 1;
        let (t, n) = (start.elapsed().as_secs_f32(), *frames);
        ctx.request_repaint();
        // Stages by time: 0-3 s This month, 3-5 s Settings, 5-6 s This month, 6-9 s preview.
        let stage = match t {
            t if t < 3.0 => 0,
            t if t < 5.0 => 1,
            t if t < 6.0 => 2,
            t if t < 9.0 => 3,
            _ => 4,
        };
        if stage == 1 && self.view != View::Settings {
            self.view = View::Settings;
        } else if stage == 2 && self.view == View::Settings {
            self.show_month(self.current_folder());
        } else if stage == 3 && self.preview.is_none() && !self.shots.is_empty() && self.full.is_none() {
            self.open_preview(0);
        } else if stage == 4 {
            let thumbs = self.thumbs.values().filter(|t| matches!(t, Thumb::Ready(_))).count();
            let full = matches!(&self.full, Some((_, Some(_))));
            eprintln!(
                "SMOKE dashboard: {n} frames, {} shots, {thumbs} thumbnails loaded, preview loaded: {full}, months: {}",
                self.shots.len(),
                self.months.as_ref().map(|m| m.months.len()).unwrap_or(0)
            );
            std::process::exit(0);
        }
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), error, Instant::now()));
    }

    fn current_folder(&self) -> String {
        self.months.as_ref().map(|m| m.current.clone()).unwrap_or_else(|| storage::month_folder_name(&Local::now()))
    }

    fn show_month(&mut self, folder: String) {
        self.stop_recording();
        self.view = View::Month(folder.clone());
        self.preview = None;
        if self.shots_folder != folder {
            self.shots.clear();
        }
        let _ = self.jobs.send(Job::Shots(folder));
    }

    /// Picks up new screenshots (taken by the background process) and new months.
    fn poll(&mut self, ctx: &egui::Context) {
        if !self.poll_pending && self.last_poll.elapsed() > Duration::from_millis(1500) {
            self.last_poll = Instant::now();
            self.poll_pending = true;
            let _ = self.jobs.send(Job::Months);
            if let View::Month(f) = &self.view {
                let _ = self.jobs.send(Job::Shots(f.clone()));
            }
            if self.recording.is_none() {
                self.errors = settings::load_hotkey_errors();
            }
        }
        ctx.request_repaint_after(Duration::from_millis(1600));

        while let Ok(msg) = self.loaded.try_recv() {
            match msg {
                Loaded::Months(m) => {
                    // A new month started while "This month" was open: follow it.
                    if let (Some(old), View::Month(f)) = (&self.months, &self.view) {
                        if *f == old.current && m.current != old.current {
                            let next = m.current.clone();
                            self.months = Some(m);
                            self.show_month(next);
                            continue;
                        }
                    }
                    self.months = Some(m);
                }
                Loaded::Shots(folder, shots) => {
                    self.poll_pending = false;
                    if View::Month(folder.clone()) == self.view && (folder != self.shots_folder || shots != self.shots) {
                        // Drop thumbnails whose files changed (same path, new thumbnail).
                        self.shots = shots;
                        self.shots_folder = folder;
                        if let Some(i) = self.preview {
                            if i >= self.shots.len() {
                                self.preview = None;
                            }
                        }
                    }
                }
                Loaded::Image(key, img) => {
                    let t = match img {
                        Some(img) => Thumb::Ready(ctx.load_texture(&key, img, TextureOptions::LINEAR)),
                        None => Thumb::Failed,
                    };
                    self.thumbs.insert(key, t);
                }
                Loaded::Full(path, img) => {
                    if let Some((p, slot)) = self.full.as_mut() {
                        if *p == path {
                            *slot = img.map(|img| ctx.load_texture("full", img, TextureOptions::LINEAR));
                        }
                    }
                }
            }
        }
    }

    fn thumb(&mut self, shot: &ShotInfo) -> Option<TextureHandle> {
        let key = shot.thumb.clone().unwrap_or_else(|| shot.path.clone());
        match self.thumbs.get(&key) {
            Some(Thumb::Ready(t)) => Some(t.clone()),
            Some(_) => None,
            None => {
                self.thumbs.insert(key.clone(), Thumb::Loading);
                let _ = self.jobs.send(Job::Thumb(key.clone(), PathBuf::from(&key)));
                None
            }
        }
    }

    fn open_preview(&mut self, i: usize) {
        if let Some(shot) = self.shots.get(i) {
            self.preview = Some(i);
            self.full = Some((shot.path.clone(), None));
            let _ = self.jobs.send(Job::Full(shot.path.clone()));
        }
    }

    fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            ipc::send(ipc::RECORDING, "0");
        }
    }
}

impl eframe::App for Dashboard {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        ui::BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.poll(&ctx);
        self.smoke_step(&ctx);
        if let Some(rec) = &self.recording {
            let action = rec.action;
            self.record_keys(&ctx, action);
        }

        egui::Panel::left("sidebar")
            .exact_size(220.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(ui::SIDEBAR).inner_margin(egui::Margin::symmetric(10, 14)))
            .show(root, |ui| self.sidebar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui::BG).inner_margin(egui::Margin { left: 28, right: 28, top: 6, bottom: 0 }))
            .show(root, |ui| match self.view.clone() {
                View::Month(folder) => self.gallery(ui, &folder),
                View::Settings => self.settings_view(ui),
            });

        if self.preview.is_some() {
            self.preview_overlay(&ctx);
        }
        self.toast_area(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_recording();
    }
}

// ---------- sidebar ----------

fn nav_item(ui: &mut egui::Ui, icon: Icon, label: &str, count: Option<usize>, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 8.0, ui::ACTIVE);
    } else if resp.hovered() {
        p.rect_filled(rect, 8.0, ui::HOVER);
    }
    let fg = if active || resp.hovered() { ui::TEXT } else { ui::TEXT2 };
    ui::paint_icon(p, Rect::from_center_size(Pos2::new(rect.min.x + 20.0, rect.center().y), Vec2::splat(18.0)), icon, fg);
    let font = if active { ui::semibold(14.0) } else { ui::regular(14.0) };
    p.text(Pos2::new(rect.min.x + 38.0, rect.center().y), Align2::LEFT_CENTER, label, font, fg);
    if let Some(n) = count {
        p.text(Pos2::new(rect.max.x - 10.0, rect.center().y), Align2::RIGHT_CENTER, n.to_string(), ui::regular(12.0), ui::TEXT3);
    }
    resp
}

impl Dashboard {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        // Wordmark: the blue "nf" mark followed directly by "Shot".
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            let h = 14.0;
            let size = self.logo.size_vec2();
            ui.add(egui::Image::new((self.logo.id(), Vec2::new(h * size.x / size.y, h))));
            ui.label(egui::RichText::new("Shot").font(ui::semibold(15.0)).color(ui::TEXT));
        });
        ui.add_space(18.0);

        let current = self.current_folder();
        let current_count = self.months.as_ref().and_then(|m| m.months.iter().find(|x| x.folder == current)).map(|m| m.count);
        let on_current = self.view == View::Month(current.clone());
        if nav_item(ui, Icon::Photo, "This month", current_count, on_current).clicked() {
            self.show_month(current.clone());
        }
        if nav_item(ui, Icon::Gear, "Settings", None, self.view == View::Settings).clicked() {
            self.view = View::Settings;
            self.preview = None;
            self.settings = settings::load();
            self.errors = settings::load_hotkey_errors();
            self.start_with_windows = autostart::is_enabled();
        }

        ui.add_space(14.0);
        ui.label(egui::RichText::new("   History").size(12.0).color(ui::TEXT3));
        ui.add_space(2.0);

        let footer = 46.0;
        let history_h = (ui.available_height() - footer).max(40.0);
        egui::ScrollArea::vertical().max_height(history_h).auto_shrink([false, false]).show(ui, |ui| {
            let old: Vec<_> = self
                .months
                .as_ref()
                .map(|m| m.months.iter().filter(|x| x.folder != m.current).cloned().collect())
                .unwrap_or_default();
            if old.is_empty() {
                ui.label(egui::RichText::new("   Older months show up here").size(12.0).color(ui::TEXT3));
            }
            for m in old {
                let active = self.view == View::Month(m.folder.clone());
                let resp = nav_item(ui, Icon::Folder, &m.folder, Some(m.count), active);
                if resp.on_hover_text(format!("{} {}", MONTHS[(m.month as usize).saturating_sub(1)], m.year)).clicked() {
                    self.show_month(m.folder.clone());
                }
            }
        });

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if nav_item(ui, Icon::Folder, "Open NFShot folder", None, false).clicked() {
                if let Ok(root) = storage::root() {
                    let _ = std::fs::create_dir_all(&root);
                    shell::open(&root);
                }
            }
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.0), Sense::hover());
            ui.painter().line_segment([Pos2::new(r.min.x, r.center().y), Pos2::new(r.max.x, r.center().y)], Stroke::new(1.0, ui::BORDER));
        });
    }
}

// ---------- gallery ----------

fn day_label(date: &str) -> (String, String) {
    let Ok(d) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else { return (date.to_string(), String::new()) };
    let today = Local::now().date_naive();
    let pretty = format!("{} {}", d.day(), &MONTHS[d.month0() as usize][..3]);
    let name = match (today - d).num_days() {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => d.format("%A").to_string(),
    };
    (name, pretty)
}

impl Dashboard {
    fn gallery(&mut self, ui: &mut egui::Ui, folder: &str) {
        let is_current = Some(folder.to_string()) == self.months.as_ref().map(|m| m.current.clone());
        if self.shots.is_empty() || self.shots_folder != folder {
            if self.shots_folder != folder {
                ui.add_space(80.0);
                ui.vertical_centered(|ui| ui.label(egui::RichText::new("Loadingâ€¦").color(ui::TEXT3)));
                return;
            }
            self.empty_state(ui, is_current);
            return;
        }

        let shots = self.shots.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let mut i = 0;
            while i < shots.len() {
                let date = shots[i].date.clone();
                let group: Vec<usize> = (i..shots.len()).take_while(|&j| shots[j].date == date).collect();
                i += group.len();

                // Day header: "Today  29 Nov Â· 6" with a rule to the right.
                ui.add_space(18.0);
                let (name, pretty) = day_label(&date);
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
                let p = ui.painter();
                let x1 = p.text(Pos2::new(r.min.x, r.center().y), Align2::LEFT_CENTER, &name, ui::semibold(13.0), ui::TEXT).max.x;
                let x2 = p.text(Pos2::new(x1 + 10.0, r.center().y), Align2::LEFT_CENTER, &pretty, ui::regular(13.0), ui::TEXT2).max.x;
                let x3 = p.text(Pos2::new(x2 + 8.0, r.center().y), Align2::LEFT_CENTER, format!("Â· {}", group.len()), ui::regular(13.0), ui::TEXT3).max.x;
                p.line_segment([Pos2::new(x3 + 12.0, r.center().y), Pos2::new(r.max.x, r.center().y)], Stroke::new(1.0, ui::BORDER));
                ui.add_space(8.0);

                // 3-column grid, 16:10 cells.
                let gap = 14.0;
                let w = ((ui.available_width() - gap * 2.0) / 3.0).floor();
                let h = (w * 10.0 / 16.0).floor();
                for row in group.chunks(3) {
                    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
                    for (c, &idx) in row.iter().enumerate() {
                        let cell = Rect::from_min_size(Pos2::new(row_rect.min.x + c as f32 * (w + gap), row_rect.min.y), Vec2::new(w, h));
                        if self.shot_cell(ui, cell, idx, &shots[idx]) {
                            self.open_preview(idx);
                        }
                    }
                    ui.add_space(gap);
                }
            }
            ui.add_space(24.0);
        });
    }

    /// Draws one thumbnail; returns true when clicked.
    fn shot_cell(&mut self, ui: &mut egui::Ui, cell: Rect, idx: usize, shot: &ShotInfo) -> bool {
        let resp = ui.interact(cell, Id::unique(("shot", idx, &shot.path)), Sense::click()).on_hover_text(&shot.name);
        if !ui.is_rect_visible(cell) {
            return false;
        }
        let p = ui.painter();
        p.rect_filled(cell, 10.0, ui::THUMB);
        if let Some(tex) = self.thumb(shot) {
            // "Cover": crop the middle so every cell is filled.
            let ts = tex.size_vec2();
            let (ta, ca) = (ts.x / ts.y, cell.width() / cell.height());
            let uv = if ta > ca {
                let u = ca / ta;
                Rect::from_min_max(Pos2::new((1.0 - u) / 2.0, 0.0), Pos2::new((1.0 + u) / 2.0, 1.0))
            } else {
                let v = ta / ca;
                Rect::from_min_max(Pos2::new(0.0, (1.0 - v) / 2.0), Pos2::new(1.0, (1.0 + v) / 2.0))
            };
            egui::Image::new((tex.id(), cell.size())).uv(uv).corner_radius(10.0).paint_at(ui, cell);
        }
        let p = ui.painter();
        p.rect_stroke(cell, 10.0, Stroke::new(1.0, if resp.hovered() { ui::ACCENT } else { ui::BORDER }), StrokeKind::Inside);
        let galley = p.layout_no_wrap(shot.time.clone(), ui::regular(12.0), Color32::WHITE);
        let badge = Rect::from_min_size(cell.max - galley.size() - Vec2::new(22.0, 16.0), galley.size() + Vec2::new(14.0, 6.0));
        p.rect_filled(badge, 6.0, Color32::from_black_alpha(140));
        p.galley(badge.min + Vec2::new(7.0, 3.0), galley, Color32::WHITE);
        resp.clicked()
    }

    fn empty_state(&self, ui: &mut egui::Ui, is_current: bool) {
        ui.add_space(90.0);
        ui.vertical_centered(|ui| {
            let title = if is_current { "Take your first screenshot this month" } else { "No screenshots in this month" };
            ui.label(egui::RichText::new(title).font(ui::semibold(17.0)).color(ui::TEXT));
            ui.add_space(4.0);
            let body = if is_current {
                "Use one of your shortcuts or the tray menu. Screenshots are saved here automatically."
            } else {
                "This folder is empty."
            };
            ui.label(egui::RichText::new(body).color(ui::TEXT2));
            if is_current {
                ui.add_space(16.0);
                for a in Action::ALL {
                    ui.horizontal(|ui| {
                        let total = 300.0;
                        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                        ui.allocate_ui(Vec2::new(total, 26.0), |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(a.label()).color(ui::TEXT));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| key_chips(ui, self.settings.shortcut(a)));
                            });
                        });
                    });
                }
            }
        });
    }
}

// ---------- preview ----------

impl Dashboard {
    fn preview_overlay(&mut self, ctx: &egui::Context) {
        let Some(i) = self.preview else { return };
        let Some(shot) = self.shots.get(i).cloned() else {
            self.preview = None;
            return;
        };
        let (esc, left, right) = ctx.input(|inp| (inp.key_pressed(Key::Escape), inp.key_pressed(Key::ArrowLeft), inp.key_pressed(Key::ArrowRight)));
        if esc {
            self.preview = None;
            self.full = None;
            return;
        }
        if left && i > 0 {
            return self.open_preview(i - 1);
        }
        if right && i + 1 < self.shots.len() {
            return self.open_preview(i + 1);
        }

        let screen = ctx.content_rect();
        let mut close = false;
        let mut go: Option<usize> = None;
        egui::Area::new(Id::unique("preview")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (bg, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(bg, 0.0, Color32::from_rgba_unmultiplied(10, 10, 10, 235));

            // Image, fitted below the top bar.
            let area = Rect::from_min_max(bg.min + Vec2::new(70.0, 64.0), bg.max - Vec2::new(70.0, 36.0));
            let mut img_rect = Rect::NOTHING;
            if let Some((_, Some(tex))) = &self.full {
                let s = tex.size_vec2();
                let k = (area.width() / s.x).min(area.height() / s.y).min(1.0);
                img_rect = Rect::from_center_size(area.center(), s * k);
                egui::Image::new((tex.id(), img_rect.size())).corner_radius(6.0).paint_at(ui, img_rect);
            } else {
                ui.painter().text(area.center(), Align2::CENTER_CENTER, "Loadingâ€¦", ui::regular(14.0), ui::TEXT3);
            }
            if bg_resp.clicked() && !img_rect.contains(ctx.input(|i| i.pointer.interact_pos()).unwrap_or_default()) {
                close = true;
            }

            // Top bar: date and time, actions, close.
            let bar = Rect::from_min_size(bg.min + Vec2::new(16.0, 12.0), Vec2::new(bg.width() - 32.0, 36.0));
            let (name, pretty) = day_label(&shot.date);
            ui.painter().text(Pos2::new(bar.min.x, bar.center().y), Align2::LEFT_CENTER, format!("{name}, {pretty} Â· {}", shot.time), ui::regular(14.0), Color32::from_gray(235));
            let mut x = bar.max.x;
            let mut button = |ui: &mut egui::Ui, label: &str, w: f32| -> bool {
                x -= w;
                let r = Rect::from_min_size(Pos2::new(x, bar.min.y), Vec2::new(w, 34.0));
                x -= 8.0;
                ui.put(r, egui::Button::new(egui::RichText::new(label).color(Color32::from_gray(235))).corner_radius(8.0).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0, Color32::from_white_alpha(50)))).clicked()
            };
            if button(ui, "Close", 70.0) {
                close = true;
            }
            if button(ui, "Open", 70.0) {
                shell::open(std::path::Path::new(&shot.path));
            }
            if button(ui, "Show in folder", 120.0) {
                shell::reveal(&shot.path);
            }
            if button(ui, "Copy", 70.0) {
                match image::open(&shot.path).map(|i| i.to_rgba8()) {
                    Ok(img) => match capture::copy_to_clipboard(&img) {
                        Ok(()) => self.toast("Copied to clipboard", false),
                        Err(e) => self.toast(e, true),
                    },
                    Err(e) => self.toast(e.to_string(), true),
                }
            }

            // Previous / next.
            let nav = |ui: &mut egui::Ui, icon: Icon, x: f32, id: &str| -> bool {
                let r = Rect::from_center_size(Pos2::new(x, bg.center().y), Vec2::new(44.0, 64.0));
                let resp = ui.interact(r, Id::unique(("nav", id)), Sense::click());
                ui.painter().rect_filled(r, 10.0, Color32::from_white_alpha(if resp.hovered() { 36 } else { 16 }));
                ui::paint_icon(ui.painter(), r.shrink2(Vec2::new(10.0, 20.0)), icon, Color32::from_gray(235));
                resp.clicked()
            };
            if i > 0 && nav(ui, Icon::Left, bg.min.x + 38.0, "prev") {
                go = Some(i - 1);
            }
            if i + 1 < self.shots.len() && nav(ui, Icon::Right, bg.max.x - 38.0, "next") {
                go = Some(i + 1);
            }
        });
        if close {
            self.preview = None;
            self.full = None;
        } else if let Some(j) = go {
            self.open_preview(j);
        }
    }
}

// ---------- settings ----------

fn pretty_key(k: &str) -> String {
    if let Some(l) = k.strip_prefix("Key") {
        if l.len() == 1 {
            return l.to_string();
        }
    }
    if let Some(d) = k.strip_prefix("Digit") {
        return d.to_string();
    }
    if let Some(d) = k.strip_prefix("Numpad") {
        return format!("Num {d}");
    }
    match k {
        "Control" => "Ctrl",
        "Super" | "Meta" => "Win",
        "PrintScreen" => "PrtSc",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "Backquote" => "`",
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Backslash" => "\\",
        other => other,
    }
    .to_string()
}

fn key_chips(ui: &mut egui::Ui, keys: &str) {
    // Right-to-left layouts add in reverse, so reverse to read left-to-right.
    let parts: Vec<String> = keys.split('+').map(pretty_key).collect();
    let rtl = ui.layout().prefer_right_to_left();
    let order: Vec<&String> = if rtl { parts.iter().rev().collect() } else { parts.iter().collect() };
    for k in order {
        egui::Frame::new()
            .fill(ui::BG)
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(40)))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| ui.label(egui::RichText::new(k).monospace().size(12.0).color(ui::TEXT)));
    }
}

/// egui key -> the stored code name ("KeyA", "Digit1", "F5", ...).
fn key_code(k: Key) -> Option<String> {
    let name = format!("{k:?}");
    if name.len() == 1 && name.chars().all(|c| c.is_ascii_uppercase()) {
        return Some(format!("Key{name}"));
    }
    if let Some(d) = name.strip_prefix("Num") {
        if d.len() == 1 {
            return Some(format!("Digit{d}"));
        }
    }
    if name.starts_with('F') && name[1..].parse::<u8>().is_ok() {
        return Some(name);
    }
    let mapped = match k {
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => return Some(name),
        Key::Space | Key::Tab | Key::Enter | Key::Backspace | Key::Insert | Key::Delete | Key::Home | Key::End | Key::PageUp | Key::PageDown => return Some(name),
        Key::Minus => "Minus",
        Key::Equals => "Equal",
        Key::OpenBracket => "BracketLeft",
        Key::CloseBracket => "BracketRight",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Quote",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Backslash => "Backslash",
        Key::Backtick => "Backquote",
        _ => return None,
    };
    Some(mapped.to_string())
}

fn key_down(vk: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads global key state.
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

fn modifiers_now() -> Vec<&'static str> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    let mut m = Vec::new();
    if key_down(VK_CONTROL) {
        m.push("Ctrl");
    }
    if key_down(VK_MENU) {
        m.push("Alt");
    }
    if key_down(VK_SHIFT) {
        m.push("Shift");
    }
    if key_down(VK_LWIN) || key_down(VK_RWIN) {
        m.push("Super");
    }
    m
}

impl Dashboard {
    fn record_keys(&mut self, ctx: &egui::Context, action: Action) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SNAPSHOT};
        ctx.request_repaint_after(Duration::from_millis(30));
        let mut combo: Option<String> = None;
        let mut cancel = false;
        // egui has no PrintScreen key; read it from Windows directly.
        // SAFETY: reads global key state ("pressed since last call" bit).
        if unsafe { GetAsyncKeyState(VK_SNAPSHOT as i32) } & 1 != 0 {
            let mut parts = modifiers_now();
            parts.push("PrintScreen");
            combo = Some(parts.join("+"));
        }
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key { key, pressed: true, .. } = ev {
                    if *key == Key::Escape && modifiers_now().is_empty() {
                        cancel = true;
                    } else if let Some(code) = key_code(*key) {
                        let mut parts: Vec<String> = modifiers_now().into_iter().map(String::from).collect();
                        parts.push(code);
                        combo = Some(parts.join("+"));
                    }
                }
            }
        });
        if cancel {
            self.stop_recording();
        } else if let Some(keys) = combo {
            self.stop_recording();
            match ipc::send(ipc::SET_SHORTCUT, &format!("{}\n{}", action.as_str(), keys)) {
                Some(1) => {
                    self.row_errors.remove(&action);
                    self.toast("Shortcut saved", false);
                }
                Some(_) => {
                    self.row_errors.insert(action, ipc::read_last_error());
                }
                None => {
                    self.row_errors.insert(action, "NFShot isn't running in the background. Start it, then try again.".into());
                }
            }
            self.settings = settings::load();
            self.errors = settings::load_hotkey_errors();
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(720.0);
            ui.add_space(18.0);
            ui.label(egui::RichText::new("Settings").font(ui::semibold(20.0)).color(ui::TEXT));
            ui.add_space(12.0);

            panel(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("Keyboard shortcuts").font(ui::semibold(15.0)));
                        ui.label(egui::RichText::new("These work anywhere in Windows, even when the dashboard is closed.").size(13.0).color(ui::TEXT2));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.button("Reset to defaults").clicked() {
                            self.stop_recording();
                            match ipc::send(ipc::RESET_SHORTCUTS, "") {
                                Some(1) => self.toast("Shortcuts reset", false),
                                Some(_) => self.toast(ipc::read_last_error(), true),
                                None => self.toast("NFShot isn't running in the background", true),
                            }
                            self.row_errors.clear();
                            self.settings = settings::load();
                            self.errors = settings::load_hotkey_errors();
                        }
                    });
                });
                ui.add_space(6.0);
                for (n, action) in Action::ALL.into_iter().enumerate() {
                    if n > 0 {
                        rule(ui);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(action.label()).font(ui::semibold(14.0)));
                            ui.label(egui::RichText::new(action.description()).size(13.0).color(ui::TEXT2));
                            let err = self.row_errors.get(&action).or_else(|| self.errors.get(&action));
                            if let Some(e) = err {
                                ui.label(egui::RichText::new(e).size(12.0).color(ui::DANGER));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let recording = self.recording.as_ref().map(|r| r.action) == Some(action);
                            if recording {
                                if ui.button("Cancel").clicked() {
                                    self.stop_recording();
                                }
                                let held = modifiers_now();
                                let text = if held.is_empty() {
                                    "Press new keysâ€¦ (Esc to cancel)".to_string()
                                } else {
                                    format!("{} + â€¦", held.iter().map(|m| pretty_key(m)).collect::<Vec<_>>().join(" + "))
                                };
                                egui::Frame::new()
                                    .stroke(Stroke::new(1.0, ui::ACCENT))
                                    .corner_radius(6.0)
                                    .inner_margin(egui::Margin::symmetric(10, 4))
                                    .show(ui, |ui| ui.label(egui::RichText::new(text).size(13.0).color(ui::ACCENT)));
                            } else {
                                if ui.button("Change").clicked() {
                                    self.stop_recording();
                                    self.row_errors.remove(&action);
                                    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SNAPSHOT};
                                    // SAFETY: clears the "pressed since last call" bit.
                                    unsafe { GetAsyncKeyState(VK_SNAPSHOT as i32) };
                                    ipc::send(ipc::RECORDING, "1");
                                    self.recording = Some(Recording { action });
                                }
                                key_chips(ui, self.settings.shortcut(action));
                            }
                        });
                    });
                    ui.add_space(8.0);
                }
            });

            ui.add_space(16.0);
            panel(ui, |ui| {
                ui.label(egui::RichText::new("General").font(ui::semibold(15.0)));
                ui.add_space(4.0);
                if toggle_row(ui, "Start with Windows", "NFShot waits in the tray when you sign in, so your shortcuts are ready.", self.start_with_windows) {
                    let on = !self.start_with_windows;
                    match autostart::set(on) {
                        Ok(()) => {
                            self.start_with_windows = on;
                            self.toast(if on { "NFShot will start with Windows" } else { "NFShot won't start with Windows" }, false);
                        }
                        Err(e) => self.toast(format!("Couldn't change the startup setting: {e}"), true),
                    }
                }
                rule(ui);
                if toggle_row(ui, "Capture sound", "Plays a camera shutter when a screenshot is saved.", self.settings.play_sound) {
                    self.settings = settings::load();
                    self.settings.play_sound = !self.settings.play_sound;
                    let _ = settings::save(&self.settings);
                    if self.settings.play_sound {
                        crate::sound::play_shutter();
                    }
                }
                rule(ui);
                if toggle_row(ui, "Copy to clipboard", "Each new screenshot is also copied, ready to paste.", self.settings.copy_to_clipboard) {
                    self.settings = settings::load();
                    self.settings.copy_to_clipboard = !self.settings.copy_to_clipboard;
                    let _ = settings::save(&self.settings);
                }
            });
            ui.add_space(24.0);
        });
    }

    fn toast_area(&mut self, ctx: &egui::Context) {
        let Some((msg, error, at)) = self.toast.clone() else { return };
        let ttl = if error { 5.0 } else { 2.2 };
        if at.elapsed().as_secs_f32() > ttl {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        egui::Area::new(Id::unique("toast")).order(Order::Tooltip).anchor(Align2::CENTER_BOTTOM, [0.0, -20.0]).interactable(false).show(ctx, |ui| {
            egui::Frame::new()
                .fill(if error { ui::DANGER } else { ui::TEXT })
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(16, 9))
                .show(ui, |ui| ui.label(egui::RichText::new(msg).size(13.0).color(if error { Color32::WHITE } else { ui::BG })));
        });
    }
}

fn panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(ui::SURFACE)
        .stroke(Stroke::new(1.0, ui::BORDER))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn rule(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment([r.left_center(), r.right_center()], Stroke::new(1.0, ui::BORDER));
}

/// A settings row with a switch on the right. Returns true when clicked.
fn toggle_row(ui: &mut egui::Ui, title: &str, body: &str, on: bool) -> bool {
    let mut clicked = false;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(title).font(ui::semibold(14.0)));
            ui.label(egui::RichText::new(body).size(13.0).color(ui::TEXT2));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(40.0, 22.0), Sense::click());
            let t = ui.ctx().animate_bool(resp.id, on);
            let p = ui.painter();
            p.rect_filled(r, 11.0, ui::lerp_color(Color32::from_gray(80), ui::ACCENT, t));
            p.circle_filled(Pos2::new(r.min.x + 11.0 + t * 18.0, r.center().y), 8.0, Color32::WHITE);
            clicked = resp.clicked();
        });
    });
    ui.add_space(8.0);
    clicked
}

// ---------- Windows helpers ----------

mod shell {
    use std::path::Path;

    pub fn open(path: &Path) {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let verb = crate::ipc::wide("open");
        let file = crate::ipc::wide(&path.to_string_lossy());
        // SAFETY: opens a file or folder with its default app.
        unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    }

    pub fn reveal(path: &str) {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
    }
}

mod autostart {
    use auto_launch::{AutoLaunch, AutoLaunchBuilder};

    fn launcher() -> Option<AutoLaunch> {
        let exe = crate::paths::exe();
        AutoLaunchBuilder::new()
            .set_app_name("NFShot")
            .set_app_path(&exe.to_string_lossy())
            .set_args(&["--autostart"])
            .build()
            .ok()
    }

    pub fn is_enabled() -> bool {
        launcher().and_then(|l| l.is_enabled().ok()).unwrap_or(false)
    }

    pub fn set(on: bool) -> Result<(), String> {
        let l = launcher().ok_or("startup entry unavailable")?;
        if on { l.enable() } else { l.disable() }.map_err(|e| e.to_string())
    }

    /// If Start with Windows is on but points at another copy (e.g. v0.1.0 or a
    /// test build), point it at this installed copy.
    pub fn repair_path_if_installed() {
        let exe = crate::paths::exe();
        let installed = dirs::data_local_dir().map(|d| exe.starts_with(d.join("NFShot"))).unwrap_or(false);
        if installed && is_enabled() {
            let _ = set(true);
        }
    }
}
