//! File import without any UI: finding photos in folders and on cards, spotting duplicates, and
//! bringing them in by reference, copy or move.
//!
//! Copies are written under a temporary name, re-read and checked against the source's SHA-256,
//! and only then renamed into place. A cancelled run removes everything it created, and a move
//! deletes its sources only after the catalog has recorded the new files (`finish_move`).

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::app::{format_time, format_unix};
use crate::catalog::Exif;
use crate::metadata::{Store, store_for};

/// File types macOS can decode: common formats plus camera RAW.
pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "tif", "tiff", "dng", "nef", "nrw", "cr2", "cr3", "crw",
    "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "3fr", "iiq", "erf", "mos", "mrw", "x3f",
];

pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// Every photo under `roots` (files or folders, searched recursively), sorted by path. Hidden
/// files and app or library packages are skipped.
pub fn scan(roots: &[PathBuf], cancel: &AtomicBool) -> Vec<Candidate> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if meta.is_dir() {
            let package = [".photoslibrary", ".lrlibrary", ".app", ".laika", ".silverprint"]
                .iter()
                .any(|s| name.ends_with(s));
            if (name.starts_with('.') && !roots.contains(&path)) || package {
                continue;
            }
            if let Ok(entries) = std::fs::read_dir(&path) {
                stack.extend(entries.filter_map(Result::ok).map(|e| e.path()));
            }
        } else if meta.is_file() && !name.starts_with('.') && is_photo(&path) {
            found.push(Candidate { path, name, size: meta.len() });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// A camera card: a mounted volume with a DCIM folder.
#[derive(Clone, Debug)]
pub struct Card {
    pub name: String,
    pub path: PathBuf,
}

pub fn cards() -> Vec<Card> {
    let Ok(entries) = std::fs::read_dir("/Volumes") else { return Vec::new() };
    let mut cards: Vec<Card> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let dcim = e.path().join("DCIM");
            dcim.is_dir().then(|| Card { name: e.file_name().to_string_lossy().into_owned(), path: dcim })
        })
        .collect();
    cards.sort_by(|a, b| a.name.cmp(&b.name));
    cards
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Reference the files where they are.
    Add,
    /// Copy into the destination; the originals stay.
    Copy,
    /// Copy into the destination, then remove the originals.
    Move,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Naming {
    Original,
    /// `20260928-DSC_0412.ARW`
    DateAndOriginal,
    /// `<text>-0001.arw`
    Custom(String),
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: Mode,
    pub destination: Option<PathBuf>,
    /// Copy into `<destination>/<year>/<year-month-day>/`.
    pub dated_folders: bool,
    pub naming: Naming,
    pub skip_duplicates: bool,
}

/// What the catalog already holds, for duplicate checks.
#[derive(Default)]
pub struct Known {
    pub hashes: HashSet<String>,
    /// Lower-cased file name and size.
    pub name_size: HashSet<(String, u64)>,
    pub paths: HashSet<PathBuf>,
}

impl Known {
    /// A cheap check before import, as Lightroom does: same file already referenced, or a file
    /// of the same name and size. Exact content matches are caught during the import.
    pub fn suspected(&self, candidate: &Candidate) -> bool {
        self.paths.contains(&candidate.path)
            || self.name_size.contains(&(candidate.name.to_lowercase(), candidate.size))
    }
}

/// The camera details `probe` uses, whatever the platform decoder provides.
#[derive(Default)]
struct Camera {
    iso: Option<f64>,
    f_number: Option<f64>,
    exposure_time: Option<f64>,
    focal_length: Option<f64>,
    lens_model: Option<String>,
    camera_make: Option<String>,
    camera_model: Option<String>,
    date_time_original: Option<String>,
    gps: Option<(f64, f64)>,
}

pub struct FileInfo {
    /// The camera's As-shot white balance, for RAW files.
    pub as_shot: Option<(f32, f32)>,
    pub captured: String,
    pub captured_at: i64,
    pub exif: Exif,
    /// Rating, keywords, title, caption and develop settings from the file's XMP or IPTC (or its
    /// sidecar), as Lightroom reads them on import.
    pub xmp: Option<crate::metadata::Managed>,
}

