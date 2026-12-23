//! Where screenshots live on disk: Documents\NFShot\MM-YYYY\NFShot_<date>_<time>.png

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone};
use serde::Serialize;
use image::RgbaImage;

const FILE_PREFIX: &str = "NFShot_";

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct MonthInfo {
    pub folder: String,
    pub year: i32,
    pub month: u32,
    pub count: usize,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct MonthsResponse {
    /// Folder name for the current month, e.g. "11-2026" (may not exist yet).
    pub current: String,
    pub root: String,
    /// Every month folder on disk, newest first (includes current if it exists).
    pub months: Vec<MonthInfo>,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct ShotInfo {
    pub path: String,
    pub name: String,
    /// "YYYY-MM-DD"
    pub date: String,
    /// "HH:MM"
    pub time: String,
    /// Unix milliseconds, used for sorting.
    pub ts: i64,
}

pub fn root() -> Result<PathBuf, String> {
    // Override for testing, so test shots don't land in the real Documents folder.
    if let Some(dir) = std::env::var_os("NFSHOT_ROOT") {
        return Ok(PathBuf::from(dir));
    }
    let docs = dirs::document_dir().ok_or("Couldn't find your Documents folder")?;
    Ok(docs.join("NFShot"))
}

pub fn month_folder_name<Tz: TimeZone>(dt: &DateTime<Tz>) -> String {
    format!("{:02}-{}", dt.month(), dt.year())
}

/// Parses "MM-YYYY" into (year, month). Anything else is rejected, which also
/// keeps callers from passing paths like "..\\..".
pub fn parse_month_folder(name: &str) -> Option<(i32, u32)> {
    let (m, y) = name.split_once('-')?;
    if m.len() != 2 || y.len() != 4 {
        return None;
    }
    let month: u32 = m.parse().ok()?;
    let year: i32 = y.parse().ok()?;
    (1..=12).contains(&month).then_some((year, month))
}

/// Saves into the folder for the current month, creating it on first use.
pub fn save(img: &RgbaImage) -> Result<PathBuf, String> {
    let now = Local::now();
    let dir = root()?.join(month_folder_name(&now));
    fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let name = format!("{FILE_PREFIX}{}.png", now.format("%Y-%m-%d_%H-%M-%S-%3f"));
    let path = dir.join(name);
    // Under another name until it's complete, so an open dashboard never lists half a file.
    let part = path.with_extension("part");
    let done = img
        .save_with_format(&part, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
        .and_then(|_| fs::rename(&part, &path).map_err(|e| e.to_string()));
    if let Err(e) = done {
        let _ = fs::remove_file(&part);
        return Err(format!("Couldn't save screenshot: {e}"));
    }
    Ok(path)
}

pub fn list_months() -> Result<MonthsResponse, String> {
    let root = root()?;
    let mut months = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let folder = entry.file_name().to_string_lossy().to_string();
            if let Some((year, month)) = parse_month_folder(&folder) {
                let count = image_files(&entry.path()).len();
                months.push(MonthInfo { folder, year, month, count });
            }
        }
    }
    // Sort by real date, not by string ("12-2025" must come before "01-2026").
    months.sort_by(|a, b| (b.year, b.month).cmp(&(a.year, a.month)));
    Ok(MonthsResponse {
        current: month_folder_name(&Local::now()),
        root: root.to_string_lossy().to_string(),
        months,
    })
}

/// Lists a month's screenshots, newest first. Only reads the folder, so it's quick
/// however many shots there are; thumbnails are made when they're needed.
pub fn list_shots(folder: &str) -> Result<Vec<ShotInfo>, String> {
    if parse_month_folder(folder).is_none() {
        return Err(format!("Not a month folder: {folder}"));
    }
    let dir = root()?.join(folder);
    let mut shots: Vec<ShotInfo> = image_files(&dir).into_iter().filter_map(|p| shot_info(&p)).collect();
    shots.sort_by(|a, b| b.ts.cmp(&a.ts));
    Ok(shots)
}

/// Wide enough for three frames across a 4K window.
pub const THUMB_WIDTH: u32 = 960;

/// <cache>/thumbs/<MM-YYYY>/<file stem>.960.jpg (0.2 and older kept 480 px ones
/// without the number; they're removed when the new one is written)
fn thumb_path(cache: &Path, shot: &Path) -> Option<PathBuf> {
    let folder = shot.parent()?.file_name()?;
    let stem = shot.file_stem()?;
    Some(cache.join("thumbs").join(folder).join(format!("{}.{THUMB_WIDTH}.jpg", stem.to_string_lossy())))
}

/// Writes a thumbnail from an image already in memory (used right after a capture).
pub fn write_thumb(cache: &Path, shot: &Path, img: &RgbaImage) -> Option<PathBuf> {
    let out = thumb_path(cache, shot)?;
    fs::create_dir_all(out.parent()?).ok()?;
    let h = (img.height() as u64 * THUMB_WIDTH as u64 / img.width().max(1) as u64).max(1) as u32;
    let small = image::imageops::thumbnail(img, THUMB_WIDTH.min(img.width()), h.min(img.height()));
    let rgb = image::DynamicImage::ImageRgba8(small).to_rgb8();
    // Written beside it and then renamed, so nobody reads half a file: the background
    // process and the dashboard can both be making this one.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = out.with_extension(format!("{}-{n}.part", std::process::id()));
    let file = fs::File::create(&part).ok()?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 82);
    let written = enc.encode_image(&rgb).is_ok();
    drop(enc);
    if !written || fs::rename(&part, &out).is_err() {
        let _ = fs::remove_file(&part);
        return None;
    }
    let _ = fs::remove_file(old_thumb_path(cache, shot)?);
    Some(out)
}

