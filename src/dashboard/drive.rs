//! Interaction test (NFSHOT_SMOKE=drive): the real dashboard in a hidden window, fed
//! real pointer and keyboard events, with a check after each step. Runs on a throwaway
//! NFSHOT_ROOT only. The clipboard is left alone (NFSHOT_QUIET).

use super::*;
use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

type Make = Box<dyn Fn(&Dashboard) -> Vec<(Event, Modifiers)>>;
type Check = Box<dyn Fn(&mut Dashboard) -> Result<(), String>>;

pub struct Drive {
    steps: Vec<(&'static str, Make, Check)>,
    at: usize,
    queue: Vec<(Event, Modifiers)>,
    settled: u32,
    since: Instant,
    failed: usize,
    pub memo: HashMap<&'static str, String>,
}

fn click(p: Pos2, m: Modifiers) -> Vec<(Event, Modifiers)> {
    let b = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: m };
    vec![(Event::PointerMoved(p), m), (b(true), m), (b(false), m)]
}

fn right_click(p: Pos2) -> Vec<(Event, Modifiers)> {
    let m = Modifiers::NONE;
    let b = |pressed| Event::PointerButton { pos: p, button: PointerButton::Secondary, pressed, modifiers: m };
    vec![(Event::PointerMoved(p), m), (b(true), m), (b(false), m)]
}

fn drag(a: Pos2, b: Pos2) -> Vec<(Event, Modifiers)> {
    let m = Modifiers::NONE;
    let btn = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: m };
    let mid = a + (b - a) * 0.5;
    vec![(Event::PointerMoved(a), m), (btn(a, true), m), (Event::PointerMoved(mid), m), (Event::PointerMoved(b), m), (btn(b, false), m)]
}

fn key(k: Key, m: Modifiers) -> Vec<(Event, Modifiers)> {
    let e = |pressed| Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers: m };
    vec![(e(true), m), (e(false), m)]
}

fn cell(d: &Dashboard, i: usize) -> Pos2 {
    d.cells.get(&d.shots[i].path).map(|r| r.center()).expect("the shot is on screen")
}

fn button(name: &str) -> Pos2 {
    ui::seen(name).unwrap_or_else(|| panic!("no button called {name} on screen")).center()
}

fn want(ok: bool, what: impl Into<String>) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.into()) }
}

fn picks_are(d: &Dashboard, want_: &[usize]) -> Result<(), String> {
    let got: Vec<usize> = d.shots.iter().enumerate().filter(|(_, s)| d.picks.contains(&s.path)).map(|(i, _)| i).collect();
    want(got == want_, format!("picked {got:?}, expected {want_:?}"))
}

/// A file name later than any in the invented screenshots.
fn chrono_free_name() -> String {
    let month = storage::list_months().map(|m| m.current).unwrap_or_default();
    let (y, m) = storage::parse_month_folder(&month).unwrap_or((2026, 12));
    format!("NFShot_{y}-{m:02}-28_23-59-59-000.png")
}

fn files_in_root() -> usize {
    storage::list_months().map(|m| m.months.iter().map(|x| x.count).sum()).unwrap_or(0)
}

