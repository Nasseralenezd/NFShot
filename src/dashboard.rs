//! Dashboard process (`nfshot.exe --dashboard`): the month laid out as a contact
//! sheet. The newest shot is ringed when it opens, so copying it is one press away.
//! Also the preview, the editor, and Settings. The process exits when the window
//! closes, freeing its memory (graphics drivers don't unload otherwise).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, Id, Key, Layout, Order, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};
use image::RgbaImage;

use crate::editor::{Editor, Outcome};
use crate::settings::{self, Action, HotkeyErrors, Settings};
use crate::storage::{self, MonthsResponse, ShotInfo};
use crate::ui::{self, Icon, Kind};
use crate::{capture, files, ipc, paths, titlebar};

mod drive;

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
/// How long a deleted shot can be brought back before it goes to the Recycle Bin.
const UNDO_TIME: Duration = Duration::from_secs(7);
const RING_TIME: f32 = 0.2;

pub fn run() -> i32 {
    // Smoke test (NFSHOT_SMOKE=dashboard): the real dashboard in a hidden window.
    // NFSHOT_SMOKE=drive also presses its buttons and checks what happens.
    let test = std::env::var("NFSHOT_SMOKE").unwrap_or_default();
    let (smoke, driven) = (test == "dashboard", test == "drive");
    if driven && std::env::var_os("NFSHOT_ROOT").is_none() {
        eprintln!("NFSHOT_SMOKE=drive deletes files; set NFSHOT_ROOT to a throwaway folder");
        return 2;
    }
    let size = std::env::var("NFSHOT_SIZE").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some([w.parse().ok()?, h.parse().ok()?])
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NFShot")
        .with_inner_size(size.unwrap_or([1100.0, 720.0]))
        .with_min_inner_size([760.0, 480.0])
        .with_icon(ui::window_icon());
    if smoke || driven {
        // eframe shows every window after its first frame, "hidden" or not, so tests are
        // kept far off-screen, unfocused, and out of the taskbar.
        viewport = viewport.with_visible(false).with_active(false).with_position([-20000.0, -20000.0]).with_taskbar(false);
    }
    let options = eframe::NativeOptions { viewport, run_and_return: false, ..Default::default() };
    let result = eframe::run_native(
        "NFShot",
        options,
        Box::new(move |cc| {
            ui::setup(&cc.egui_ctx);
            let mut d = Dashboard::new(&cc.egui_ctx);
            d.smoke = smoke.then(Smoke::default);
            if driven {
                ui::remember_controls();
                d.drive = Some(drive::Drive::new());
            }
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
    Full(String),
    Edit(String),
    Recycle(Vec<String>),
    SaveCopy(Box<dyn FnOnce() -> RgbaImage + Send>),
}

enum Loaded {
    Months(MonthsResponse),
    Shots(String, Vec<ShotInfo>),
    /// A thumbnail, and what its file looked like just before it was read.
    Image(String, Option<egui::ColorImage>, storage::Stamp),
    Full(String, Option<egui::ColorImage>),
    Edit(String, Result<RgbaImage, String>),
    Recycled(Vec<String>, Result<(), String>),
    Saved(Result<PathBuf, String>),
}

/// Thumbnails have their own workers, so making them never holds up the list of shots
/// or the picture being opened. A job is a shot's path and how wide it'll be drawn.
fn spawn_thumbs(ctx: &egui::Context, out: &Sender<Loaded>) -> Sender<(String, u32)> {
    let (tx, rx) = channel::<(String, u32)>();
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    for _ in 0..3 {
        let (rx, out, ctx) = (rx.clone(), out.clone(), ctx.clone());
        std::thread::spawn(move || loop {
            let job = rx.lock().expect("not poisoned").recv();
            let Ok((path, width)) = job else { break };
            let (cache, shot) = (paths::cache_dir(), PathBuf::from(&path));
            let stamp = storage::stamp(&shot);
            let (ready, meanwhile) = storage::ready_thumb(&cache, &shot, width);
            let mut shown = false;
            if let Some(img) = meanwhile.and_then(|p| decode_small(&p, width)) {
                shown = true;
                let _ = out.send(Loaded::Image(path.clone(), Some(img), stamp));
                ctx.request_repaint();
            }
            let img = ready.or_else(|| storage::make_thumb(&cache, &shot)).and_then(|p| decode_small(&p, width));
            // A file that can't be read keeps the small picture if there is one.
            if (img.is_some() || !shown) && out.send(Loaded::Image(path, img, stamp)).is_err() {
                break;
            }
            ctx.request_repaint();
        });
    }
    tx
}

fn spawn_loader(ctx: egui::Context) -> (Sender<Job>, Sender<(String, u32)>, Receiver<Loaded>) {
    let (job_tx, job_rx) = channel::<Job>();
    let (out_tx, out_rx) = channel::<Loaded>();
    let thumb_tx = spawn_thumbs(&ctx, &out_tx);
    std::thread::spawn(move || {
        for job in job_rx {
            let out = match job {
                Job::Months => match storage::list_months() {
                    Ok(m) => Loaded::Months(m),
                    Err(_) => continue,
                },
                Job::Shots(folder) => {
                    let shots = storage::list_shots(&folder).unwrap_or_default();
                    Loaded::Shots(folder, shots)
                }
                Job::Full(path) => Loaded::Full(path.clone(), decode(Path::new(&path))),
                Job::Edit(path) => {
                    let img = image::open(&path).map(|i| i.to_rgba8()).map_err(|e| e.to_string());
                    Loaded::Edit(path, img)
                }
                Job::Recycle(list) => {
                    let r = files::recycle(&list.iter().map(PathBuf::from).collect::<Vec<_>>());
                    Loaded::Recycled(list, r)
                }
                Job::SaveCopy(render) => Loaded::Saved(capture::finish_edit(&render())),
            };
            if out_tx.send(out).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (job_tx, thumb_tx, out_rx)
}

fn decode_small(path: &Path, width: u32) -> Option<egui::ColorImage> {
    let img = image::open(path).ok()?.to_rgba8();
    let img = if img.width() > width {
        let h = (img.height() as u64 * width as u64 / img.width() as u64).max(1) as u32;
        image::imageops::thumbnail(&img, width, h)
    } else {
        img
    };
    Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

fn decode(path: &Path) -> Option<egui::ColorImage> {
    let img = image::open(path).ok()?.to_rgba8();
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
    /// Couldn't be read, when its file looked like this.
    Failed(storage::Stamp),
}

struct Recording {
    action: Action,
}

struct Toast {
    msg: String,
    error: bool,
    at: Instant,
    /// Shots waiting to go to the Recycle Bin; the toast offers Undo.
    undo: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Do {
    Copy,
    Edit,
    Move,
    Reveal,
    Delete,
}

struct Dashboard {
    logo: TextureHandle,
    jobs: Sender<Job>,
    thumb_jobs: Sender<(String, u32)>,
    loaded: Receiver<Loaded>,
    animate: bool,

    view: View,
    months: Option<MonthsResponse>,
    /// The month on screen, newest first, without anything just deleted.
    shots: Vec<ShotInfo>,
    shots_folder: String,
    thumbs: HashMap<String, Thumb>,
    /// How wide each thumbnail was asked for.
    thumb_width: HashMap<String, u32>,
    last_poll: Instant,
    poll_pending: bool,

    /// Paths of the ringed shots, and when each ring was drawn.
    picks: BTreeSet<String>,
    ring_at: HashMap<String, Instant>,
    /// The shot the arrow keys move from, and where a Shift range starts.
    cursor: Option<String>,
    anchor: Option<String>,
    scroll_to: Option<String>,
    /// First day whose shots are at the top of the scrolled view.
    top_day: String,

    /// Deleted on screen, not yet in the Recycle Bin.
    pending_delete: Vec<String>,
    /// Everything deleted this session, so a slow listing can't bring it back.
    gone: HashSet<String>,

    preview: Option<String>,
    /// The open shot's size in pixels, known before the picture itself is read.
    full_px: Option<Vec2>,
    full: Option<(String, Option<Result<TextureHandle, ()>>)>,
    editor: Option<Editor>,
    opening: Option<String>,

    settings: Settings,
    errors: HotkeyErrors,
    row_errors: HashMap<Action, String>,
    start_with_windows: bool,
    recording: Option<Recording>,

    toast: Option<Toast>,
    /// The app has taken over the title bar.
    titled: bool,
    smoke: Option<Smoke>,
    drive: Option<drive::Drive>,
    /// Where each shot is on screen, and whether a control has the keyboard (tests).
    cells: HashMap<String, Rect>,
    copy_at: std::cell::Cell<Pos2>,
    /// Mouse events the photographed test sends, one a frame.
    inject: Vec<egui::Event>,
    /// Chosen in a shot's right-click menu.
    menu_act: Option<Do>,
    focused: bool,
}

impl Dashboard {
    fn new(ctx: &egui::Context) -> Self {
        let (jobs, thumb_jobs, loaded) = spawn_loader(ctx.clone());
        let _ = jobs.send(Job::Months);
        let current = storage::month_folder_name(&Local::now());
        let _ = jobs.send(Job::Shots(current.clone()));
        let start_with_windows = autostart::is_enabled();
        autostart::repair_path_if_installed();
        Dashboard {
            logo: ui::load_png(ctx, "logo-mark", include_bytes!("../assets/logo-mark.png")),
            jobs,
            thumb_jobs,
            loaded,
            animate: ui::animations_on(),
            view: View::Month(current),
            months: None,
            shots: Vec::new(),
            shots_folder: String::new(),
            thumbs: HashMap::new(),
            thumb_width: HashMap::new(),
            last_poll: Instant::now(),
            poll_pending: true,
            picks: BTreeSet::new(),
            ring_at: HashMap::new(),
            cursor: None,
            anchor: None,
            scroll_to: None,
            top_day: String::new(),
            pending_delete: Vec::new(),
            gone: HashSet::new(),
            preview: None,
            full_px: None,            full: None,
            editor: None,
            opening: None,
            settings: settings::load(),
            errors: settings::load_hotkey_errors(),
            row_errors: HashMap::new(),
            start_with_windows,
            recording: None,
            toast: None,
            titled: false,
            smoke: None,
            drive: None,
            cells: HashMap::new(),
            copy_at: Default::default(),
            inject: Vec::new(),
            menu_act: None,
            focused: false,
        }
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        // An Undo that's still on offer ends when another message replaces it.
        self.flush_deletes();
        self.toast = Some(Toast { msg: msg.into(), error, at: Instant::now(), undo: false });
    }

    fn current_folder(&self) -> String {
        self.months.as_ref().map(|m| m.current.clone()).unwrap_or_else(|| storage::month_folder_name(&Local::now()))
    }

    fn show_month(&mut self, folder: String) {
        self.stop_recording();
        if self.shots_folder != folder {
            self.shots.clear();
            self.clear_picks();
            self.top_day.clear();
        }
        self.view = View::Month(folder.clone());
        self.preview = None;
        self.full = None;
        let _ = self.jobs.send(Job::Shots(folder));
    }

    // ---------- picking ----------

    fn clear_picks(&mut self) {
        self.picks.clear();
        self.ring_at.clear();
        self.cursor = None;
        self.anchor = None;
    }

    fn pick(&mut self, path: &str, on: bool) {
        if !on {
            self.picks.remove(path);
            self.ring_at.remove(path);
        } else if self.picks.insert(path.to_string()) {
            self.ring_at.insert(path.to_string(), Instant::now());
        }
    }

    /// Rings exactly one shot.
    fn pick_only(&mut self, path: &str) {
        for p in self.picks.clone() {
            if p != path {
                self.pick(&p, false);
            }
        }
        self.pick(path, true);
        self.cursor = Some(path.to_string());
        self.anchor = Some(path.to_string());
    }

    /// Rings everything from the anchor to `i`.
    fn pick_range(&mut self, i: usize) {
        let a = self.anchor.as_ref().and_then(|p| self.index_of(p)).unwrap_or(i);
        let range: Vec<String> = self.shots[a.min(i)..=a.max(i)].iter().map(|s| s.path.clone()).collect();
        for p in self.picks.clone() {
            if !range.contains(&p) {
                self.pick(&p, false);
            }
        }
        for p in &range {
            self.pick(p, true);
        }
        self.cursor = Some(self.shots[i].path.clone());
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.shots.iter().position(|s| s.path == path)
    }

    /// The ringed shots in the order they're shown.
    fn picked(&self) -> Vec<ShotInfo> {
        self.shots.iter().filter(|s| self.picks.contains(&s.path)).cloned().collect()
    }

    fn ring_progress(&self, path: &str) -> f32 {
        if !self.animate {
            return 1.0;
        }
        let t = self.ring_at.get(path).map(|at| at.elapsed().as_secs_f32() / RING_TIME).unwrap_or(1.0).min(1.0);
        1.0 - (1.0 - t).powi(3)
    }

    // ---------- loading ----------

    /// Picks up new screenshots (taken by the background process) and new months.
    fn poll(&mut self, ctx: &egui::Context) {
        if !self.poll_pending && self.last_poll.elapsed() > Duration::from_millis(1500) {
            self.last_poll = Instant::now();
            self.poll_pending = true;
            let _ = self.jobs.send(Job::Months);
            if let View::Month(f) = &self.view {
                let _ = self.jobs.send(Job::Shots(f.clone()));
            } else {
                self.poll_pending = false;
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
                    let follow = matches!((&self.months, &self.view), (Some(old), View::Month(f)) if *f == old.current && m.current != old.current);
                    let next = m.current.clone();
                    self.months = Some(m);
                    if follow {
                        self.show_month(next);
                    }
                }
                Loaded::Shots(folder, shots) => {
                    self.poll_pending = false;
                    // Try unreadable ones again once their file has changed: another program
                    // may still have been writing it.
                    self.thumbs.retain(|path, t| !matches!(t, Thumb::Failed(s) if *s != storage::stamp(Path::new(path))));
                    if View::Month(folder.clone()) == self.view {
                        self.take_shots(folder, shots);
                    }
                }
                Loaded::Image(key, img, stamp) => {
                    let t = img.map(|img| Thumb::Ready(ctx.load_texture(&key, img, TextureOptions::LINEAR))).unwrap_or(Thumb::Failed(stamp));
                    self.thumbs.insert(key, t);
                }
                Loaded::Full(path, img) => {
                    if let Some((_, slot)) = self.full.as_mut().filter(|(p, _)| *p == path) {
                        *slot = Some(img.map(|img| ctx.load_texture("full", img, TextureOptions::LINEAR)).ok_or(()));
                    }
                }
                Loaded::Edit(path, img) => {
                    if self.opening.as_deref() != Some(&path) {
                        continue;
                    }
                    self.opening = None;
                    match img {
                        Ok(img) => {
                            let title = self.shots.iter().find(|s| s.path == path).map(shot_title).unwrap_or_default();
                            self.editor = Some(Editor::new(ctx, img, title));
                        }
                        Err(e) => self.toast(format!("That shot couldn't be opened: {e}"), true),
                    }
                }
                Loaded::Recycled(list, result) => {
                    if let Err(e) = result {
                        for p in &list {
                            self.gone.remove(p);
                        }
                        self.toast(e, true);
                        self.reload();
                    }
                }
                Loaded::Saved(result) => match result {
                    Ok(path) => {
                        self.editor = None;
                        self.toast(if self.settings.copy_to_clipboard { "Saved as a new shot and copied" } else { "Saved as a new shot" }, false);
                        self.show_month(self.current_folder());
                        self.pick_only(&path.to_string_lossy());
                        self.scroll_to = self.cursor.clone();
                    }
                    Err(e) => {
                        if let Some(ed) = self.editor.as_mut() {
                            ed.saving = false;
                        }
                        self.toast(e, true);
                    }
                },
            }
        }
    }

    fn reload(&self) {
        let _ = self.jobs.send(Job::Months);
        if let View::Month(f) = &self.view {
            let _ = self.jobs.send(Job::Shots(f.clone()));
        }
    }

    fn take_shots(&mut self, folder: String, mut shots: Vec<ShotInfo>) {
        shots.retain(|s| !self.gone.contains(&s.path));
        if folder == self.shots_folder && shots == self.shots {
            return;
        }
        // Keep the ring on the newest shot: when the window opens, and when a new one
        // arrives while the previous newest was the only one ringed.
        let was_newest = self.shots.first().is_some_and(|s| self.picks.len() == 1 && self.picks.contains(&s.path));
        let first_time = folder != self.shots_folder && self.picks.is_empty();
        self.shots = shots;
        self.shots_folder = folder;
        let alive: HashSet<&String> = self.shots.iter().map(|s| &s.path).collect();
        let lost: Vec<String> = self.picks.iter().filter(|p| !alive.contains(p)).cloned().collect();
        for p in lost {
            self.pick(&p, false);
        }
        // Not while the preview is open: its buttons act on the shot being shown.
        let follow = (first_time || was_newest) && self.preview.is_none();
        if let (true, Some(s)) = (follow, self.shots.first().cloned()) {
            self.pick_only(&s.path);
        }
        if self.preview.as_ref().is_some_and(|p| self.index_of(p).is_none()) {
            self.preview = None;
            self.full = None;
        }
    }

    /// The shot's small picture, sharp enough to be drawn `px` pixels wide.
    fn thumb(&mut self, shot: &ShotInfo, px: f32) -> Result<Option<TextureHandle>, ()> {
        let key = shot.path.clone();
        // Two sizes, so resizing the window doesn't keep reading files.
        let width = if px > storage::THUMB_WIDTH as f32 / 2.0 { storage::THUMB_WIDTH } else { storage::THUMB_WIDTH / 2 };
        if matches!(self.thumbs.get(&key), Some(Thumb::Ready(_))) && self.thumb_width.get(&key).is_some_and(|w| *w < width) {
            // Keep showing the small one until the sharper one is read.
            self.thumb_width.insert(key.clone(), width);
            let _ = self.thumb_jobs.send((key.clone(), width));
        }
        match self.thumbs.get(&key) {
            Some(Thumb::Ready(t)) => Ok(Some(t.clone())),
            Some(Thumb::Loading) => Ok(None),
            Some(Thumb::Failed(_)) => Err(()),
            None => {
                self.thumbs.insert(key.clone(), Thumb::Loading);
                self.thumb_width.insert(key.clone(), width);
                let _ = self.thumb_jobs.send((key.clone(), width));
                Ok(None)
            }
        }
    }

    fn open_preview(&mut self, i: usize) {
        if let Some(path) = self.shots.get(i).map(|s| s.path.clone()) {
            self.pick_only(&path);
            self.scroll_to = Some(path.clone());
            self.preview = Some(path.clone());
            self.full_px = image::image_dimensions(&path).ok().map(|(w, h)| Vec2::new(w as f32, h as f32));
            self.full = Some((path.clone(), None));
            let _ = self.jobs.send(Job::Full(path));
        }
    }

    // ---------- actions on the ringed shots ----------

    fn act(&mut self, what: Do) {
        let list = self.picked();
        let Some(first) = list.first() else { return };
        let paths: Vec<PathBuf> = list.iter().map(|s| PathBuf::from(&s.path)).collect();
        // Tests leave the user's clipboard alone.
        let quiet = std::env::var_os("NFSHOT_QUIET").is_some();
        match what {
            Do::Copy if list.len() == 1 => {
                let r = image::open(&first.path).map_err(|e| e.to_string()).and_then(|i| if quiet { Ok(()) } else { capture::copy_to_clipboard(&i.to_rgba8()) });
                match r {
                    Ok(()) => self.toast("Copied. Paste it anywhere.", false),
                    Err(e) => self.toast(format!("Couldn't copy: {e}"), true),
                }
            }
            Do::Copy => match if quiet { Ok(()) } else { files::copy_files(&paths) } {
                Ok(()) => self.toast(format!("{} shots copied. Paste them into a chat or a folder.", list.len()), false),
                Err(e) => self.toast(format!("Couldn't copy: {e}"), true),
            },
            Do::Edit => {
                self.opening = Some(first.path.clone());
                let _ = self.jobs.send(Job::Edit(first.path.clone()));
            }
            Do::Move => {
                let Some(dir) = rfd::FileDialog::new().set_title("Move to folder").pick_folder() else { return };
                let (n, err) = files::move_to(&paths, &dir);
                let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| dir.display().to_string());
                match err {
                    Some(e) => self.toast(e, true),
                    None if n == 0 => self.toast(format!("Already in {name}"), false),
                    None => self.toast(format!("{} moved to {name}", count(n)), false),
                }
                self.reload();
            }
            Do::Reveal => shell::reveal(&first.path),
            Do::Delete => {
                self.flush_deletes();
                let at = self.index_of(&first.path).unwrap_or(0);
                let doomed: Vec<String> = list.iter().map(|s| s.path.clone()).collect();
                self.gone.extend(doomed.iter().cloned());
                self.shots.retain(|s| !doomed.contains(&s.path));
                self.clear_picks();
                let was_preview = self.preview.take().is_some();
                self.full = None;
                self.toast = Some(Toast { msg: format!("{} deleted", count(doomed.len())), error: false, at: Instant::now(), undo: true });
                self.pending_delete = doomed;
                // Ring the neighbour, so going through shots one by one keeps flowing.
                if let Some(next) = self.shots.get(at.min(self.shots.len().saturating_sub(1))).map(|s| s.path.clone()) {
                    self.pick_only(&next);
                    if was_preview {
                        self.open_preview(self.index_of(&next).unwrap_or(0));
                    }
                }
            }
        }
    }

    fn undo_delete(&mut self) {
        let back = std::mem::take(&mut self.pending_delete);
        self.toast = None;
        self.clear_picks();
        for p in &back {
            self.gone.remove(p);
            self.pick(p, true);
        }
        self.cursor = back.first().cloned();
        self.anchor = self.cursor.clone();
        // Rings are kept because the paths are listed again before picks are checked.
        let (picks, rings) = (self.picks.clone(), self.ring_at.clone());
        if let View::Month(f) = self.view.clone() {
            let shots = storage::list_shots(&f).unwrap_or_default();
            self.take_shots(f, shots);
        }
        self.picks = picks;
        self.ring_at = rings;
        self.scroll_to = self.cursor.clone();
    }

    /// Sends what's waiting to the Recycle Bin.
    fn flush_deletes(&mut self) {
        if !self.pending_delete.is_empty() {
            let _ = self.jobs.send(Job::Recycle(std::mem::take(&mut self.pending_delete)));
        }
    }

    fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            ipc::send(ipc::RECORDING, "0");
        }
    }
}

fn count(n: usize) -> String {
    if n == 1 { "1 shot".into() } else { format!("{n} shots") }
}

impl eframe::App for Dashboard {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        ui::BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        if !self.titled {
            let hwnd = ui::own_window(frame);
            if hwnd != 0 {
                titlebar::install(hwnd, &ctx);
                self.titled = true;
            }
        }
        self.poll(&ctx);
        if self.smoke.is_some() {
            self.smoke_step(&ctx);
        }
        if self.drive.is_some() {
            self.drive_step(&ctx);
        }
        if let Some(action) = self.recording.as_ref().map(|r| r.action) {
            self.record_keys(&ctx, action);
        }

        if ctx.input(|i| i.viewport().close_requested()) && self.editor.as_mut().is_some_and(|e| !e.may_leave()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            }
        }
        titlebar::show(root, &self.logo);
        if let Some(ed) = self.editor.as_mut() {
            let out = egui::CentralPanel::default().frame(egui::Frame::new().fill(ui::FILM)).show(root, |ui| ed.show(ui)).inner;
            match out {
                Outcome::Open => {}
                Outcome::Close => self.editor = None,
                Outcome::Save(render) => {
                    let _ = self.jobs.send(Job::SaveCopy(render));
                }
            }
        } else if self.preview.is_some() {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(ui::FILM)).show(root, |ui| self.preview_view(ui));
        } else {
            let narrow = ctx.content_rect().width() < 900.0;
            egui::Panel::left("rail")
                .exact_size(if narrow { 64.0 } else { 236.0 })
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(ui::RAIL).inner_margin(egui::Margin { left: if narrow { 8 } else { 14 }, right: if narrow { 8 } else { 14 }, top: 12, bottom: 14 }))
                .show(root, |ui| self.rail(ui, narrow));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(ui::BG)).show(root, |ui| match self.view.clone() {
                View::Month(folder) => self.sheet(ui, &folder),
                View::Settings => self.settings_view(ui),
            });
        }
        self.toast_area(&ctx);
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.drive.is_some() {
            self.drive_input(raw);
        }
        if !self.inject.is_empty() {
            raw.events.push(self.inject.remove(0));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_recording();
        // Closing the window shouldn't lose a delete the user already saw happen.
        let paths: Vec<PathBuf> = self.pending_delete.drain(..).map(PathBuf::from).collect();
        let _ = files::recycle(&paths);
    }
}