/// Check a file decodes and read what the catalog shows about it.
pub fn probe(path: &Path) -> Option<FileInfo> {
    #[cfg(target_os = "macos")]
    let (width, height, camera) = {
        let (w, h) = crate::imaging::macos::dimensions(path)?;
        let c = crate::imaging::macos::camera_info(path).unwrap_or_default();
        let camera = Camera {
            iso: c.iso,
            f_number: c.f_number,
            exposure_time: c.exposure_time,
            focal_length: c.focal_length,
            lens_model: c.lens_model,
            camera_make: c.camera_make,
            camera_model: c.camera_model,
            date_time_original: c.date_time_original,
            gps: c.gps,
        };
        (w, h, camera)
    };
    #[cfg(not(target_os = "macos"))]
    let (width, height, camera) = {
        let (w, h) = image::image_dimensions(path).ok()?;
        (w, h, Camera::default())
    };
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    // EXIF records the camera's wall clock; without it, fall back to when the file was modified.
    let (captured, captured_at) = match camera.date_time_original.as_deref().and_then(parse_exif_time) {
        Some(secs) => (format_unix(secs), secs),
        None => (
            format_time(modified),
            modified.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        ),
    };
    let lens = camera.lens_model.clone().unwrap_or_else(|| "Unknown".into());
    #[cfg(target_os = "macos")]
    let as_shot = if crate::imaging::raw::is_raw(path) { crate::imaging::raw::as_shot(path) } else { None };
    #[cfg(not(target_os = "macos"))]
    let as_shot = None;
    let mut exif = exif_strings(camera.iso, camera.f_number, camera.exposure_time, camera.focal_length, lens, width, height);
    exif.camera = camera_name(camera.camera_make.as_deref(), camera.camera_model.as_deref());
    exif.location = camera.gps;
    let xmp = crate::metadata::read(path, as_shot).ok().map(|(m, _)| m);
    Some(FileInfo { as_shot, captured, captured_at, exif, xmp })
}

/// "Canon" + "Canon EOS R5" reads as "Canon EOS R5"; makes the model already names aren't
/// repeated.
pub fn camera_name(make: Option<&str>, model: Option<&str>) -> String {
    // "RICOH IMAGING COMPANY, LTD." and "NIKON CORPORATION" are company names, not brands.
    let make = make.map(|m| {
        let mut m = m.trim();
        for suffix in [" IMAGING COMPANY, LTD.", " CORPORATION", " Corporation", " COMPANY", " CO.,LTD.", " Co., Ltd."] {
            m = m.strip_suffix(suffix).unwrap_or(m);
        }
        m
    });
    match (make, model.map(str::trim)) {
        (Some(make), Some(model)) => {
            let brand = make.split_whitespace().next().unwrap_or(make);
            if model.to_lowercase().starts_with(&brand.to_lowercase()) {
                model.to_string()
            } else {
                format!("{make} {model}")
            }
        }
        (Some(only), None) | (None, Some(only)) => only.to_string(),
        (None, None) => String::new(),
    }
}

/// "2026:09:28 19:00:12" as seconds since the epoch, treating the camera's clock as UTC.
pub fn parse_exif_time(text: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y:%m:%d %H:%M:%S").ok().map(|t| t.and_utc().timestamp())
}

pub fn exif_strings(
    iso: Option<f64>,
    aperture: Option<f64>,
    shutter: Option<f64>,
    focal: Option<f64>,
    lens: String,
    width: u32,
    height: u32,
) -> Exif {
    let trim = |v: f64| {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    };
    Exif {
        iso: iso.map_or(String::new(), |v| format!("ISO {v:.0}")),
        focal: focal.map_or(String::new(), |v| format!("{v:.0} mm")),
        aperture: aperture.map_or(String::new(), |v| format!("ƒ/{}", trim(v))),
        shutter: shutter.filter(|v| *v > 0.0).map_or(String::new(), |v| {
            if v < 1.0 { format!("1/{:.0} s", 1.0 / v) } else { format!("{} s", trim(v)) }
        }),
        lens,
        dimensions: format!("{width} × {height}"),
        ..Exif::default()
    }
}

pub struct Imported {
    pub source: PathBuf,
    /// Where the photo lives now (the source itself when added in place).
    pub path: PathBuf,
    pub size: u64,
    pub hash: String,
    pub info: FileInfo,
    /// This run created `path` (a copy), so a rollback removes it.
    pub created: bool,
    /// The source's XMP sidecar, copied beside `path` with the photo.
    pub sidecar: Option<PathBuf>,
}

#[derive(Default)]
pub struct Report {
    pub imported: Vec<Imported>,
    pub duplicates: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Scanning,
    Importing,
    Previews,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
}

