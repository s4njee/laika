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

use sha2::{Digest, Sha256};

use crate::capture_time::CaptureTime;
use crate::catalog::Exif;
use crate::metadata::sidecar_path;

mod card;
mod volume;

pub(crate) use card::check_card;
use volume::volume_id;

/// File extensions to consider when scanning for photos.
pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "avif", "webp", "tif", "tiff", "jxl", "dng", "nef", "nrw", "cr2", "cr3", "crw",
    "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "3fr", "iiq", "erf", "mos", "mrw", "x3f",
];

pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            (!cfg!(target_family = "wasm") || !e.eq_ignore_ascii_case("jxl"))
                && EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
        })
}

pub fn is_media(path: &Path) -> bool {
    is_photo(path) || (cfg!(any(target_os = "macos", target_os = "linux")) && crate::video::is_clip(path))
}

pub fn import_failure(path: &Path, reason: &str) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    format!("Couldn't import “{name}”. {reason}")
}

pub fn source_read_error(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => "The file is missing. Reconnect its drive or choose the file at its new location.".into(),
        ErrorKind::PermissionDenied => "Access to the file was denied. Check its permissions, then try again.".into(),
        _ => format!("The file couldn't be read ({error}). Check that it's accessible, then try again."),
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScanOptions {
    pub(crate) patterns: String,
    pub(crate) minimum_kb: u64,
    pub(crate) hide_folders: bool,
    pub(crate) video: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self { patterns: String::new(), minimum_kb: 0, hide_folders: true, video: true }
    }
}

impl ScanOptions {
    fn accepts_with_patterns(&self, path: &Path, name: &str, size: u64, patterns: &[&str]) -> bool {
        !name.starts_with('.')
            && size >= self.minimum_kb.saturating_mul(1024)
            && (is_photo(path) || (self.video && is_media(path)))
            && !patterns.iter().any(|pattern| matches_pattern(pattern, name))
    }

    pub(crate) fn patterns(&self) -> Vec<&str> {
        self.patterns.split([',', ';', '\n']).map(str::trim)
            .filter(|pattern| !pattern.is_empty()).collect()
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) fn accepts_device_file(&self, name: &str, size: u64, patterns: &[&str]) -> bool {
        self.accepts_with_patterns(Path::new(name), name, size, patterns)
    }
}

/// Match a case-insensitive filename glob with `*` and `?`.
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let pattern: Vec<_> = pattern.to_lowercase().chars().collect();
    let name: Vec<_> = name.to_lowercase().chars().collect();
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => { star = Some((p + 1, n)); p += 1; }
            Some(c) if *c == '?' || *c == name[n] => { p += 1; n += 1; }
            _ => {
                let Some((next, tried)) = star else { return false };
                p = next;
                n = tried + 1;
                star = Some((p, n));
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

pub fn scan(roots: &[PathBuf], cancel: &AtomicBool) -> Vec<Candidate> {
    scan_with(roots, &ScanOptions::default(), cancel)
}

/// Search supported files recursively, excluding packages and hidden files.
pub(crate) fn scan_with(roots: &[PathBuf], options: &ScanOptions, cancel: &AtomicBool) -> Vec<Candidate> {
    scan_paths(roots, options, true, true, cancel, |_, _| {})
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn scan_watched(
    folder: &Path, recursive: bool, cancel: &AtomicBool,
    observe: impl FnMut(&Path, &std::fs::Metadata),
) -> Vec<Candidate> {
    scan_paths(&[folder.to_path_buf()], &ScanOptions::default(), recursive, false, cancel, observe)
}

fn scan_paths(
    roots: &[PathBuf], options: &ScanOptions, recursive: bool, links: bool, cancel: &AtomicBool,
    mut observe: impl FnMut(&Path, &std::fs::Metadata),
) -> Vec<Candidate> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    let mut seen_dirs = HashSet::new();
    let patterns = options.patterns();
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let meta = if links { std::fs::metadata(&path) } else { std::fs::symlink_metadata(&path) };
        let Ok(meta) = meta else { continue };
        if meta.is_dir() {
            if !recursive && !roots.contains(&path) {
                continue;
            }
            let package = [".photoslibrary", ".lrlibrary", ".app", ".laika", ".silverprint"]
                .iter().any(|s| name.ends_with(s));
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let package = package || crate::catalog_transfer::is_package(&path);
            if package || (options.hide_folders && name.starts_with('.') && !roots.contains(&path)) {
                continue;
            }
            if let Ok(real) = path.canonicalize() && seen_dirs.insert(real)
                && let Ok(entries) = std::fs::read_dir(&path)
            {
                stack.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
            }
        } else if meta.is_file() && options.accepts_with_patterns(&path, &name, meta.len(), &patterns) {
            observe(&path, &meta);
            found.push(Candidate { path, name, size: meta.len() });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    found
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Reference the files where they are.
    #[default]
    Add,
    /// Copy into the destination; the originals stay.
    Copy,
    /// Copy into the destination, then remove the originals.
    Move,
}

impl Mode {
    pub(crate) fn id(self) -> &'static str {
        match self { Self::Add => "add", Self::Copy => "copy", Self::Move => "move" }
    }

    pub(crate) fn from_id(value: &str) -> Option<Self> {
        Some(match value { "add" => Self::Add, "copy" => Self::Copy, "move" => Self::Move, _ => return None })
    }
}

pub(crate) const DATED_PATTERN: &str = "{year}/{date}";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Naming {
    #[default]
    Original,
    /// `20260928-DSC_0412.ARW`
    DateAndOriginal,
    /// `<text>-0001.arw`
    Custom(String),
    Template { pattern: String, text: String },
}

impl Naming {
    pub(crate) fn from_id(id: &str, prefix: &str) -> Self {
        match id {
            "date" => Self::DateAndOriginal,
            "custom" => Self::Custom(prefix.into()),
            _ => Self::Original,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::DateAndOriginal => "date",
            Self::Custom(_) => "custom",
            Self::Template { .. } => "template",
        }
    }

    pub(crate) fn prefix(&self) -> &str {
        match self {
            Self::Custom(prefix) | Self::Template { text: prefix, .. } => prefix,
            _ => "",
        }
    }

    pub(crate) fn pattern(&self) -> &str {
        match self {
            Self::Original => "{name}",
            Self::DateAndOriginal => "{date}-{name}",
            Self::Custom(_) => "{text}-{seq}",
            Self::Template { pattern, .. } => pattern,
        }
    }

}

#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: Mode,
    pub destination: Option<PathBuf>,
    /// Copy into `<destination>/<year>/<year-month-day>/`.
    pub dated_folders: bool,
    pub naming: Naming,
    pub skip_duplicates: bool,
    pub(crate) date_pattern: Option<String>,
    pub(crate) backup: Option<PathBuf>,
    pub(crate) verify: bool,
    /// A portable device was read into temporary files before ingest.
    pub(crate) source_is_staged: bool,
    pub(crate) include_motion: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            mode: Mode::Add, destination: None, dated_folders: false, naming: Naming::Original,
            skip_duplicates: true, date_pattern: None, backup: None, verify: true, source_is_staged: false, include_motion: true,
        }
    }
}