// ---------- side rail ----------

impl Dashboard {
    fn rail(&mut self, ui: &mut egui::Ui, narrow: bool) {
        ui.spacing_mut().item_spacing.y = 2.0;

        let current = self.current_folder();
        // A month on screen is counted from what's shown, so a delete counts at once.
        let (shown, shown_n) = (self.shots_folder.clone(), self.shots.len());
        let on_screen = |folder: &str, count: usize| if folder == shown { shown_n } else { count };
        let n = self.months.as_ref().and_then(|m| m.months.iter().find(|x| x.folder == current)).map(|m| on_screen(&current, m.count));
        if ui::rail_item(ui, Icon::Photo, "This month", None, n, self.view == View::Month(current.clone()), narrow).clicked() {
            self.show_month(current);
        }
        if ui::rail_item(ui, Icon::Gear, "Settings", None, None, self.view == View::Settings, narrow).clicked() {
            self.view = View::Settings;
            self.settings = settings::load();
            self.errors = settings::load_hotkey_errors();
            self.start_with_windows = autostart::is_enabled();
        }

        ui.add_space(18.0);
        if narrow {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, ui::RULE);
            ui.add_space(8.0);
        } else {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(egui::RichText::new("History").font(ui::semibold(15.0)).color(ui::BONE));
            });
            ui.add_space(4.0);
        }
        let mut old: Vec<_> = self.months.as_ref().map(|m| m.months.iter().filter(|x| x.folder != m.current).cloned().collect()).unwrap_or_default();
        for m in &mut old {
            m.count = on_screen(&m.folder, m.count);
        }
        egui::ScrollArea::vertical().max_height((ui.available_height() - 48.0).max(38.0)).auto_shrink([false, false]).show(ui, |ui| {
            if old.is_empty() && !narrow {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Earlier months are kept here.").color(ui::MUTED));
                });
            }
            for m in old {
                let name = MONTHS[(m.month as usize).clamp(1, 12) - 1];
                let label = format!("{name} {}", m.year);
                let active = self.view == View::Month(m.folder.clone());
                if ui::rail_item(ui, Icon::Folder, &label, Some(&name[..3]), Some(m.count), active, narrow).clicked() {
                    self.show_month(m.folder.clone());
                }
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if ui::rail_item(ui, Icon::Reveal, "Open NFShot folder", None, None, false, narrow).clicked() {
                if let Ok(root) = storage::root() {
                    let _ = std::fs::create_dir_all(&root);
                    shell::open(&root);
                }
            }
        });
    }
}