/// Import `candidates` according to `plan`, reporting progress per file. If cancelled, every
/// file this run created is removed and nothing is reported as imported.
pub fn run(
    candidates: &[Candidate],
    plan: &Plan,
    known: &Known,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Report {
    let mut report = Report::default();
    let mut seen = known.hashes.clone();
    let mut sequence = 1;
    let total = candidates.len();
    for (i, candidate) in candidates.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        progress(Progress { phase: Phase::Importing, done: i, total });
        match import_one(candidate, plan, &mut seen, &mut sequence, cancel) {
            Ok(Some(imported)) => report.imported.push(imported),
            Ok(None) => report.duplicates.push(candidate.path.clone()),
            Err(_) if cancel.load(Ordering::Relaxed) => {
                report.cancelled = true;
                break;
            }
            Err(error) => report.failed.push((candidate.path.clone(), error)),
        }
    }
    progress(Progress { phase: Phase::Importing, done: total, total });
    if report.cancelled {
        rollback(&report.imported, plan.destination.as_deref());
        report.imported.clear();
    }
    report
}

fn import_one(
    candidate: &Candidate,
    plan: &Plan,
    seen: &mut HashSet<String>,
    sequence: &mut usize,
    cancel: &AtomicBool,
) -> Result<Option<Imported>, String> {
    let hash = hash_file(&candidate.path, cancel)?;
    if plan.skip_duplicates && seen.contains(&hash) {
        return Ok(None);
    }
    let info = probe(&candidate.path).ok_or("Unsupported or damaged file")?;
    let (path, created) = match plan.mode {
        Mode::Add => (candidate.path.clone(), false),
        Mode::Copy | Mode::Move => {
            let destination = plan.destination.as_ref().ok_or("No destination folder chosen")?;
            let dir = if plan.dated_folders { destination.join(dated_folder(info.captured_at)) } else { destination.clone() };
            let target = unique(&dir.join(target_name(&plan.naming, &candidate.name, info.captured_at, *sequence)));
            *sequence += 1;
            copy_verified(&candidate.path, &target, &hash, cancel)?;
            (target, true)
        }
    };
    // A RAW's edits from another app travel in its sidecar, so it goes with the copy.
    let mut sidecar = None;
    if created
        && let (Store::Sidecar(from), Store::Sidecar(to)) = (store_for(&candidate.path), store_for(&path))
        && from.is_file()
    {
        if let Err(e) = std::fs::copy(&from, &to) {
            std::fs::remove_file(&path).ok();
            return Err(format!("Couldn't copy its XMP sidecar: {e}"));
        }
        sidecar = Some(from);
    }
    seen.insert(hash.clone());
    Ok(Some(Imported { source: candidate.path.clone(), path, size: candidate.size, hash, info, created, sidecar }))
}

/// `2026/2026-09-28`
fn dated_folder(captured_at: i64) -> PathBuf {
    let date = chrono::DateTime::from_timestamp(captured_at, 0).unwrap_or_default();
    PathBuf::from(date.format("%Y").to_string()).join(date.format("%Y-%m-%d").to_string())
}

fn target_name(naming: &Naming, original: &str, captured_at: i64, sequence: usize) -> String {
    match naming {
        Naming::Original => original.to_string(),
        Naming::DateAndOriginal => {
            let date = chrono::DateTime::from_timestamp(captured_at, 0).unwrap_or_default();
            format!("{}-{original}", date.format("%Y%m%d"))
        }
        Naming::Custom(text) => {
            let text: String = text.chars().filter(|c| !matches!(c, '/' | ':' | '\\')).collect();
            let text = if text.trim().is_empty() { "Untitled".into() } else { text.trim().to_string() };
            let ext = Path::new(original).extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
            format!("{text}-{sequence:04}{ext}")
        }
    }
}

/// `path`, or `name-1.ext`, `name-2.ext`… if it's taken.
pub fn unique(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    (1..)
        .map(|n| path.with_file_name(format!("{stem}-{n}{ext}")))
        .find(|candidate| !candidate.exists())
        .expect("an unused name exists")
}