impl Plan {
    pub(crate) fn verifies_copies(&self) -> bool {
        self.mode == Mode::Move || (self.mode == Mode::Copy && self.verify)
    }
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
    pub(crate) fn from_catalog(catalog: &crate::catalog::Catalog) -> Self {
        let mut known = Self::default();
        for photo in catalog.photos() {
            if let Some(hash) = &photo.content_hash {
                known.hashes.insert(hash.clone());
            }
            if let Some(size) = photo.file_size {
                known.name_size.insert((photo.name.to_lowercase(), size));
            }
            if let crate::catalog::Origin::File { path } = &photo.origin {
                known.paths.insert(path.clone());
            }
        }
        known
    }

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
    capture_time: Option<CaptureTime>,
    gps: Option<(f64, f64)>,
    pub gps_altitude: Option<f64>,
    pub gps_direction: Option<f64>,
}

pub struct FileInfo {
    /// The camera's As-shot white balance, for RAW files.
    pub as_shot: Option<(f32, f32)>,
    pub capture_time: Option<CaptureTime>,
    pub exif: Exif,
    /// Rating, keywords, title, caption and develop settings from the file's XMP or IPTC (or its
    /// sidecar), as Lightroom reads them on import.
    pub xmp: Option<crate::metadata::Managed>,
}

/// A RAW's size and camera details, from FlashRaw (`imaging/flash_raw.rs`), which the `image`
/// crate can't read: `None` for a file that isn't a RAW, `Some(None)` for a RAW that can't be
/// read.
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
fn raw_camera(path: &Path) -> Option<Option<(u32, u32, Camera)>> {
    use crate::imaging::raw;
    let found = raw::is_raw(path).then(|| raw::camera(path))?;
    Some(found.map(|c| {
        let camera = Camera {
            iso: c.iso,
            f_number: c.f_number,
            exposure_time: c.exposure_time,
            focal_length: c.focal_length,
            lens_model: c.lens_model,
            camera_make: c.camera_make,
            camera_model: c.camera_model,
            capture_time: c.capture_time,
            gps: c.gps,
            gps_altitude: None,
            gps_direction: None,
        };
        (c.width, c.height, camera)
    }))
}

/// A page has no RAW files to probe: it reads what it is handed from bytes (`handed.rs`).
#[cfg(target_family = "wasm")]
fn raw_camera(_: &Path) -> Option<Option<(u32, u32, Camera)>> {
    None
}