// ---------- the contact sheet ----------

/// ("Today", "23 December")
fn day_label(date: &str) -> (String, String) {
    let Ok(d) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else { return (date.to_string(), String::new()) };
    let name = match (Local::now().date_naive() - d).num_days() {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => d.format("%A").to_string(),
    };
    (name, format!("{} {}", d.day(), MONTHS[d.month0() as usize]))
}

fn shot_title(s: &ShotInfo) -> String {
    let (name, pretty) = day_label(&s.date);
    format!("{name}, {pretty} at {}", s.time)
}

/// Shots grouped by day, each day cut into strips of three.
fn strips(shots: &[ShotInfo]) -> Vec<(String, Vec<Vec<usize>>)> {
    let mut days: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, s) in shots.iter().enumerate() {
        match days.last_mut() {
            Some((d, list)) if *d == s.date => list.push(i),
            _ => days.push((s.date.clone(), vec![i])),
        }
    }
    days.into_iter().map(|(d, l)| (d, l.chunks(3).map(<[usize]>::to_vec).collect())).collect()
}

/// The shot an arrow key leads to from `i`.
fn neighbour(days: &[(String, Vec<Vec<usize>>)], i: usize, key: Key) -> usize {
    let rows: Vec<&Vec<usize>> = days.iter().flat_map(|(_, r)| r).collect();
    let last = rows.last().and_then(|r| r.last()).copied().unwrap_or(0);
    let Some((row, col)) = rows.iter().enumerate().find_map(|(r, l)| l.iter().position(|&x| x == i).map(|c| (r, c))) else { return i };
    let at = |r: usize| rows[r][col.min(rows[r].len() - 1)];
    match key {
        Key::ArrowLeft => i.saturating_sub(1),
        Key::ArrowRight => (i + 1).min(last),
        Key::ArrowUp if row > 0 => at(row - 1),
        Key::ArrowDown if row + 1 < rows.len() => at(row + 1),
        _ => i,
    }
}