impl Drive {
    pub fn new() -> Self {
        let none = Modifiers::NONE;
        let mut steps: Vec<(&'static str, Make, Check)> = Vec::new();
        let mut add = |name, make: Make, check: Check| steps.push((name, make, check));

        add("opens with the newest ringed", Box::new(|_| vec![]), Box::new(|d| picks_are(d, &[0])));
        add("click rings one", Box::new(move |d| click(cell(d, 2), none)), Box::new(|d| picks_are(d, &[2])));
        add("ctrl+click adds", Box::new(|d| click(cell(d, 4), Modifiers::CTRL)), Box::new(|d| picks_are(d, &[2, 4])));
        add("ctrl+click again removes", Box::new(|d| click(cell(d, 4), Modifiers::CTRL)), Box::new(|d| picks_are(d, &[2])));
        add("shift+click rings a range", Box::new(|d| {
            let mut e = click(cell(d, 1), Modifiers::NONE);
            e.extend(click(cell(d, 4), Modifiers::SHIFT));
            e
        }), Box::new(|d| picks_are(d, &[1, 2, 3, 4])));
        add("the corner circle adds one by mouse", Box::new(|d| {
            let mut e = click(cell(d, 1), Modifiers::NONE);
            let r = d.cells[&d.shots[3].path];
            let c = Pos2::new(r.max.x - 18.0, r.min.y + 18.0);
            // Rest on it first: it has to stay there.
            e.extend((0..12).map(|n| (Event::PointerMoved(c + Vec2::new((n % 2) as f32, 0.0)), Modifiers::NONE)));
            e.extend(click(c, Modifiers::NONE));
            e
        }), Box::new(|d| picks_are(d, &[1, 3])));
        add("escape clears", Box::new(move |_| key(Key::Escape, none)), Box::new(|d| picks_are(d, &[])));
        add("arrow starts at the newest", Box::new(move |_| key(Key::ArrowRight, none)), Box::new(|d| picks_are(d, &[0])));
        add("arrow down moves a strip", Box::new(move |_| key(Key::ArrowDown, none)), Box::new(|d| picks_are(d, &[3])));
        add("ctrl+a rings all", Box::new(|_| key(Key::A, Modifiers::CTRL)), Box::new(|d| want(d.picks.len() == d.shots.len(), "not all ringed")));
        add("ctrl+c copies several", Box::new(|_| vec![(Event::Copy, Modifiers::CTRL)]), Box::new(|d| {
            let n = d.shots.len();
            want(d.toast.as_ref().is_some_and(|t| t.msg.starts_with(&format!("{n} shots copied"))), "no copy message")
        }));
        add("buttons stay put as picks change", Box::new(move |d| {
            d.copy_at.set(button("Copy"));
            click(cell(d, 0), none)
        }), Box::new(|d| want(button("Copy") == d.copy_at.get(), "Copy moved")));
        add("copy button copies one", Box::new(move |d| {
            let mut e = click(cell(d, 0), none);
            e.extend(click(button("Copy"), none));
            e
        }), Box::new(|d| want(d.toast.as_ref().is_some_and(|t| t.msg.starts_with("Copied")), "no copy message")));

        add("right-click opens a menu for that shot", Box::new(|d| {
            right_click(cell(d, 2))
        }), Box::new(|d| {
            d.toast = None;
            want(ui::seen("menu: Copy").is_some(), "no menu")?;
            picks_are(d, &[2])
        }));
        add("Copy in the menu copies it and closes", Box::new(move |_| click(button("menu: Copy"), none)), Box::new(|d| {
            want(d.toast.as_ref().is_some_and(|t| t.msg.starts_with("Copied")), "no copy message")?;
            want(ui::seen("menu: Copy").is_none(), "the menu stayed open")?;
            picks_are(d, &[2])
        }));
        add("right-click on one of several keeps them all", Box::new(|d| {
            let mut e = click(cell(d, 0), Modifiers::CTRL);
            e.extend(right_click(cell(d, 0)));
            e
        }), Box::new(|d| {
            want(ui::seen("menu: Copy 2 shots").is_some(), "no menu for two")?;
            picks_are(d, &[0, 2])
        }));
        add("escape closes only the menu", Box::new(move |_| key(Key::Escape, none)), Box::new(|d| {
            want(ui::seen("menu: Copy 2 shots").is_none(), "the menu stayed open")?;
            picks_are(d, &[0, 2])
        }));
        add("right-click on the corner circle works too", Box::new(|d| {
            let r = d.cells[&d.shots[0].path];
            let mut e = click(cell(d, 0), Modifiers::NONE);
            e.extend(right_click(Pos2::new(r.max.x - 18.0, r.min.y + 18.0)));
            e
        }), Box::new(|d| {
            want(ui::seen("menu: Copy").is_some(), "no menu")?;
            picks_are(d, &[0])
        }));
        add("clicking elsewhere closes it", Box::new(move |d| click(Pos2::new(cell(d, 0).x, 60.0), none)), Box::new(|d| {
            want(ui::seen("menu: Copy").is_none(), "the menu stayed open")?;
            picks_are(d, &[0])
        }));

        add("delete hides it and offers undo", Box::new(move |_| key(Key::Delete, none)), Box::new(|d| {
            d.drive_memo("before", files_in_root().to_string());
            want(d.pending_delete.len() == 1 && d.toast.as_ref().is_some_and(|t| t.undo), "nothing waiting to be deleted")?;
            want(Path::new(&d.pending_delete[0]).exists(), "the file went before the undo time ran out")?;
            picks_are(d, &[0])
        }));
        add("undo brings it back", Box::new(move |_| click(button("Undo"), none)), Box::new(|d| {
            want(d.pending_delete.is_empty() && d.gone.is_empty(), "still marked deleted")?;
            picks_are(d, &[0])
        }));
        add("delete two, then wait: they go to the Recycle Bin", Box::new(|d| {
            let n = d.shots.len();
            // The two oldest shots of the month, reached with the keyboard.
            let _ = n;
            let mut e = click(cell(d, 3), Modifiers::NONE);
            e.extend(click(cell(d, 4), Modifiers::CTRL));
            e.extend(key(Key::Delete, Modifiers::NONE));
            e
        }), Box::new(|d| {
            want(d.pending_delete.len() == 2, "two should be waiting")?;
            d.drive_memo("doomed", d.pending_delete.join("|"));
            // Let the undo time pass at once.
            if let Some(t) = d.toast.as_mut() {
                t.at -= UNDO_TIME;
            }
            Ok(())
        }));
        add("they're gone from the folder", Box::new(|_| vec![]), Box::new(|d| {
            let doomed = d.drive_recall("doomed");
            want(doomed.split('|').all(|p| !Path::new(p).exists()), "a deleted file is still there")?;
            let before: usize = d.drive_recall("before").parse().unwrap_or(0);
            want(files_in_root() + 2 == before, format!("{} files left of {before}", files_in_root()))
        }));

        add("preview open while a new shot arrives", Box::new(move |d| {
            let mut e = click(cell(d, 0), none);
            e.extend(key(Key::Enter, none));
            e
        }), Box::new(|d| {
            let old = PathBuf::from(d.preview.clone().ok_or("preview isn't open")?);
            d.drive_memo("shown", old.to_string_lossy().into());
            let new = old.with_file_name(chrono_free_name());
            std::fs::copy(&old, &new).map_err(|e| e.to_string())?;
            d.drive_memo("arrived", new.to_string_lossy().into());
            d.reload();
            Ok(())
        }));
        add("delete there takes the shot shown, not the new one", Box::new(move |_| key(Key::Delete, none)), Box::new(|d| {
            let (shown, new) = (d.drive_recall("shown"), d.drive_recall("arrived"));
            want(d.shots.first().is_some_and(|s| s.path == new), "the new shot isn't in the list")?;
            want(d.pending_delete == [shown.clone()], format!("deleting {:?}", d.pending_delete))
        }));
        add("undo that", Box::new(move |_| {
            let mut e = click(button("Undo"), none);
            e.extend(key(Key::Escape, none));
            e.extend(key(Key::Escape, none));
            e
        }), Box::new(|d| {
            want(d.pending_delete.is_empty() && d.preview.is_none(), "not back on the sheet")?;
            want(Path::new(&d.drive_recall("shown")).exists(), "the shot is gone")
        }));

        add("half a file can't be read", Box::new(|d| {
            let whole = std::fs::read(d.drive_recall("shown")).expect("a test shot");
            let late = Path::new(&d.drive_recall("shown")).with_file_name(chrono_free_name().replace("-000.", "-500."));
            std::fs::write(late, &whole[..whole.len() / 2]).expect("writable");
            d.reload();
            vec![]
        }), Box::new(|d| {
            let late = d.shots.iter().find(|s| s.name.ends_with("-500.png")).map(|s| s.path.clone()).ok_or("not listed")?;
            want(matches!(d.thumbs.get(&late), Some(Thumb::Failed(_))), "it should show as unreadable")?;
            let whole = std::fs::read(d.drive_recall("shown")).map_err(|e| e.to_string())?;
            std::fs::write(&late, whole).map_err(|e| e.to_string())?;
            d.drive_memo("late", late);
            d.reload();
            Ok(())
        }));
        add("its picture appears once it's complete", Box::new(|_| vec![]), Box::new(|d| {
            want(matches!(d.thumbs.get(&d.drive_recall("late")), Some(Thumb::Ready(_))), "still unreadable")
        }));

        add("enter opens the preview", Box::new(move |d| {
            let mut e = click(cell(d, 0), none);
            e.extend(key(Key::Enter, none));
            e
        }), Box::new(|d| want(d.preview.as_deref() == Some(&d.shots[0].path), "preview isn't open")));
        add("right arrow shows the older one", Box::new(move |_| key(Key::ArrowRight, none)), Box::new(|d| want(d.preview.as_deref() == Some(&d.shots[1].path), "wrong shot")));
        add("right-click works in the preview", Box::new(|_| right_click(Pos2::new(550.0, 380.0))), Box::new(|d| {
            d.toast = None;
            want(ui::seen("menu: Copy").is_some(), "no menu")
        }));
        add("and copies the shot shown", Box::new(move |_| click(button("menu: Copy"), none)), Box::new(|d| {
            want(d.toast.as_ref().is_some_and(|t| t.msg.starts_with("Copied")), "no copy message")?;
            want(d.preview.as_deref() == Some(&d.shots[1].path), "the preview changed")
        }));
        add("escape closes only the menu there too", Box::new(move |_| {
            let mut e = right_click(Pos2::new(550.0, 380.0));
            e.extend(key(Key::Escape, none));
            e
        }), Box::new(|d| {
            want(ui::seen("menu: Copy").is_none(), "the menu stayed open")?;
            want(d.preview.is_some(), "the preview closed")
        }));
        add("the keys in the menu work while it's open", Box::new(|_| {
            let mut e = right_click(Pos2::new(550.0, 380.0));
            e.push((Event::Copy, Modifiers::CTRL));
            e
        }), Box::new(|d| {
            want(d.toast.as_ref().is_some_and(|t| t.msg.starts_with("Copied") && t.at.elapsed() < Duration::from_secs(1)), "no copy message")?;
            want(ui::seen("menu: Copy").is_none(), "the menu stayed open")
        }));
        add("escape goes back, still ringed", Box::new(move |_| key(Key::Escape, none)), Box::new(|d| {
            want(d.preview.is_none(), "preview still open")?;
            picks_are(d, &[1])
        }));

        add("e opens the editor", Box::new(move |_| key(Key::E, none)), Box::new(|d| {
            d.drive_memo("original", d.shots[1].path.clone());
            let bytes = std::fs::read(&d.shots[1].path).map(|b| b.len()).unwrap_or(0);
            d.drive_memo("bytes", bytes.to_string());
            d.drive_memo("before", files_in_root().to_string());
            want(d.editor.is_some(), "editor isn't open")
        }));
        add("drag crops", Box::new(|_| drag(Pos2::new(300.0, 290.0), Pos2::new(700.0, 540.0))), Box::new(|d| {
            let c = d.editor.as_ref().and_then(|e| e.crop).ok_or("no crop")?;
            d.drive_memo("crop", format!("{}x{}", c.w, c.h));
            want(c.w > 300 && c.h > 200, format!("crop is {}x{}", c.w, c.h))
        }));
        add("arrow tool draws", Box::new(move |_| {
            let mut e = click(button("Arrow"), none);
            e.extend(drag(Pos2::new(350.0, 340.0), Pos2::new(600.0, 490.0)));
            e
        }), Box::new(|d| want(d.editor.as_ref().is_some_and(|e| e.canvas.items.len() == 1), "nothing drawn")));
        add("ctrl+z then ctrl+y", Box::new(|_| {
            let mut e = key(Key::Z, Modifiers::CTRL);
            e.extend(key(Key::Y, Modifiers::CTRL));
            e
        }), Box::new(|d| want(d.editor.as_ref().is_some_and(|e| e.canvas.items.len() == 1), "redo didn't bring it back")));
        add("text box types and commits", Box::new(move |_| {
            let mut e = click(button("Text"), none);
            e.extend(click(Pos2::new(380.0, 340.0), none));
            e.push((Event::PointerGone, none));
            e.push((Event::Text("GG".into()), none));
            e.extend(key(Key::Enter, none));
            e
        }), Box::new(|d| {
            let items = &d.editor.as_ref().ok_or("editor closed")?.canvas.items;
            want(items.len() == 2 && items[1].ann.text == "GG", format!("{} items", items.len()))
        }));
        add("cancel asks first", Box::new(move |_| click(button("Cancel"), none)), Box::new(|d| {
            want(d.editor.is_some() && ui::seen("Discard changes").is_some(), "work was thrown away without asking")
        }));
        add("drawing more takes the question back", Box::new(move |_| {
            let mut e = click(button("Arrow"), none);
            e.extend(drag(Pos2::new(400.0, 380.0), Pos2::new(560.0, 500.0)));
            e
        }), Box::new(|_| want(ui::seen("Cancel").is_some(), "still asking")));
        add("closing the window asks first too", Box::new(|_| {
            titlebar::press_close();
            vec![]
        }), Box::new(|d| {
            want(d.editor.is_some() && ui::seen("Discard changes").is_some(), "it didn't ask")
        }));
        add("save a copy", Box::new(move |_| click(button("Save a copy"), none)), Box::new(|d| {
            want(d.editor.is_none(), "editor still open")?;
            let before: usize = d.drive_recall("before").parse().unwrap_or(0);
            want(files_in_root() == before + 1, "no new file")?;
            let bytes = std::fs::read(d.drive_recall("original")).map(|b| b.len()).unwrap_or(0);
            want(bytes.to_string() == d.drive_recall("bytes"), "the original changed")?;
            let new = d.picks.iter().next().cloned().ok_or("the copy isn't ringed")?;
            let img = image::open(&new).map_err(|e| e.to_string())?;
            want(format!("{}x{}", img.width(), img.height()) == d.drive_recall("crop"), format!("saved {}x{}", img.width(), img.height()))
        }));

        add("settings opens", Box::new(move |_| click(button("Settings"), none)), Box::new(|d| want(d.view == View::Settings, "not on Settings")));
        add("a switch saves", Box::new(move |_| click(button("Copy new shots"), none)), Box::new(|_| want(!settings::load().copy_to_clipboard, "setting not saved")));
        add("tab shows where the keyboard is", Box::new(move |_| key(Key::Tab, none)), Box::new(|d| want(d.focused, "nothing has the keyboard")));
        Drive { steps, at: 0, queue: Vec::new(), settled: 0, since: Instant::now(), failed: 0, memo: HashMap::new() }
    }
}

impl Dashboard {
    fn drive_memo(&mut self, k: &'static str, v: String) {
        if let Some(d) = self.drive.as_mut() {
            d.memo.insert(k, v);
        }
    }