/// Copy under a temporary name, check the copy's hash, then rename it into place.
fn copy_verified(source: &Path, target: &Path, expected: &str, cancel: &AtomicBool) -> Result<(), String> {
    let dir = target.parent().ok_or("Bad destination")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let partial = dir.join(format!(".{name}.laika-partial"));
    let result = (|| {
        std::fs::copy(source, &partial).map_err(|e| format!("Copy failed: {e}"))?;
        let file = std::fs::File::options().write(true).open(&partial).map_err(|e| e.to_string())?;
        if let Ok(modified) = std::fs::metadata(source).and_then(|m| m.modified()) {
            let _ = file.set_modified(modified);
        }
        file.sync_all().map_err(|e| format!("Couldn't write the copy to disk: {e}"))?;
        if hash_file(&partial, cancel)? != expected {
            return Err("The copy didn't match the original".to_string());
        }
        std::fs::rename(&partial, target).map_err(|e| format!("Couldn't finish the copy: {e}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// SHA-256 of a file's contents, read in 1 MB chunks. Stops early when cancelled.
pub fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let n = file.read(&mut buffer).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Remove the copies a run made (when it was cancelled or the catalog couldn't record it),
/// along with any folders under `destination` that are left empty.
pub fn rollback(imported: &[Imported], destination: Option<&Path>) {
    for file in imported.iter().filter(|f| f.created) {
        let _ = std::fs::remove_file(&file.path);
        if file.sidecar.is_some()
            && let Store::Sidecar(copy) = store_for(&file.path)
        {
            let _ = std::fs::remove_file(copy);
        }
        let Some(destination) = destination else { continue };
        let mut dir = file.path.parent();
        while let Some(d) = dir.filter(|d| d.starts_with(destination) && *d != destination) {
            // Only succeeds for an empty folder, so other files are never touched.
            if std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
}

/// For a move, remove the originals once the catalog holds the verified copies. Returns the
/// originals that couldn't be removed.
pub fn finish_move(imported: &[Imported]) -> Vec<(PathBuf, String)> {
    imported
        .iter()
        .filter(|f| f.created && f.path.exists())
        .filter_map(|f| {
            if let Some(sidecar) = &f.sidecar {
                std::fs::remove_file(sidecar).ok();
            }
            std::fs::remove_file(&f.source).err().map(|e| (f.source.clone(), e.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-ingest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small JPEG whose pixels depend on `seed`, so different seeds give different contents.
    fn photo(path: &Path, seed: u8) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let image = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([seed, (x * 4) as u8, (y * 5) as u8]));
        image.save_with_format(path, image::ImageFormat::Jpeg).unwrap();
    }

    fn card(dir: &Path, n: u8) -> PathBuf {
        let card = dir.join("CARD/DCIM/100NIKON");
        for i in 0..n {
            photo(&card.join(format!("DSC_{i:04}.JPG")), i);
        }
        std::fs::write(card.join("NOTES.TXT"), b"not a photo").unwrap();
        photo(&card.join(".hidden.jpg"), 99);
        dir.join("CARD")
    }

    fn plan(mode: Mode, destination: Option<PathBuf>) -> Plan {
        Plan { mode, destination, dated_folders: true, naming: Naming::Original, skip_duplicates: true }
    }

    #[test]
    fn scans_photos_recursively_and_skips_the_rest() {
        let dir = temp("scan");
        let card = card(&dir, 3);
        photo(&card.join("Current.laika/catalog-preview.jpg"), 99);
        photo(&card.join("Legacy.silverprint/catalog-preview.jpg"), 99);
        let found = scan(&[card], &AtomicBool::new(false));
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["DSC_0000.JPG", "DSC_0001.JPG", "DSC_0002.JPG"]);
        assert!(found.iter().all(|c| c.size > 0));
    }

    #[test]
    fn copies_are_verified_dated_and_leave_the_originals() {
        let dir = temp("copy");
        let card = card(&dir, 4);
        let candidates = scan(&[card], &AtomicBool::new(false));
        let report = run(&candidates, &plan(Mode::Copy, Some(dir.join("Pictures"))), &Known::default(), &AtomicBool::new(false), &|_| {});
        assert_eq!((report.imported.len(), report.failed.len()), (4, 0), "{:?}", report.failed);
        for file in &report.imported {
            assert!(file.source.exists(), "originals stay");
            assert!(file.path.starts_with(dir.join("Pictures")));
            assert_eq!(file.path.parent().unwrap().parent().unwrap().parent().unwrap(), dir.join("Pictures"), "year/date folders");
            assert_eq!(hash_file(&file.path, &AtomicBool::new(false)).unwrap(), file.hash);
        }
        let leftovers = scan(&[dir.join("Pictures")], &AtomicBool::new(false));
        assert_eq!(leftovers.len(), 4, "no partial files left behind");
    }

    #[test]
    fn moves_remove_originals_only_when_finished() {
        let dir = temp("move");
        let card = card(&dir, 2);
        let candidates = scan(&[card], &AtomicBool::new(false));
        let mut p = plan(Mode::Move, Some(dir.join("Pictures")));
        p.dated_folders = false;
        let report = run(&candidates, &p, &Known::default(), &AtomicBool::new(false), &|_| {});
        assert!(report.imported.iter().all(|f| f.source.exists()), "still there until the catalog commits");
        assert!(finish_move(&report.imported).is_empty());
        assert!(report.imported.iter().all(|f| !f.source.exists() && f.path.exists()));
    }

    #[test]
    fn duplicates_are_skipped_by_content_within_a_run_and_against_the_catalog() {
        let dir = temp("dupes");
        let card = card(&dir, 3);
        std::fs::copy(card.join("DCIM/100NIKON/DSC_0001.JPG"), card.join("DCIM/100NIKON/COPY_OF_0001.JPG")).unwrap();
        let candidates = scan(&[card.clone()], &AtomicBool::new(false));
        let mut known = Known::default();
        known.hashes.insert(hash_file(&card.join("DCIM/100NIKON/DSC_0002.JPG"), &AtomicBool::new(false)).unwrap());
        let report = run(&candidates, &plan(Mode::Add, None), &known, &AtomicBool::new(false), &|_| {});
        assert_eq!(report.imported.len(), 2);
        assert_eq!(report.duplicates.len(), 2, "the copy and the one already in the catalog");
        assert!(report.imported.iter().all(|f| !f.created && f.path == f.source), "added in place");
    }

    #[test]
    fn cancelling_leaves_nothing_behind() {
        let dir = temp("cancel");
        let card = card(&dir, 6);
        let candidates = scan(&[card], &AtomicBool::new(false));
        let cancel = AtomicBool::new(false);
        let report = run(&candidates, &plan(Mode::Copy, Some(dir.join("Pictures"))), &Known::default(), &cancel, &|p| {
            if p.done == 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(report.cancelled);
        assert!(report.imported.is_empty());
        let mut left = Vec::new();
        let mut stack = vec![dir.join("Pictures")];
        while let Some(p) = stack.pop() {
            if p.is_dir() {
                stack.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            } else if p.exists() {
                left.push(p);
            }
        }
        assert!(left.is_empty(), "left behind: {left:?}");
        let folders: Vec<_> = std::fs::read_dir(dir.join("Pictures")).map(|d| d.count()).into_iter().collect();
        assert!(folders.iter().all(|n| *n == 0), "empty dated folders are removed too");
    }

    #[test]
    fn names_follow_the_template_and_never_collide() {
        assert_eq!(target_name(&Naming::Original, "DSC_1.ARW", 0, 1), "DSC_1.ARW");
        assert_eq!(target_name(&Naming::DateAndOriginal, "DSC_1.ARW", 1_790_622_000, 1), "20260928-DSC_1.ARW");
        assert_eq!(target_name(&Naming::Custom("Iceland: day 2".into()), "DSC_1.ARW", 0, 7), "Iceland day 2-0007.ARW");
        let dir = temp("unique");
        std::fs::write(dir.join("a.jpg"), b"x").unwrap();
        std::fs::write(dir.join("a-1.jpg"), b"x").unwrap();
        assert_eq!(unique(&dir.join("a.jpg")), dir.join("a-2.jpg"));
    }

    /// Writes a test card to `$CARD_DIR`: 500 distinct JPEGs plus 10 exact copies.
    #[test]
    #[ignore]
    fn make_test_card() {
        let root = PathBuf::from(std::env::var("CARD_DIR").expect("set CARD_DIR"));
        let dcim = root.join("DCIM/100NIKON");
        std::fs::create_dir_all(&dcim).unwrap();
        for i in 0..500u32 {
            // The frame number is drawn as a strip of black and white blocks, so no two frames match.
            let image = image::RgbImage::from_fn(1200, 800, |x, y| {
                if y < 40 {
                    let bit = (i >> (x / 120)) & 1;
                    return if bit == 1 { image::Rgb([255, 255, 255]) } else { image::Rgb([0, 0, 0]) };
                }
                image::Rgb([(i * 7 % 256) as u8, ((x + i) % 256) as u8, ((y * 2 + i) % 256) as u8])
            });
            image.save_with_format(dcim.join(format!("DSC_{:04}.JPG", 1000 + i)), image::ImageFormat::Jpeg).unwrap();
        }
        for i in 0..10u32 {
            std::fs::copy(dcim.join(format!("DSC_{:04}.JPG", 1000 + i)), dcim.join(format!("DUP_{:04}.JPG", i))).unwrap();
        }
    }

    #[test]
    fn suspects_duplicates_by_path_or_name_and_size() {
        let mut known = Known::default();
        known.name_size.insert(("dsc_0001.jpg".into(), 100));
        let c = |name: &str, size| Candidate { path: PathBuf::from(format!("/card/{name}")), name: name.into(), size };
        assert!(known.suspected(&c("DSC_0001.JPG", 100)));
        assert!(!known.suspected(&c("DSC_0001.JPG", 101)));
    }
}