/// Space between frames, under them for number and time, between rows, and above the first.
const GAP: f32 = 16.0;
const CAPTION: f32 = 22.0;
const ROW_GAP: f32 = 22.0;
const TOP_ROOM: f32 = 14.0;

/// Three 16:9 frames across `width`.
fn frame_size(width: f32) -> (f32, f32) {
    let w = ((width - GAP * 2.0) / 3.0).floor();
    (w, (w * 9.0 / 16.0).round())
}

impl Dashboard {
    fn sheet(&mut self, ui: &mut egui::Ui, folder: &str) {
        // Keys and buttons can remove shots, so the layout is worked out after each.
        let days = strips(&self.shots);
        self.sheet_keys(ui.ctx(), &days);
        let days = strips(&self.shots);

        // ---------- fixed line: the day at the top of the view, and what to do with the picks ----------
        egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 20, bottom: 2 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let day = days.iter().find(|(d, _)| *d == self.top_day).or(days.first());
            ui.horizontal(|ui| {
                ui.set_height(38.0);
                let picked = self.picks.len();
                let (title, sub) = match day {
                    _ if picked > 1 => (format!("{picked} picked"), "Esc to clear".to_string()),
                    Some((d, rows)) => {
                        let (name, pretty) = day_label(d);
                        (name, format!("{pretty}, {}", count(rows.iter().map(Vec::len).sum())))
                    }
                    None => (month_name(folder), String::new()),
                };
                ui.label(egui::RichText::new(title).font(ui::semibold(30.0)));
                // By window width alone, so the buttons don't move as shots are picked.
                let width = ui.max_rect().width();
                if width > 700.0 || picked > 1 {
                    ui.label(egui::RichText::new(sub).size(16.0).color(ui::MUTED));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.shots.is_empty() {
                        if let Some(d) = self.actions(ui, picked, width) {
                            self.act(d);
                        }
                    }
                });
            });
        });

        if self.shots_folder != folder {
            return self.loading(ui);
        }
        if self.shots.is_empty() {
            return self.empty_state(ui, folder);
        }

        let days = strips(&self.shots);
        let shots = self.shots.clone();
        let total = shots.len();
        let mut top = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(folder).show(ui, |ui| {
            let view_top = ui.clip_rect().min.y;
            let left = ui.max_rect().min.x + 28.0;
            let width = ui.max_rect().width() - 56.0;
            ui.spacing_mut().item_spacing.y = 0.0;
            // Room for the ring round a shot in the first row.
            ui.add_space(TOP_ROOM);
            for (n, (date, rows)) in days.iter().enumerate() {
                if n > 0 {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::hover());
                    let (name, pretty) = day_label(date);
                    let base = r.max.y - 12.0;
                    // As soon as its title would be cut off, the fixed line takes it over.
                    if base - 28.0 < view_top {
                        top = Some(date.clone());
                    } else {
                        let x = ui.painter().text(Pos2::new(left, base), Align2::LEFT_BOTTOM, name, ui::semibold(22.0), ui::BONE).max.x;
                        let sub = format!("{pretty}, {}", count(rows.iter().map(Vec::len).sum()));
                        ui.painter().text(Pos2::new(x + 10.0, base - 2.0), Align2::LEFT_BOTTOM, sub, ui::regular(16.0), ui::MUTED);
                    }
                } else {
                    top = Some(date.clone());
                }
                let (fw, fh) = frame_size(width);
                for row in rows {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), fh + CAPTION), Sense::hover());
                    for (c, &i) in row.iter().enumerate() {
                        let cell = Rect::from_min_size(Pos2::new(left + c as f32 * (fw + GAP), r.min.y), Vec2::new(fw, fh));
                        if self.scroll_to.as_deref() == Some(&shots[i].path) {
                            ui.scroll_to_rect(r.expand2(Vec2::new(0.0, TOP_ROOM)), None);
                            self.scroll_to = None;
                        }
                        self.frame_cell(ui, cell, i, total - i, &shots[i]);
                    }
                    ui.add_space(ROW_GAP);
                }
            }
            ui.add_space(14.0);
        });
        // After the frames are drawn, since it can take shots away.
        if let Some(d) = self.menu_act.take() {
            self.act(d);
        }
        if let Some(d) = top.filter(|d| *d != self.top_day) {
            self.top_day = d;
            ui.ctx().request_repaint();
        }
    }

    /// The five actions, right to left. Labels drop from the least used ones first.
    fn actions(&self, ui: &mut egui::Ui, picked: usize, width: f32) -> Option<Do> {
        let mut out = None;
        let busy = self.opening.is_some();
        let (wide, full) = (width > 760.0, width > 1000.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_enabled_ui(picked > 0 && !busy, |ui| {
            let list = [
                (Do::Delete, Icon::Trash, "Delete", !full, "Delete (Del). You can undo it."),
                (Do::Reveal, Icon::Reveal, "Show in folder", !full, "Show in folder"),
                (Do::Move, Icon::Move, "Move", !wide, "Move to another folder"),
                (Do::Edit, Icon::Pen, "Edit", false, "Draw on it or crop it, and save a copy (E)"),
                (Do::Copy, Icon::Copy, "Copy", false, "Copy (Ctrl+C)"),
            ];
            for (d, icon, label, icon_only, tip) in list {
                let single = matches!(d, Do::Edit | Do::Reveal);
                ui.add_enabled_ui(!(single && picked > 1), |ui| {
                    let kind = if d == Do::Copy { Kind::Primary } else { Kind::Normal };
                    if ui::button(ui, Some(icon), label, kind, icon_only, tip).clicked() {
                        out = Some(d);
                    }
                });
            }
        });
        out
    }

    fn sheet_keys(&mut self, ctx: &egui::Context, days: &[(String, Vec<Vec<usize>>)]) {
        // (egui's `any_popup_open` only counts menus already drawn this frame.)
        if self.shots.is_empty() || egui::Popup::is_any_open(ctx) {
            return;
        }
        if let Some(d) = action_key(ctx) {
            if !matches!(d, Do::Edit) || self.picks.len() == 1 {
                return self.act(d);
            }
        }
        // Enter, Space and the arrows belong to a control that has the keyboard.
        let free = ctx.memory(|m| m.focused()).is_none();
        let (all, esc, open, shift) = ctx.input(|i| {
            (
                i.modifiers.ctrl && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                free && (i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)),
                i.modifiers.shift,
            )
        });
        if all {
            for p in self.shots.iter().map(|s| s.path.clone()).collect::<Vec<_>>() {
                self.pick(&p, true);
            }
        } else if esc {
            self.clear_picks();
        } else if open {
            if let Some(i) = self.cursor.as_ref().and_then(|p| self.index_of(p)) {
                self.open_preview(i);
            }
        } else if free {
            for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown] {
                if ctx.input(|i| i.key_pressed(key)) {
                    let next = match self.cursor.as_ref().and_then(|p| self.index_of(p)) {
                        Some(i) => neighbour(days, i, key),
                        None => 0,
                    };
                    let path = self.shots[next].path.clone();
                    if shift {
                        self.pick_range(next);
                    } else {
                        self.pick_only(&path);
                    }
                    self.scroll_to = Some(path);
                }
            }
        }
    }

    /// One frame on the strip: picture, edge print, and the ring if it's picked.
    fn frame_cell(&mut self, ui: &mut egui::Ui, cell: Rect, i: usize, number: usize, shot: &ShotInfo) {
        let hit = cell.with_max_y(cell.max.y + 22.0);
        let resp = ui.interact(hit, Id::unique(("shot", &shot.path)), Sense::click());
        if !ui.is_rect_visible(cell.expand(40.0)) {
            // Far out of view: give its memory back. It's read again on the way back.
            if !ui.is_rect_visible(cell.expand(2000.0)) {
                self.thumbs.remove(&shot.path);
            }
            return;
        }
        if self.drive.is_some() || self.smoke.is_some() {
            self.cells.insert(shot.path.clone(), cell);
        }
        let picked = self.picks.contains(&shot.path);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, picked, format!("Shot {number}, {}", shot_title(shot))));
        let p = ui.painter().clone();
        match self.thumb(shot, cell.width() * ui.ctx().pixels_per_point()) {
            Ok(Some(tex)) => {
                let s = tex.size_vec2();
                let (ta, ca) = (s.x / s.y, cell.width() / cell.height());
                if (0.72..1.4).contains(&(ta / ca)) && s.x >= cell.width() * 0.8 {
                    // Close to the frame's shape: fill it, trimming a little.
                    let (u, v) = if ta > ca { (ca / ta, 1.0) } else { (1.0, ta / ca) };
                    let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), Vec2::new(u, v));
                    p.image(tex.id(), cell, uv, Color32::WHITE);
                } else {
                    // Very wide or tall: show all of it in its frame, never blown up.
                    let k = (cell.width() / s.x).min(cell.height() / s.y).min(1.0);
                    p.rect_filled(cell, 0.0, ui::RAIL);
                    p.image(tex.id(), Rect::from_center_size(cell.center(), s * k), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
            }
            Ok(None) => {
                p.rect_filled(cell, 0.0, ui::RAIL);
            }
            Err(()) => {
                p.rect_filled(cell, 0.0, ui::RAIL);
                p.text(cell.center(), Align2::CENTER_CENTER, "Can't be read", ui::regular(14.0), ui::MUTED);
            }
        }
        // Not `hovered()`: that turns false while the pointer is on the circle below,
        // which would take the circle away from under it.
        let under = resp.contains_pointer();
        let y = cell.max.y + 11.0;
        let edge = if picked || under { ui::BONE } else { ui::AMBER };
        p.text(Pos2::new(cell.min.x + 2.0, y), Align2::LEFT_CENTER, number.to_string(), ui::semibold(14.0), edge);
        p.text(Pos2::new(cell.max.x - 2.0, y), Align2::RIGHT_CENTER, &shot.time, ui::semibold(14.0), edge);

        // A small ring to add this shot to the picks without the keyboard.
        let mut toggled = false;
        let mut menu = resp.secondary_clicked();
        if under {
            let c = Pos2::new(cell.max.x - 18.0, cell.min.y + 18.0);
            let dot = ui.interact(Rect::from_center_size(c, Vec2::splat(32.0)), Id::unique(("add", &shot.path)), Sense::click());
            p.circle_filled(c, 12.0, ui::FILM.gamma_multiply(0.8));
            p.circle_stroke(c, 11.0, Stroke::new(2.0, ui::BONE));
            if picked {
                ui::paint_icon(&p, Rect::from_center_size(c, Vec2::splat(15.0)), Icon::Check, ui::BONE);
            }
            menu |= dot.secondary_clicked();
            toggled = dot.on_hover_text(if picked { "Take this one out" } else { "Pick this one too" }).clicked();
        }
        if picked {
            let t = self.ring_progress(&shot.path);
            if t < 1.0 {
                ui.ctx().request_repaint();
            }
            ui::pencil_ring(&p, cell, t, shot.ts as u64 / 7);
        } else if under {
            p.rect_stroke(cell, 0.0, Stroke::new(2.0, ui::BONE), StrokeKind::Inside);
        }
        if resp.has_focus() {
            p.rect_stroke(cell, 0.0, Stroke::new(3.0, ui::AMBER), StrokeKind::Outside);
        }

        // Right-click is about this shot, or all the picked ones if it's one of them.
        if menu && !picked {
            self.pick_only(&shot.path);
        }
        if let Some(d) = shot_menu(&resp, menu, self.picks.len()) {
            self.menu_act = Some(d);
        }

        let (ctrl, shift) = ui.input(|i| (i.modifiers.ctrl, i.modifiers.shift));
        if toggled || (resp.clicked() && ctrl) {
            self.pick(&shot.path, !picked);
            self.cursor = Some(shot.path.clone());
            self.anchor = Some(shot.path.clone());
        } else if resp.double_clicked() {
            self.open_preview(i);
        } else if resp.clicked() && shift {
            self.pick_range(i);
        } else if resp.clicked() {
            self.pick_only(&shot.path);
        }
    }

    fn loading(&self, ui: &mut egui::Ui) {
        // Blank frames while the month is read.
        let r = ui.available_rect_before_wrap();
        let (fw, fh) = frame_size(r.width() - 56.0);
        for n in 0..6 {
            let (col, row) = ((n % 3) as f32, (n / 3) as f32);
            let at = r.min + Vec2::new(28.0 + col * (fw + GAP), TOP_ROOM + row * (fh + CAPTION + ROW_GAP));
            ui.painter().rect_filled(Rect::from_min_size(at, Vec2::new(fw, fh)), 0.0, ui::RAIL);
        }
    }

    fn empty_state(&self, ui: &mut egui::Ui, folder: &str) {
        let r = ui.available_rect_before_wrap();
        let panel = Rect::from_min_size(r.min + Vec2::new(28.0, TOP_ROOM), Vec2::new(r.width() - 56.0, 160.0));
        ui.painter().rect_filled(panel, 0.0, ui::RAIL);
        let current = folder == self.current_folder();
        let (title, body) = if current {
            ("Nothing shot this month yet", "Press a shortcut anywhere in Windows. The shot lands here, ready to copy.")
        } else {
            ("No shots left in this month", "They were moved or deleted.")
        };
        let c = panel.center();
        ui.painter().text(c - Vec2::new(0.0, 16.0), Align2::CENTER_CENTER, title, ui::semibold(22.0), ui::BONE);
        ui.painter().text(c + Vec2::new(0.0, 14.0), Align2::CENTER_CENTER, body, ui::regular(16.0), ui::MUTED);
        if current {
            let area = Rect::from_min_max(Pos2::new(panel.min.x, panel.max.y + 20.0), r.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.set_max_width(420.0);
                for a in Action::ALL {
                    ui.horizontal(|ui| {
                        ui.set_height(34.0);
                        ui.label(egui::RichText::new(a.label()).size(16.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| key_chips(ui, self.settings.shortcut(a)));
                    });
                }
            });
        }
    }
}