/// Check a file decodes and read what the catalog shows about it.
pub fn probe(path: &Path) -> Option<FileInfo> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if crate::video::is_clip(path) {
        return probe_video(path).ok();
    }
    #[cfg(not(target_family = "wasm"))]
    let jpeg_xl_size = if crate::imaging::decode::is_jpeg_xl(path) {
        Some(crate::imaging::decode::jpeg_xl_dimensions(std::fs::File::open(path).ok()?)?)
    } else {
        None
    };
    #[cfg(target_family = "wasm")]
    let jpeg_xl_size: Option<(u32, u32)> = None;
    #[cfg(target_os = "macos")]
    let (width, height, camera) = {
        let (w, h) = jpeg_xl_size.or_else(|| crate::imaging::macos::dimensions(path))?;
        let c = crate::imaging::macos::camera_info(path).unwrap_or_default();
        let camera = Camera {
            iso: c.iso,
            f_number: c.f_number,
            exposure_time: c.exposure_time,
            focal_length: c.focal_length,
            lens_model: c.lens_model,
            camera_make: c.camera_make,
            camera_model: c.camera_model,
            capture_time: c.capture_time,
            gps: c.gps,
            gps_altitude: c.gps_altitude,
            gps_direction: c.gps_direction,
        };
        (w, h, camera)
    };
    #[cfg(not(target_os = "macos"))]
    let (width, height, camera) = if let Some((width, height)) = jpeg_xl_size {
        (width, height, Camera::default())
    } else if let Some(found) = raw_camera(path) {
        found?
    } else {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let (w, h) = if crate::imaging::decode::is_heif(path) {
            crate::imaging::decode::heif_dimensions(&std::fs::read(path).ok()?)?
        } else {
            image::image_dimensions(path).ok()?
        };
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let (w, h) = image::image_dimensions(path).ok()?;
        #[cfg(target_os = "linux")]
        let camera = crate::imaging::exif::read_file(path).map(|shot| Camera {
            iso: shot.iso,
            f_number: shot.f_number,
            exposure_time: shot.exposure_time,
            focal_length: shot.focal_length,
            lens_model: shot.lens_model,
            camera_make: shot.camera_make,
            camera_model: shot.camera_model,
            capture_time: shot.capture_time,
            gps: shot.gps,
            gps_altitude: shot.gps_altitude,
            gps_direction: shot.gps_direction,
        }).unwrap_or_default();
        #[cfg(not(target_os = "linux"))]
        let camera = Camera::default();
        (w, h, camera)
    };
    let lens = camera.lens_model.clone().unwrap_or_else(|| "Unknown".into());
    #[cfg(not(target_family = "wasm"))]
    let as_shot = if crate::imaging::raw::is_raw(path) { crate::imaging::raw::as_shot(path) } else { None };
    #[cfg(target_family = "wasm")]
    let as_shot = None;
    let mut exif = exif_strings(camera.iso, camera.f_number, camera.exposure_time, camera.focal_length, lens, width, height);
    exif.camera = camera_name(camera.camera_make.as_deref(), camera.camera_model.as_deref());
    exif.location = camera.gps;
    exif.gps_altitude = camera.gps_altitude;
    exif.gps_direction = camera.gps_direction;
    let xmp = crate::metadata::read(path, as_shot).ok().map(|(m, _)| m);
    let capture_time = xmp.as_ref().and_then(|managed| managed.capture_time).or(camera.capture_time);
    Some(FileInfo { as_shot, capture_time, exif, xmp })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn probe_video(path: &Path) -> Result<FileInfo, String> {
    let (video, capture_time) = crate::video::probe(path)?;
    let exif = Exif { dimensions: format!("{} × {}", video.width, video.height), video: Some(video), ..Default::default() };
    let xmp = crate::metadata::read(path, None).ok().map(|(m, _)| m);
    let capture_time = xmp.as_ref().and_then(|managed| managed.capture_time).or(capture_time);
    Ok(FileInfo { as_shot: None, capture_time, exif, xmp })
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
    pub(crate) backups: Vec<(PathBuf, bool)>,
    pub(crate) pair_raw_jpeg: Option<bool>,
    pub(crate) jpeg_on_top: Option<bool>,
    pub(crate) motions: Vec<(PathBuf, PathBuf)>,
    pub(crate) develop: Option<crate::develop_defaults::PreparedImport>,
    pub duplicates: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Scanning,
    Transferring,
    Importing,
    Previews,
    CheckingCard,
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
    run_starting_at(candidates, plan, known, 1, cancel, progress)
}

