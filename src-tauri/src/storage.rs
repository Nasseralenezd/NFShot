//! Where screenshots live on disk: Documents\NFShot\MM-YYYY\NFShot_<date>_<time>.png

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone};
use serde::Serialize;
use image::RgbaImage;

const FILE_PREFIX: &str = "NFShot_";

#[derive(Serialize, Clone)]
pub struct MonthInfo {
    pub folder: String,
    pub year: i32,
    pub month: u32,
    pub count: usize,
}

#[derive(Serialize, Clone)]
pub struct MonthsResponse {
    /// Folder name for the current month, e.g. "11-2026" (may not exist yet).
    pub current: String,
    pub root: String,
    /// Every month folder on disk, newest first (includes current if it exists).
    pub months: Vec<MonthInfo>,
}

#[derive(Serialize, Clone)]
pub struct ShotInfo {
    pub path: String,
    /// Small cached JPEG for the dashboard grid (None if it couldn't be made).
    pub thumb: Option<String>,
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
    img.save(&path)
        .map_err(|e| format!("Couldn't save screenshot: {e}"))?;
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

/// Lists a month's screenshots, newest first, making any missing thumbnails
/// (a few at a time in parallel) in `cache`.
pub fn list_shots(folder: &str, cache: &Path) -> Result<Vec<ShotInfo>, String> {
    if parse_month_folder(folder).is_none() {
        return Err(format!("Not a month folder: {folder}"));
    }
    let dir = root()?.join(folder);
    let mut shots: Vec<ShotInfo> = image_files(&dir)
        .into_iter()
        .filter_map(|p| shot_info(&p))
        .collect();
    shots.sort_by(|a, b| b.ts.cmp(&a.ts));

    let workers = std::thread::available_parallelism().map(|n| n.get().min(4)).unwrap_or(2);
    let chunk = shots.len().div_ceil(workers).max(1);
    std::thread::scope(|s| {
        for part in shots.chunks_mut(chunk) {
            s.spawn(move || {
                for shot in part {
                    shot.thumb = ensure_thumb(cache, Path::new(&shot.path))
                        .map(|p| p.to_string_lossy().to_string());
                }
            });
        }
    });
    Ok(shots)
}

const THUMB_WIDTH: u32 = 480;

/// <cache>/thumbs/<MM-YYYY>/<file stem>.jpg
fn thumb_path(cache: &Path, shot: &Path) -> Option<PathBuf> {
    let folder = shot.parent()?.file_name()?;
    let stem = shot.file_stem()?;
    Some(cache.join("thumbs").join(folder).join(stem).with_extension("jpg"))
}

/// Writes a thumbnail from an image already in memory (used right after a capture).
pub fn write_thumb(cache: &Path, shot: &Path, img: &RgbaImage) -> Option<PathBuf> {
    let out = thumb_path(cache, shot)?;
    fs::create_dir_all(out.parent()?).ok()?;
    let h = (img.height() as u64 * THUMB_WIDTH as u64 / img.width().max(1) as u64).max(1) as u32;
    let small = image::imageops::thumbnail(img, THUMB_WIDTH.min(img.width()), h.min(img.height()));
    let rgb = image::DynamicImage::ImageRgba8(small).to_rgb8();
    let file = fs::File::create(&out).ok()?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 82);
    enc.encode_image(&rgb).ok()?;
    Some(out)
}

/// Returns the thumbnail, creating it if missing or older than the screenshot.
fn ensure_thumb(cache: &Path, shot: &Path) -> Option<PathBuf> {
    let out = thumb_path(cache, shot)?;
    let fresh = match (fs::metadata(&out), fs::metadata(shot)) {
        (Ok(t), Ok(s)) => t.modified().ok()? >= s.modified().ok()?,
        _ => false,
    };
    if fresh {
        return Some(out);
    }
    let img = image::open(shot).ok()?.to_rgba8();
    write_thumb(cache, shot, &img)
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
        thumb: None,
        name,
        date: dt.format("%Y-%m-%d").to_string(),
        time: dt.format("%H:%M").to_string(),
        ts: dt.timestamp_millis(),
    })
}

/// Only allow file operations on images inside the NFShot folder.
pub fn ensure_inside_root(path: &str) -> Result<PathBuf, String> {
    let root = root()?;
    let p = PathBuf::from(path);
    let canon = p.canonicalize().map_err(|_| "File not found".to_string())?;
    let root_canon = root.canonicalize().map_err(|_| "NFShot folder not found".to_string())?;
    if canon.starts_with(&root_canon) {
        Ok(p)
    } else {
        Err("That file isn't in the NFShot folder".into())
    }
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
    fn month_folder_naming() {
        let dt = Local.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        assert_eq!(month_folder_name(&dt), "12-2026");
        let dt = Local.with_ymd_and_hms(2027, 1, 5, 9, 0, 0).unwrap();
        assert_eq!(month_folder_name(&dt), "01-2027");
    }
}