fn month_name(folder: &str) -> String {
    storage::parse_month_folder(folder).map(|(y, m)| format!("{} {y}", MONTHS[m as usize - 1])).unwrap_or_else(|| folder.to_string())
}

/// The menu at the mouse after a right-click on a shot. `open` opens it.
fn shot_menu(resp: &egui::Response, open: bool, picked: usize) -> Option<Do> {
    let set = if open { Some(egui::SetOpenCommand::Bool(true)) } else if resp.clicked() { Some(egui::SetOpenCommand::Bool(false)) } else { None };
    let mut out = None;
    egui::Popup::menu(resp).open_memory(set).at_pointer_fixed().width(216.0).show(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let many = |verb: &str| if picked > 1 { format!("{verb} {picked} shots") } else { verb.to_string() };
        for (d, icon, label, key) in [
            (Do::Copy, Icon::Copy, many("Copy"), "Ctrl+C"),
            (Do::Edit, Icon::Pen, "Edit".into(), "E"),
            (Do::Move, Icon::Move, many("Move"), ""),
            (Do::Reveal, Icon::Reveal, "Show in folder".into(), ""),
            (Do::Delete, Icon::Trash, many("Delete"), "Del"),
        ] {
            let single = matches!(d, Do::Edit | Do::Reveal);
            ui.add_enabled_ui(!single || picked == 1, |ui| {
                if ui::menu_item(ui, icon, &label, key) {
                    out = Some(d);
                }
            });
        }
        if let Some(d) = action_key(ui.ctx()).filter(|d| *d != Do::Edit || picked == 1) {
            out = Some(d);
            ui.close();
        }
    });
    out
}