pub(crate) fn run_starting_at(
    candidates: &[Candidate],
    plan: &Plan,
    known: &Known,
    sequence: usize,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Report {
    run_with_copy(candidates, plan, known, sequence, cancel, progress, &copy_file)
}

type CopyFile<'a> = dyn Fn(&Path, &Path, Option<&str>, &AtomicBool) -> Result<(), String> + 'a;

fn run_with_copy(
    candidates: &[Candidate],
    plan: &Plan,
    known: &Known,
    mut sequence: usize,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
    copy_file: &CopyFile<'_>,
) -> Report {
    let mut report = Report::default();
    let mut seen = known.hashes.clone();
    if let Err(error) = validate_plan(plan, candidates) {
        report.failed.push((plan.backup.clone().or_else(|| plan.destination.clone()).unwrap_or_default(), error));
        return report;
    }
    let total = candidates.len();
    let started = web_time::Instant::now();
    log::info!("File import started: {total} candidates");
    for (i, candidate) in candidates.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        progress(Progress { phase: Phase::Importing, done: i, total });
        let file_started = web_time::Instant::now();
        log::info!("Import {}/{} {:?}: started", i + 1, total, candidate.name);
        let result = import_one(candidate, plan, &mut seen, &mut sequence, &mut report.backups, cancel, copy_file);
        let status = match &result {
            Ok(Some(_)) => "ready to catalog",
            Ok(None) => "duplicate",
            Err(_) if cancel.load(Ordering::Relaxed) => "canceled",
            Err(_) => "failed",
        };
        log::info!("Import {}/{} {:?}: {status} ({:.1} ms)", i + 1, total, candidate.name, elapsed_ms(file_started));
        match result {
            Ok(Some(imported)) => report.imported.push(imported),
            Ok(None) => report.duplicates.push(candidate.path.clone()),
            Err(_) if cancel.load(Ordering::Relaxed) => {
                report.cancelled = true;
                break;
            }
            Err(error) => report.failed.push((candidate.path.clone(), error)),
        }
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if !report.cancelled && plan.include_motion {
        let directory = crate::app_paths::data_dir().join("Motion Photos");
        let mut clips = Vec::new();
        for file in &report.imported {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            match crate::video::motion::extract(file, &directory, cancel) {
                Ok(Some(clip)) => {
                    report.motions.push((file.path.clone(), clip.path.clone()));
                    clips.push(clip);
                }
                Ok(None) => {}
                Err(_) if cancel.load(Ordering::Relaxed) => {
                    report.cancelled = true;
                    break;
                }
                Err(error) => report.failed.push((file.source.clone(), format!("Couldn’t extract its motion clip: {error}"))),
            }
        }
        report.imported.extend(clips);
    }
    progress(Progress { phase: Phase::Importing, done: total, total });
    if report.cancelled {
        rollback(&mut report, plan);
    }
    log::info!(
        "File import {}: {} ready, {} duplicates, {} failed ({:.1} ms)",
        if report.cancelled { "canceled" } else { "finished" },
        report.imported.len(), report.duplicates.len(), report.failed.len(), elapsed_ms(started),
    );
    report
}

fn elapsed_ms(started: web_time::Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

fn import_step<T>(candidate: &Candidate, step: &str, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    log::info!("Import {:?}: {step} started", candidate.name);
    let since = web_time::Instant::now();
    let outcome = run();
    log::info!(
        "Import {:?}: {step} {} ({:.1} ms)", candidate.name,
        if outcome.is_ok() { "finished" } else { "failed" }, elapsed_ms(since),
    );
    outcome
}

fn import_one(
    candidate: &Candidate,
    plan: &Plan,
    seen: &mut HashSet<String>,
    sequence: &mut usize,
    backups: &mut Vec<(PathBuf, bool)>,
    cancel: &AtomicBool,
    copy_file: &CopyFile<'_>,
) -> Result<Option<Imported>, String> {
    let hash = import_step(candidate, "read and hash", || hash_file(&candidate.path, cancel).map_err(|error| source_read_error(&error)))?;
    if plan.skip_duplicates && seen.contains(&hash) {
        return Ok(None);
    }
    let info = import_step(candidate, "read metadata", || {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if crate::video::is_clip(&candidate.path) {
            return probe_video(&candidate.path);
        }
        probe(&candidate.path).ok_or_else(|| {
            #[cfg(target_os = "linux")]
            if crate::imaging::decode::is_heif(&candidate.path) && !crate::imaging::heif::available() {
                return crate::imaging::heif::NEEDS_CODEC.into();
            }
            "The file is damaged or in an unsupported format. Try another copy, or convert it to JPEG or TIFF in another app.".into()
        })
    })?;
    // Both destinations use the same source checksum, including for an XMP sidecar.
    let verify = plan.verifies_copies();
    let from = sidecar_path(&candidate.path);
    let sidecar = (plan.mode != Mode::Add && from.is_file()).then_some(from);
    let sidecar_checksum = sidecar.as_ref().filter(|_| verify).map(|source| {
        hash_file(source, cancel).map_err(|error| format!("The XMP sidecar couldn't be read ({error})."))
    }).transpose()?;
    let (path, created) = match plan.mode {
        Mode::Add => (candidate.path.clone(), false),
        Mode::Copy | Mode::Move => {
            let destination = plan.destination.as_ref().ok_or("Choose a destination folder and try again.")?;
            // File dates can organize copied files without labelling the photo as dated.
            let date = info.capture_time.or_else(|| {
                let modified = std::fs::metadata(&candidate.path).ok()?.modified().ok()?;
                CaptureTime::from_file_time(modified)
            }).map(CaptureTime::date);
            let relative = if plan.dated_folders {
                date.map_or_else(PathBuf::new, |date| {
                    crate::filename::dated_folder(plan.date_pattern.as_deref().unwrap_or(DATED_PATTERN), date)
                })
            } else { PathBuf::new() };
            let dir = destination.join(relative);
            if plan.backup.is_some() { check_copy_location(destination, &dir)?; }
            let title = info.xmp.as_ref().map_or("", |metadata| metadata.title.as_str());
            let target = unique(&dir.join(target_name(&plan.naming, &candidate.name, date, title, *sequence)));
            *sequence = sequence.saturating_add(1);
            import_step(candidate, "copy and verify", || copy_file(&candidate.path, &target, verify.then_some(hash.as_str()), cancel).map_err(|error| {
                log::warn!("Couldn't copy {} to {}: {error}", candidate.path.display(), target.display());
                format!("The primary copy to “{}” failed. {error}", dir.display())
            }))?;
            (target, true)
        }
    };
    // RAW metadata and standalone capture-date sidecars travel with the copy.
    if let Some(from) = &sidecar
        && let Err(error) = copy_file(from, &sidecar_path(&path), sidecar_checksum.as_deref(), cancel)
    {
        remove_copy(&path, false, plan.destination.as_deref());
        return Err(format!("The primary XMP sidecar copy failed. {error}"));
    }
    if let Some(backup) = &plan.backup {
        let destination = plan.destination.as_deref().expect("copy destination validated");
        let relative = path.strip_prefix(destination).expect("copy is under its destination");
        let copy = || -> Result<_, String> {
            let target = unique(&backup.join(relative));
            distinct_backup(plan, backup, &candidate.path)?;
            check_copy_location(destination, path.parent().ok_or("Bad primary destination")?)?;
            check_copy_location(backup, target.parent().ok_or("Bad second destination")?)?;
            copy_file(&candidate.path, &target, verify.then_some(hash.as_str()), cancel)?;
            if let Some(from) = &sidecar
                && let Err(error) = copy_file(from, &sidecar_path(&target), sidecar_checksum.as_deref(), cancel)
            {
                remove_copy(&target, false, Some(backup));
                return Err(format!("The XMP sidecar copy failed. {error}"));
            }
            Ok(target)
        };
        match copy() {
            Ok(target) => backups.push((target, sidecar.is_some())),
            Err(error) => {
                remove_copy(&path, sidecar.is_some(), Some(destination));
                return Err(format!("The second copy failed. {error} The original was kept."));
            }
        }
    }
    seen.insert(hash.clone());
    Ok(Some(Imported { source: candidate.path.clone(), path, size: candidate.size, hash, info, created, sidecar }))
}

fn validate_plan(plan: &Plan, candidates: &[Candidate]) -> Result<(), String> {
    if plan.mode == Mode::Add {
        return if plan.backup.is_none() { Ok(()) } else { Err("Choose Copy or Move to make a second copy.".into()) };
    }
    if !plan.destination.as_ref().is_some_and(|path| !path.exists() || path.is_dir()) {
        return Err("Choose a destination folder to copy or move into.".into());
    }
    if let Some(pattern) = &plan.date_pattern && !crate::filename::valid_folder(pattern) {
        return Err("Enter a relative dated folder pattern using the listed date tokens.".into());
    }
    if let Some(backup) = &plan.backup && let Some(file) = candidates.first() {
        distinct_backup(plan, backup, &file.path)?;
    }
    Ok(())
}

fn distinct_backup(plan: &Plan, backup: &Path, source: &Path) -> Result<(), String> {
    let destination = plan.destination.as_deref().ok_or("Choose a primary destination.")?;
    if !backup.is_dir() || !destination.is_dir() {
        return Err("Reconnect both destination drives and choose existing folders.".into());
    }
    let backup_id = volume_id(backup).map_err(|error| error.to_string())?;
    let primary_id = volume_id(destination).map_err(|error| error.to_string())?;
    if backup_id == primary_id {
        return Err("Choose a second destination on a different volume from the primary destination.".into());
    }
    if !plan.source_is_staged && backup_id == volume_id(source).map_err(|error| error.to_string())? {
        return Err("Choose a second destination on a different volume from the source and primary destination.".into());
    }
    Ok(())
}

/// A pre-existing dated folder can be a link or its own mount.
fn check_copy_location(root: &Path, folder: &Path) -> Result<(), String> {
    let existing = folder.ancestors().find(|path| path.exists()).ok_or("The copy destination is unavailable.")?;
    let root_path = root.canonicalize().map_err(|error| error.to_string())?;
    let existing_path = existing.canonicalize().map_err(|error| error.to_string())?;
    if !existing_path.starts_with(root_path) {
        return Err("A dated folder points outside the chosen destination.".into());
    }
    let root_id = volume_id(root).map_err(|error| error.to_string())?;
    let actual_id = volume_id(existing).map_err(|error| error.to_string())?;
    if root_id != actual_id {
        return Err("A dated folder is on a different volume from its chosen destination.".into());
    }
    Ok(())
}

fn target_name(naming: &Naming, original: &str, date: Option<chrono::NaiveDate>, title: &str, sequence: usize) -> String {
    match naming {
        Naming::Original => original.to_string(),
        Naming::DateAndOriginal => date.map_or_else(|| original.to_string(), |date| format!("{}-{original}", date.format("%Y%m%d"))),
        Naming::Custom(text) => {
            let text: String = text.chars().filter(|c| !matches!(c, '/' | ':' | '\\')).collect();
            let text = if text.trim().is_empty() { "Untitled" } else { text.trim() };
            let ext = Path::new(original).extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
            format!("{text}-{sequence:04}{ext}")
        }
        Naming::Template { .. } => {
            let date = date.map_or_else(|| "undated".to_owned(), |date| date.format("%Y-%m-%d").to_string());
            let stem = crate::filename::stem(naming.pattern(), original, sequence, &date, title, naming.prefix());
            let ext = Path::new(original).extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
            format!("{stem}{ext}")
        }
    }
}

/// `path`, or `name-1.ext`, `name-2.ext`… if it's taken.
pub fn unique(path: &Path) -> PathBuf {
    let taken = |path: &Path| path.exists() || sidecar_path(path).exists();
    if !taken(path) {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    (1..)
        .map(|n| path.with_file_name(format!("{stem}-{n}{ext}")))
        .find(|candidate| !taken(candidate))
        .expect("an unused name exists")
}

/// Stage a copy on its destination volume, flush it, and install it without overwriting another file.
#[cfg(not(target_family = "wasm"))]
fn copy_file(source: &Path, target: &Path, expected: Option<&str>, cancel: &AtomicBool) -> Result<(), String> {
    let dir = target.parent().ok_or("Bad destination")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    let mut original = std::fs::File::open(source).map_err(|e| e.to_string())?;
    let mut buffer = vec![0; 1 << 20];
    use std::io::Write;
    loop {
        if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
        let size = original.read(&mut buffer).map_err(|e| e.to_string())?;
        if size == 0 { break; }
        staged.write_all(&buffer[..size]).map_err(|e| e.to_string())?;
    }
    if let Ok(metadata) = original.metadata() {
        if let Ok(modified) = metadata.modified() {
            let _ = staged.as_file().set_modified(modified);
        }
        let _ = staged.as_file().set_permissions(metadata.permissions());
    }
    publish_copy(staged, target, expected, cancel)
}

#[cfg(not(target_family = "wasm"))]
fn publish_copy(staged: tempfile::NamedTempFile, target: &Path, expected: Option<&str>, cancel: &AtomicBool) -> Result<(), String> {
    staged.as_file().sync_all().map_err(|e| e.to_string())?;
    if let Some(expected) = expected && hash_file(staged.path(), cancel).map_err(|e| e.to_string())? != expected {
        return Err("Checksum verification failed. The copy didn't match the original.".into());
    }
    if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
    staged.persist_noclobber(target).map_err(|error| error.error.to_string())?;
    Ok(())
}

#[cfg(target_family = "wasm")]
fn copy_file(_: &Path, _: &Path, _: Option<&str>, _: &AtomicBool) -> Result<(), String> {
    Err("Copying local files requires the desktop app.".into())
}

/// SHA-256 of a file's contents, read in 1 MB chunks. Stops early when cancelled.
pub fn hash_file(path: &Path, cancel: &AtomicBool) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Cancelled"));
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Remove the copies a run made (when it was cancelled or the catalog couldn't record it),
/// along with any folders under `destination` that are left empty.
pub fn rollback(report: &mut Report, plan: &Plan) {
    for file in &report.imported {
        discard_copy(file, plan);
    }
    for (path, sidecar) in report.backups.drain(..) {
        remove_copy(&path, sidecar, plan.backup.as_deref());
    }
    report.imported.clear();
    report.motions.clear();
}

pub(crate) fn discard_copy(file: &Imported, plan: &Plan) {
    if file.created {
        remove_copy(&file.path, file.sidecar.is_some(), plan.destination.as_deref());
    }
}

fn remove_copy(path: &Path, sidecar: bool, root: Option<&Path>) {
    let _ = std::fs::remove_file(path);
    if sidecar { let _ = std::fs::remove_file(sidecar_path(path)); }
    let Some(root) = root else { return };
    let mut dir = path.parent();
    while let Some(current) = dir.filter(|dir| dir.starts_with(root) && *dir != root) {
        if std::fs::remove_dir(current).is_err() { break; }
        dir = current.parent();
    }
}

/// For a move, remove the originals once the catalog holds the verified copies. Returns the
/// originals that couldn't be removed.
pub(crate) fn finish_move(report: &Report, plan: &Plan) -> Vec<(PathBuf, String)> {
    let mut failures = Vec::new();
    for (index, file) in report.imported.iter().enumerate().filter(|(_, file)| file.created && file.source != file.path) {
        let available = |path: &Path| path.is_file()
            && (file.sidecar.is_none() || sidecar_path(path).is_file());
        if !available(&file.path)
            || (plan.backup.is_some() && !report.backups.get(index).is_some_and(|(path, _)| available(path)))
        {
            failures.push((file.source.clone(), "A verified copy is missing".into()));
            continue;
        }
        if let Err(error) = std::fs::remove_file(&file.source) {
            failures.push((file.source.clone(), error.to_string()));
            continue;
        }
        if let Some(sidecar) = &file.sidecar && let Err(error) = std::fs::remove_file(sidecar) {
            failures.push((sidecar.clone(), error.to_string()));
        }
    }
    failures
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
        Plan { mode, destination, dated_folders: true, ..Default::default() }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn probe_prefers_the_exif_offset_then_the_gps_clock_and_leaves_scans_undated() {
        let dir = temp("capture-time");
        let tagged = dir.join("tagged.jpg");
        let gps = dir.join("gps.jpg");
        let scan = dir.join("scan.jpg");
        std::fs::write(&tagged, crate::imaging::exif::tests::capture_jpeg(Some("+12:00"))).unwrap();
        std::fs::write(&gps, crate::imaging::exif::tests::capture_jpeg(None)).unwrap();
        photo(&scan, 16);
        let tagged = probe(&tagged).unwrap().capture_time.unwrap();
        let gps = probe(&gps).unwrap().capture_time.unwrap();
        assert_eq!(tagged.offset_seconds(), Some(12 * 3600));
        assert_eq!(gps.offset_seconds(), Some(13 * 3600 + 30 * 60));
        assert_eq!(gps.date(), chrono::NaiveDate::from_ymd_opt(2026, 10, 4).unwrap());
        assert_eq!(probe(&scan).unwrap().capture_time, None);
        std::fs::remove_dir_all(dir).unwrap();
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
        assert!(finish_move(&report, &p).is_empty());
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
        assert_eq!(target_name(&Naming::Original, "DSC_1.ARW", None, "", 1), "DSC_1.ARW");
        let date = chrono::NaiveDate::from_ymd_opt(2026, 9, 28);
        assert_eq!(target_name(&Naming::DateAndOriginal, "DSC_1.ARW", date, "", 1), "20260928-DSC_1.ARW");
        assert_eq!(target_name(&Naming::Custom("Iceland: day 2".into()), "DSC_1.ARW", None, "", 7), "Iceland day 2-0007.ARW");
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

    fn copy_with_changed_byte(
        source: &Path, target: &Path, expected: Option<&str>, cancel: &AtomicBool,
    ) -> Result<(), String> {
        use std::io::Write;
        let mut data = std::fs::read(source).unwrap();
        data[5] ^= 1;
        let dir = target.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let mut staged = tempfile::NamedTempFile::new_in(dir).unwrap();
        staged.write_all(&data).unwrap();
        publish_copy(staged, target, expected, cancel)
    }

    #[test]
    fn a_single_changed_byte_flags_the_photo_and_keeps_its_original() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.jpg");
        photo(&source, 7);
        let original = std::fs::read(&source).unwrap();
        let files = scan(&[source.clone()], &AtomicBool::new(false));
        let destination = dir.path().join("Primary");
        std::fs::create_dir(&destination).unwrap();
        let mut plan = plan(Mode::Move, Some(destination.clone()));
        plan.dated_folders = false;
        plan.verify = false; // Move still verifies.
        let cancel = AtomicBool::new(false);
        let report = run_with_copy(&files, &plan, &Known::default(), 1, &cancel, &|_| {}, &copy_with_changed_byte);
        assert!(report.imported.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, source);
        assert!(report.failed[0].1.contains("Checksum verification failed"), "{:?}", report.failed);
        assert_eq!(std::fs::read_dir(destination).unwrap().count(), 0);
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }

    #[cfg(unix)]
    fn other_volume(primary: &Path) -> Option<tempfile::TempDir> {
        let primary_id = volume_id(primary).unwrap();
        std::env::var_os("LAIKA_W45_TEST_VOLUME").map(PathBuf::from).into_iter()
            .chain([PathBuf::from("/dev/shm"), PathBuf::from("/tmp")])
            .filter(|path| volume_id(path).is_ok_and(|id| id != primary_id))
            .find_map(|path| tempfile::tempdir_in(path).ok())
    }

    #[cfg(unix)]
    #[test]
    fn format_status_requires_full_card_coverage_and_copies_off_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let card = card(dir.path(), 1);
        let dcim = card.join("DCIM/100NIKON");
        // Remove the ignored files added by the fixture so this run covers the whole card.
        std::fs::remove_file(dcim.join("NOTES.TXT")).unwrap();
        std::fs::remove_file(dcim.join(".hidden.jpg")).unwrap();
        std::fs::write(sidecar_path(&dcim.join("DSC_0000.JPG")), b"<xmp/>").unwrap();
        let cancel = AtomicBool::new(false);
        let files = scan(&[card.clone()], &cancel);
        let plan = plan(Mode::Copy, Some(dir.path().join("Primary")));
        let on_card_volume = run(&files, &plan, &Known::default(), &cancel, &|_| {});
        assert!(check_card(&card, &plan, &on_card_volume, &cancel).unwrap_err().contains("on the card"));

        let Some(destination) = other_volume(dir.path()) else {
            eprintln!("No second writable volume. Only same-volume format refusal was checked.");
            return;
        };
        let mut plan = Plan { destination: Some(destination.path().to_path_buf()), ..plan };
        let report = run(&files, &plan, &Known::default(), &cancel, &|_| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(check_card(&card, &plan, &report, &cancel), Ok(()));
        let outside_dcim = card.join("unimported.jpg");
        photo(&outside_dcim, 47);
        assert!(check_card(&card, &plan, &report, &cancel).unwrap_err().contains("unimported.jpg"));
        std::fs::remove_file(outside_dcim).unwrap();
        plan.verify = false;
        assert!(check_card(&card, &plan, &report, &cancel).unwrap_err().contains("verification was off"));
    }

    #[cfg(unix)]
    #[test]
    fn second_copy_is_verified_and_rolled_back_on_both_volumes() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("Primary");
        let source = card(dir.path(), 2);
        let files = scan(&[source], &AtomicBool::new(false));
        std::fs::create_dir(&primary).unwrap();
        let mut plan = plan(Mode::Copy, Some(primary.clone()));
        plan.backup = Some(dir.path().to_path_buf());
        let refused = run(&files, &plan, &Known::default(), &AtomicBool::new(false), &|_| {});
        assert!(refused.failed[0].1.contains("different volume"));
        assert_eq!(std::fs::read_dir(&primary).unwrap().count(), 0);
        let Some(backup) = other_volume(&primary) else {
            eprintln!("Same-volume rejection checked; a second writable volume is unavailable.");
            return;
        };
        let mut staged = Plan {
            destination: Some(backup.path().to_path_buf()), backup: Some(primary.clone()),
            ..plan.clone()
        };
        assert!(distinct_backup(&staged, &primary, &files[0].path).is_err());
        staged.source_is_staged = true;
        assert!(distinct_backup(&staged, &primary, &files[0].path).is_ok());

        plan.backup = Some(backup.path().to_path_buf());
        let source_sidecar = sidecar_path(&files[0].path);
        std::fs::write(&source_sidecar, b"<xmp/>").unwrap();
        let cancel = AtomicBool::new(false);
        let mut report = run(&files, &plan, &Known::default(), &cancel, &|_| {});
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.backups.len(), 2);
        for (file, (copy, has_sidecar)) in report.imported.iter().zip(&report.backups) {
            assert_eq!(hash_file(copy, &cancel).unwrap(), file.hash);
            assert_eq!(hash_file(&file.path, &cancel).unwrap(), file.hash);
            if *has_sidecar {
                assert_eq!(std::fs::read(sidecar_path(copy)).unwrap(), b"<xmp/>");
            }
        }
        assert!(report.backups[0].1);
        rollback(&mut report, &plan);
        assert_eq!(std::fs::read_dir(&primary).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(backup.path()).unwrap().count(), 0);

        let with_corrupt_backup = |source: &Path, target: &Path, hash: Option<&str>, cancel: &AtomicBool| {
            if target.starts_with(backup.path()) {
                copy_with_changed_byte(source, target, hash, cancel)
            } else {
                copy_file(source, target, hash, cancel)
            }
        };
        let mismatch = run_with_copy(&files[..1], &plan, &Known::default(), 1, &cancel, &|_| {}, &with_corrupt_backup);
        assert!(mismatch.imported.is_empty() && mismatch.backups.is_empty());
        assert_eq!(&mismatch.failed[0].0, &files[0].path);
        assert!(mismatch.failed[0].1.contains("second copy failed"));
        assert!(mismatch.failed[0].1.contains("Checksum verification failed"));
        assert_eq!(std::fs::read_dir(&primary).unwrap().count(), 0);
        assert!(files[0].path.exists() && source_sidecar.exists());

        let cancelled = run(&files, &plan, &Known::default(), &cancel, &|progress| {
            if progress.done == 1 { cancel.store(true, Ordering::Relaxed); }
        });
        assert!(cancelled.cancelled && cancelled.imported.is_empty() && cancelled.backups.is_empty());
        assert_eq!(std::fs::read_dir(&primary).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(backup.path()).unwrap().count(), 0);
        assert!(files.iter().all(|file| file.path.exists()));
        assert!(source_sidecar.exists());

        // An unavailable subfolder on the second volume must undo the primary copy.
        plan.date_pattern = Some("Blocked".into());
        let blockage = backup.path().join("Blocked");
        std::fs::write(&blockage, b"existing file").unwrap();
        let failed = run(&files[..1], &plan, &Known::default(), &AtomicBool::new(false), &|_| {});
        assert!(failed.failed[0].1.contains("second copy failed"), "{:?}", failed.failed);
        assert!(failed.imported.is_empty() && failed.backups.is_empty());
        assert!(files[0].path.exists() && source_sidecar.exists());
        assert_eq!(std::fs::read_dir(&primary).unwrap().count(), 0);
        assert_eq!(std::fs::read(&blockage).unwrap(), b"existing file");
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