    fn drive_recall(&self, k: &str) -> String {
        self.drive.as_ref().and_then(|d| d.memo.get(k)).cloned().unwrap_or_default()
    }

    /// Feeds one event per frame.
    pub fn drive_input(&mut self, raw: &mut RawInput) {
        raw.focused = true;
        if let Some((e, m)) = self.drive.as_mut().filter(|d| !d.queue.is_empty()).map(|d| d.queue.remove(0)) {
            raw.events.push(Event::ModifiersChanged(m));
            raw.events.push(e);
        }
    }

    pub fn drive_step(&mut self, ctx: &egui::Context) {
        ctx.request_repaint();
        self.focused = ctx.memory(|m| m.focused()).is_some();
        let loading = self.shots_folder.is_empty()
            || self.opening.is_some()
            || self.editor.as_ref().is_some_and(|e| e.saving)
            || self.full.as_ref().is_some_and(|(_, t)| t.is_none());
        let Some(d) = self.drive.as_mut() else { return };
        if !d.queue.is_empty() || loading {
            d.settled = 0;
            d.since = Instant::now();
            return;
        }
        d.settled += 1;
        // Long enough for scrolling, a double-click to expire, and the file worker.
        if d.settled < 12 || d.since.elapsed() < Duration::from_millis(650) {
            return;
        }
        d.settled = 0;
        d.since = Instant::now();
        let at = d.at;
        // Even positions act, odd ones check.
        if at / 2 == d.steps.len() {
            let (n, failed) = (d.steps.len(), d.failed);
            eprintln!("DRIVE: {} of {n} steps passed", n - failed);
            std::process::exit((failed > 0) as i32);
        }
        d.at += 1;
        let mut steps = std::mem::take(&mut d.steps);
        let (name, make, check) = &mut steps[at / 2];
        if at % 2 == 0 {
            let events = make(self);
            let d = self.drive.as_mut().expect("driving");
            d.queue = events;
            // Nothing to send: go straight on to the check.
            d.since = Instant::now();
        } else {
            let result = check(self);
            match &result {
                Ok(()) => eprintln!("  ok    {name}"),
                Err(e) => eprintln!("  FAIL  {name}: {e}"),
            }
            self.drive.as_mut().expect("driving").failed += result.is_err() as usize;
        }
        self.drive.as_mut().expect("driving").steps = steps;
    }
}