/// Copy, Edit and Delete keys, shared by the sheet and the preview.
fn action_key(ctx: &egui::Context) -> Option<Do> {
    ctx.input(|i| {
        // Windows' copy shortcut reaches egui as a Copy event, not as the C key.
        if i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
            Some(Do::Copy)
        } else if i.key_pressed(Key::Delete) {
            Some(Do::Delete)
        } else if i.key_pressed(Key::E) && i.modifiers.is_none() {
            Some(Do::Edit)
        } else {
            None
        }
    })
}

// ---------- preview ----------

impl Dashboard {
    fn preview_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some((i, shot)) = self.preview.as_ref().and_then(|p| self.index_of(p)).map(|i| (i, self.shots[i].clone())) else {
            self.preview = None;
            return;
        };
        let total = self.shots.len();
        let mut act = None;
        let mut close = false;
        let mut go = None;
        // Asked before the menu is drawn: Esc closes it there, and only it.
        let menu_open = egui::Popup::is_any_open(&ctx);

        egui::Frame::new().fill(ui::RAIL).inner_margin(egui::Margin::symmetric(24, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_height(36.0);
                close = ui::button(ui, Some(Icon::Left), "Back", Kind::Normal, false, "Back to the sheet (Esc)").clicked();
                ui.add_space(8.0);
                ui.label(egui::RichText::new((total - i).to_string()).font(ui::semibold(24.0)).color(ui::AMBER));
                let width = ui.max_rect().width();
                let text = if width > 900.0 { shot_title(&shot) } else { shot.time.clone() };
                ui.label(egui::RichText::new(text).size(16.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| act = self.actions(ui, 1, width - 100.0));
            });
        });

        let area = ui.available_rect_before_wrap();
        let room = Rect::from_min_max(area.min + Vec2::new(64.0, 20.0), area.max - Vec2::new(64.0, 44.0));
        let p = ui.painter().clone();
        let mut info = shot.name.clone();
        // Until the full picture is read, its thumbnail stands in at the same place and size.
        let full = self.full.as_ref().and_then(|(_, t)| t.clone());
        let tex = match &full {
            Some(Ok(tex)) => Some(tex.clone()),
            Some(Err(())) => None,
            None => self.thumb(&shot, 0.0).ok().flatten(),
        };
        if let (Some(tex), Some(px)) = (tex, self.full_px) {
            let s = px / ctx.pixels_per_point();
            let k = (room.width() / s.x).min(room.height() / s.y).min(1.0);
            let pic = Rect::from_center_size(room.center(), s * k);
            p.image(tex.id(), pic, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            let resp = ui.interact(pic, Id::unique("preview picture"), Sense::click());
            act = act.or(shot_menu(&resp, resp.secondary_clicked(), 1));
            info = format!("{} × {}   {}", px.x, px.y, shot.name);
        }
        match full {
            Some(Err(())) => {
                p.text(room.center(), Align2::CENTER_CENTER, "This file can't be read. It may have been moved or changed.", ui::regular(16.0), ui::MUTED);
            }
            _ => {}
        }
        p.text(Pos2::new(area.center().x, area.max.y - 22.0), Align2::CENTER_CENTER, info, ui::semibold(14.0), ui::AMBER);

        for (icon, x, target, label) in [
            (Icon::Left, area.min.x + 32.0, i.checked_sub(1), "Newer"),
            (Icon::Right, area.max.x - 32.0, (i + 1 < total).then_some(i + 1), "Older"),
        ] {
            if let Some(t) = target {
                let r = Rect::from_center_size(Pos2::new(x, room.center().y), Vec2::new(36.0, 36.0));
                let clicked = ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| ui::button(ui, Some(icon), label, Kind::Normal, true, label).clicked()).inner;
                if clicked {
                    go = Some(t);
                }
            }
        }

        if ctx.memory(|m| m.focused()).is_none() && !menu_open {
            act = act.or(action_key(&ctx));
            ctx.input(|k| {
                close |= k.key_pressed(Key::Escape) || k.key_pressed(Key::Space) || k.key_pressed(Key::Enter);
                if k.key_pressed(Key::ArrowLeft) {
                    go = i.checked_sub(1);
                }
                if k.key_pressed(Key::ArrowRight) && i + 1 < total {
                    go = Some(i + 1);
                }
            });
        }
        if let Some(d) = act {
            if self.picks.len() != 1 || !self.picks.contains(&shot.path) {
                self.pick_only(&shot.path);
            }
            self.act(d);
        } else if close {
            self.preview = None;
            self.full = None;
        } else if let Some(t) = go {
            self.open_preview(t);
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
    ui.spacing_mut().item_spacing.x = 5.0;
    for k in order {
        let g = ui.painter().layout_no_wrap(k.clone(), ui::semibold(14.0), ui::BONE);
        let (r, _) = ui.allocate_exact_size(Vec2::new((g.size().x + 16.0).max(28.0), 26.0), Sense::hover());
        ui.painter().rect_filled(r, 4.0, ui::RAIL);
        ui.painter().rect_stroke(r, 4.0, Stroke::new(1.0, ui::RAISED_HOVER), StrokeKind::Inside);
        ui.painter().galley(r.center() - g.size() / 2.0, g, ui::BONE);
    }
}