/// The 480 px thumbnail 0.2 and older made.
fn old_thumb_path(cache: &Path, shot: &Path) -> Option<PathBuf> {
    Some(thumb_path(cache, shot)?.with_file_name(shot.file_stem()?).with_extension("jpg"))
}

/// Thumbnails already on disk: one wide enough for `width`, or else a smaller one to
/// show meanwhile. Ones older than their screenshot don't count.
pub fn ready_thumb(cache: &Path, shot: &Path, width: u32) -> (Option<PathBuf>, Option<PathBuf>) {
    let fresh = |p: Option<PathBuf>| {
        let p = p?;
        let time = |p: &Path| fs::metadata(p).ok()?.modified().ok();
        (time(&p)? >= time(shot)?).then_some(p)
    };
    let new = fresh(thumb_path(cache, shot));
    let old = if new.is_none() { fresh(old_thumb_path(cache, shot)) } else { None };
    if width <= THUMB_WIDTH / 2 {
        (new.or(old), None)
    } else {
        (new, old)
    }
}

/// Size and time of a file, to tell whether it has changed.
pub type Stamp = Option<(u64, std::time::SystemTime)>;

pub fn stamp(path: &Path) -> Stamp {
    let m = fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Makes the thumbnail from the screenshot file.
pub fn make_thumb(cache: &Path, shot: &Path) -> Option<PathBuf> {
    write_thumb(cache, shot, &image::open(shot).ok()?.to_rgba8())
}

fn image_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
                    .unwrap_or(false)
        })
        .collect()
}

fn shot_info(path: &Path) -> Option<ShotInfo> {
    let name = path.file_name()?.to_string_lossy().to_string();
    // Prefer the timestamp in the file name; fall back to the file's modified time.
    let dt: DateTime<Local> = name
        .strip_prefix(FILE_PREFIX)
        .and_then(|rest| rest.get(..19))
        .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d_%H-%M-%S").ok())
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .or_else(|| {
            let modified = fs::metadata(path).ok()?.modified().ok()?;
            Some(DateTime::<Local>::from(modified))
        })?;
    Some(ShotInfo {
        path: path.to_string_lossy().to_string(),
        name,
        date: dt.format("%Y-%m-%d").to_string(),
        time: dt.format("%H:%M").to_string(),
        ts: dt.timestamp_millis(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_folder_parsing() {
        assert_eq!(parse_month_folder("11-2026"), Some((2026, 11)));
        assert_eq!(parse_month_folder("01-2027"), Some((2027, 1)));
        assert_eq!(parse_month_folder("13-2026"), None);
        assert_eq!(parse_month_folder("1-2026"), None);
        assert_eq!(parse_month_folder(".."), None);
        assert_eq!(parse_month_folder("..-..\\x"), None);
    }

    #[test]
    fn thumbnails_from_older_versions_are_used_until_a_bigger_one_is_needed() {
        let base = std::env::temp_dir().join(format!("nfshot-thumbs-{}", std::process::id()));
        let (cache, dir) = (base.join("cache"), base.join("11-2026"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(cache.join("thumbs/11-2026")).unwrap();
        let shot = dir.join("NFShot_2026-11-29_14-02-05-123.png");
        RgbaImage::from_pixel(1200, 600, image::Rgba([9, 9, 9, 255])).save(&shot).unwrap();
        let old = cache.join("thumbs/11-2026/NFShot_2026-11-29_14-02-05-123.jpg");
        fs::write(&old, b"old").unwrap();

        assert_eq!(ready_thumb(&cache, &shot, 480), (Some(old.clone()), None), "good enough for a small frame");
        assert_eq!(ready_thumb(&cache, &shot, 960), (None, Some(old.clone())), "shown while a bigger one is made");
        let new = make_thumb(&cache, &shot).unwrap();
        assert_eq!(ready_thumb(&cache, &shot, 960), (Some(new.clone()), None));
        assert_eq!(ready_thumb(&cache, &shot, 480), (Some(new.clone()), None));
        assert_eq!(image::image_dimensions(&new).unwrap(), (960, 480));
        assert!(!old.exists(), "the old one is replaced, not kept twice");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn month_folder_naming() {
        let dt = Local.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        assert_eq!(month_folder_name(&dt), "12-2026");
        let dt = Local.with_ymd_and_hms(2027, 1, 5, 9, 0, 0).unwrap();
        assert_eq!(month_folder_name(&dt), "01-2027");
    }
}