fn rule(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, ui::RULE);
}

/// A settings row: title and explanation on the left, its control on the right.
fn row(ui: &mut egui::Ui, title: &str, body: &str, error: Option<&String>, control: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    // Measured first, so the text and the control share one centre line.
    let mut lines = vec![(title, ui::semibold(17.0), ui::BONE), (body, ui::regular(15.0), ui::MUTED)];
    lines.extend(error.map(|e| (e.as_str(), ui::regular(15.0), ui::ERROR)));
    let w = ui.available_width();
    let tw = w * 0.56;
    let gap = 2.0;
    let text_h = lines.iter().map(|(t, f, c)| ui.painter().layout(t.to_string(), f.clone(), *c, tw).size().y + gap).sum::<f32>() - gap;
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, text_h.max(36.0)), Sense::hover());
    let text = Rect::from_min_size(Pos2::new(r.min.x, r.center().y - text_h / 2.0), Vec2::new(tw, text_h));
    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(Layout::top_down(Align::Min)));
    left.spacing_mut().item_spacing.y = gap;
    for (t, f, c) in lines {
        left.label(egui::RichText::new(t).font(f).color(c));
    }
    let right = r.with_min_x(r.min.x + tw);
    control(&mut ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center))));
    ui.add_space(12.0);
    rule(ui);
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
            egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 28, top: 20, bottom: 36 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(720.0));
                ui.label(egui::RichText::new("Settings").font(ui::semibold(30.0)));
                ui.add_space(20.0);

                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Shortcuts").font(ui::semibold(22.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui::button(ui, None, "Reset to defaults", Kind::Normal, false, "").clicked() {
                            self.stop_recording();
                            match ipc::send(ipc::RESET_SHORTCUTS, "") {
                                Some(1) => self.toast("Shortcuts reset", false),
                                Some(_) => self.toast(ipc::read_last_error(), true),
                                None => self.toast("NFShot isn't running in the background. Start it, then try again.", true),
                            }
                            self.row_errors.clear();
                            self.settings = settings::load();
                            self.errors = settings::load_hotkey_errors();
                        }
                    });
                });
                ui.label(egui::RichText::new("They work anywhere in Windows, even with this window closed.").color(ui::MUTED));
                ui.add_space(6.0);
                rule(ui);
                for action in Action::ALL {
                    let error = self.row_errors.get(&action).or_else(|| self.errors.get(&action)).cloned();
                    let recording = self.recording.as_ref().map(|r| r.action) == Some(action);
                    row(ui, action.label(), action.description(), error.as_ref(), |ui| {
                        if recording {
                            if ui::button(ui, None, "Cancel", Kind::Normal, false, "").clicked() {
                                self.stop_recording();
                            }
                            let held = modifiers_now();
                            let text = if held.is_empty() {
                                "Press the new keys…".to_string()
                            } else {
                                format!("{} + …", held.iter().map(|m| pretty_key(m)).collect::<Vec<_>>().join(" + "))
                            };
                            ui.label(egui::RichText::new(text).font(ui::semibold(15.0)).color(ui::AMBER));
                        } else {
                            if ui::button(ui, None, "Change", Kind::Normal, false, "").clicked() {
                                self.stop_recording();
                                self.row_errors.remove(&action);
                                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SNAPSHOT};
                                // SAFETY: clears the "pressed since last call" bit.
                                unsafe { GetAsyncKeyState(VK_SNAPSHOT as i32) };
                                ipc::send(ipc::RECORDING, "1");
                                self.recording = Some(Recording { action });
                            }
                            ui.add_space(8.0);
                            key_chips(ui, self.settings.shortcut(action));
                        }
                    });
                }

                ui.add_space(32.0);
                ui.label(egui::RichText::new("General").font(ui::semibold(22.0)));
                ui.add_space(6.0);
                rule(ui);
                let on = self.start_with_windows;
                row(ui, "Start with Windows", "Waits in the tray when you sign in, so your shortcuts are ready.", None, |ui| {
                    if ui::switch(ui, "Start with Windows", on) {
                        match autostart::set(!on) {
                            Ok(()) => self.start_with_windows = !on,
                            Err(e) => self.toast(format!("Windows didn't allow the change: {e}"), true),
                        }
                    }
                });
                let on = self.settings.play_sound;
                row(ui, "Capture sound", "A camera shutter when a shot is saved.", None, |ui| {
                    if ui::switch(ui, "Capture sound", on) {
                        self.change_settings(|s| s.play_sound = !on);
                        if !on {
                            crate::sound::play_shutter();
                        }
                    }
                });
                let on = self.settings.copy_to_clipboard;
                row(ui, "Copy new shots", "Every new shot is also on the clipboard, ready to paste.", None, |ui| {
                    if ui::switch(ui, "Copy new shots", on) {
                        self.change_settings(|s| s.copy_to_clipboard = !on);
                    }
                });
            });
        });
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        self.settings = settings::load();
        change(&mut self.settings);
        if let Err(e) = settings::save(&self.settings) {
            self.toast(format!("The setting couldn't be saved: {e}"), true);
        }
    }

    fn toast_area(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let life = if t.undo { UNDO_TIME } else { Duration::from_millis(if t.error { 7000 } else { 2600 }) };
        if t.at.elapsed() > life {
            self.toast = None;
            return self.flush_deletes();
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        let (msg, error, undo) = (t.msg.clone(), t.error, t.undo);
        let mut undone = false;
        egui::Area::new(Id::unique("toast")).order(Order::Foreground).anchor(Align2::CENTER_BOTTOM, [0.0, -24.0]).show(ctx, |ui| {
            let margin = if undo { egui::Margin { left: 18, right: 8, top: 7, bottom: 7 } } else { egui::Margin::symmetric(18, 12) };
            let frame = egui::Frame::new().fill(ui::RAISED).stroke(Stroke::new(1.0, if error { ui::ERROR } else { ui::RAISED_HOVER }));
            frame.corner_radius(6.0).inner_margin(margin).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_max_width(520.0);
                    if undo {
                        ui.set_height(36.0);
                    }
                    ui.label(egui::RichText::new(msg).size(16.0).color(if error { ui::ERROR } else { ui::BONE }));
                    if undo {
                        ui.add_space(10.0);
                        undone = ui::button(ui, Some(Icon::Undo), "Undo", Kind::Primary, false, "").clicked();
                    }
                });
            });
        });
        let key = undo && self.editor.is_none() && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Z));
        if undone || key {
            self.undo_delete();
        }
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

// ---------- smoke test: the real window code, hidden, photographed ----------

/// Walks through the app's states in a hidden window. With NFSHOT_SHOTS set, saves a
/// picture of each one there, so the interface can be looked at without showing it.
#[derive(Default)]
struct Smoke {
    step: usize,
    frames: u32,
    waiting: bool,
    /// Frames in a row with nothing left to load.
    settled: u32,
    since: Option<Instant>,
    shot: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<egui::ColorImage>>>>,
}

impl Dashboard {
    fn smoke_step(&mut self, ctx: &egui::Context) {
        const STEPS: [&str; 13] = [
            "sheet", "multi", "scrolled", "deleted", "preview", "editor", "editor-crop", "editor-discard", "settings", "recording", "history", "menu", "empty",
        ];
        ctx.request_repaint();
        let mut s = self.smoke.take().expect("smoke mode");
        let shot = s.shot.lock().expect("not poisoned").take();
        s.frames += 1;
        s.since.get_or_insert_with(Instant::now);
        if let (Some(img), Some(dir)) = (shot, std::env::var_os("NFSHOT_SHOTS")) {
            let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            let path = Path::new(&dir).join(format!("{:02}-{}.png", s.step + 1, STEPS[s.step]));
            if let Some(out) = RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, raw) {
                let _ = out.save(path);
            }
            s.frames = 10_000;
        }
        let loading = s.since.is_none_or(|t| t.elapsed() < Duration::from_millis(900))
            || self.shots_folder.is_empty()
            || self.opening.is_some()
            || self.thumbs.values().any(|t| matches!(t, Thumb::Loading))
            || self.full.as_ref().is_some_and(|(_, t)| t.is_none());
        // Thumbnails are only asked for once their frames are drawn, so give it a few.
        s.settled = if loading { 0 } else { s.settled + 1 };
        if s.frames >= 10_000 || (s.waiting && s.frames > 4000) {
            s.step += 1;
            (s.frames, s.waiting, s.settled, s.since) = (0, false, 0, None);
            if s.step == STEPS.len() {
                let ready = self.thumbs.values().filter(|t| matches!(t, Thumb::Ready(_))).count();
                eprintln!("SMOKE dashboard: {} states shown, {ready} thumbnails loaded", STEPS.len());
                std::process::exit(0);
            }
            self.smoke_enter(ctx, STEPS[s.step]);
        } else if !s.waiting && s.settled > 15 && s.frames > 40 {
            s.waiting = true;
            if std::env::var_os("NFSHOT_SHOTS").is_some() {
                let slot = s.shot.clone();
                ctx.request_screenshot(move |img| *slot.lock().expect("not poisoned") = Some(img));
            } else {
                s.frames = 9_999;
            }
        }
        self.smoke = Some(s);
    }

    fn smoke_enter(&mut self, ctx: &egui::Context, state: &str) {
        match state {
            "multi" => {
                self.anchor = self.shots.get(1).map(|s| s.path.clone());
                self.pick_range(4.min(self.shots.len().saturating_sub(1)));
            }
            "scrolled" => {
                let i = 13.min(self.shots.len().saturating_sub(1));
                let path = self.shots[i].path.clone();
                self.pick_only(&path);
                self.scroll_to = Some(path);
            }
            "deleted" => self.act(Do::Delete),
            "preview" => {
                self.undo_delete();
                self.open_preview(0);
            }
            "editor" => self.act(Do::Edit),
            "editor-crop" => {
                use crate::bake::{Ann, IRect, Pt, Tool};
                let ed = self.editor.as_mut().expect("editor is open");
                let (w, h) = (ed.canvas.frame.width() as f32, ed.canvas.frame.height() as f32);
                let mut a = Ann::new(Tool::Arrow, Pt { x: w * 0.3, y: h * 0.35 }, [0xef, 0x44, 0x44], 2);
                a.b = Pt { x: w * 0.55, y: h * 0.55 };
                ed.canvas.push(ctx, a);
                let mut b = Ann::new(Tool::Blur, Pt { x: w * 0.6, y: h * 0.3 }, [0, 0, 0], 2);
                b.b = Pt { x: w * 0.8, y: h * 0.5 };
                ed.canvas.push(ctx, b);
                let mut t = Ann::new(Tool::Text, Pt { x: w * 0.22, y: h * 0.24 }, [0xfa, 0xcc, 0x15], 2);
                t.text = "Look here".into();
                ed.canvas.push(ctx, t);
                ed.crop = Some(IRect { x: (w * 0.15) as u32, y: (h * 0.15) as u32, w: (w * 0.7) as u32, h: (h * 0.6) as u32 });
            }
            "editor-discard" => {
                self.editor.as_mut().expect("editor is open").may_leave();
            }
            "settings" => {
                self.editor = None;
                self.preview = None;
                self.view = View::Settings;
                self.row_errors.insert(Action::Window, "Another app is already using this shortcut. Pick different keys.".into());
            }
            "recording" => self.recording = Some(Recording { action: Action::Region }),
            "history" => {
                self.recording = None;
                let old = self.months.as_ref().and_then(|m| m.months.iter().find(|x| x.folder != m.current)).map(|m| m.folder.clone());
                self.show_month(old.unwrap_or_else(|| self.current_folder()));
            }
            "menu" => {
                let at = self.cells[&self.shots[1].path].center();
                let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
                self.inject = vec![egui::Event::PointerMoved(at), b(true), b(false)];
            }
            "empty" => {
                self.gone.extend(self.shots.iter().map(|s| s.path.clone()));
                self.shots.clear();
                self.clear_picks();
                self.view = View::Month(self.current_folder());
                self.shots_folder = self.current_folder();
                self.poll_pending = true; // keep the list from being read again
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(date: &str, n: usize) -> ShotInfo {
        ShotInfo { path: format!("{date}-{n}"), name: String::new(), date: date.into(), time: "10:00".into(), ts: 0 }
    }

    #[test]
    fn arrow_keys_follow_the_strips() {
        // Day one: 4 shots (3 + 1). Day two: 2 shots.
        let mut s: Vec<_> = (0..4).map(|n| shot("2026-12-23", n)).collect();
        s.extend((0..2).map(|n| shot("2026-12-22", n)));
        let d = strips(&s);
        assert_eq!(d[0].1, vec![vec![0, 1, 2], vec![3]]);
        assert_eq!(d[1].1, vec![vec![4, 5]]);
        assert_eq!(neighbour(&d, 2, Key::ArrowDown), 3, "a short strip: its last shot");
        assert_eq!(neighbour(&d, 3, Key::ArrowDown), 4, "on to the next day");
        assert_eq!(neighbour(&d, 5, Key::ArrowUp), 3);
        assert_eq!(neighbour(&d, 0, Key::ArrowLeft), 0);
        assert_eq!(neighbour(&d, 5, Key::ArrowRight), 5);
        assert_eq!(neighbour(&d, 5, Key::ArrowDown), 5);
    }
}
