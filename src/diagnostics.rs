//! Local desktop logging and explicit, local-only diagnostics export.

use crate::settings::{CATALOG, DISPLAY, EDIT_OPTIONS, EDITOR, RECENT};
use std::backtrace::Backtrace;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use log::{LevelFilter, Log, Metadata, Record};
use serde_json::{Value, json};

use crate::runtime_options::EnvSwitch;

const LOG_BYTES: u64 = 4 * 1024 * 1024;
const TIMING_BYTES: usize = 512 * 1024;
static LOGGER: OnceLock<SessionLog> = OnceLock::new();
static TIMING: Mutex<Option<TimingLog>> = Mutex::new(None);
static FRAME_TIMING: AtomicBool = AtomicBool::new(false);
static TILE_TRACING: AtomicBool = AtomicBool::new(false);
static VERBOSE: AtomicBool = AtomicBool::new(false);

struct RollingLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
    limit: u64,
}

impl RollingLog {
    fn open(path: PathBuf, limit: u64) -> io::Result<Self> {
        let file = append(&path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path,
            file: Some(file),
            written,
            limit,
        })
    }

    fn record(&mut self, line: &str) -> io::Result<()> {
        if !self.path.is_file() {
            self.file.take();
            self.written = 0;
        }
        let end = line.floor_char_boundary(line.len().min(self.limit.saturating_sub(1) as usize));
        let bytes = line[..end].trim_end_matches('\n').as_bytes();
        if self.written.saturating_add(bytes.len() as u64 + 1) > self.limit && self.written != 0 {
            // Close the handle before renaming on Windows. Reopen even if rotation failed.
            self.file.take();
            let mut rotated = self.path.as_os_str().to_os_string();
            rotated.push(".1");
            let rotated = PathBuf::from(rotated);
            let result = std::fs::rename(&self.path, &rotated);
            if result.is_err() {
                self.file = append(&self.path).ok();
            }
            result?;
            self.written = 0;
            if std::fs::metadata(&rotated).is_ok_and(|meta| meta.len() > self.limit) {
                let _ = std::fs::remove_file(rotated);
            }
        }
        let file = match &mut self.file {
            Some(file) => file,
            slot @ None => slot.insert(append(&self.path)?),
        };
        // Reserve the bytes even if a partial write fails, so a recovered writer still rotates.
        self.written = self.written.saturating_add(bytes.len() as u64 + 1);
        file.write_all(bytes)?;
        file.write_all(b"\n")
    }
}

fn append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn log_owner(dir: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("laika.log.lock"))
        .ok()
        .filter(|file| file.try_lock().is_ok())
}

struct SessionLog {
    file: Mutex<RollingLog>,
    /// Keep the main log's rotation exclusive. Another running Laika uses a separate log.
    owner: Mutex<Option<File>>,
}

impl SessionLog {
    fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let owner = log_owner(dir);
        let name = if owner.is_some() {
            "laika.log".into()
        } else {
            format!("laika-{}.log", std::process::id())
        };
        Ok(Self {
            file: Mutex::new(RollingLog::open(dir.join(name), LOG_BYTES)?),
            owner: Mutex::new(owner),
        })
    }

    fn record_local(&self, line: &str) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let Some(_gate) = crate::storage::Store::Logs.try_gate() else {
            return;
        };
        if let Ok(mut file) = self.file.lock() {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                file.limit = session_log_limit();
            }
            if let Err(error) = file.record(line) {
                eprintln!("Laika log write failed: {error}");
            }
        }
    }

    fn panic(&self, info: &std::panic::PanicHookInfo<'_>) {
        // The panic may be on a thread holding this mutex. Never wait for it here.
        if let Ok(mut log) = self.file.try_lock() {
            let line = format!(
                "{} ERROR panic: {info}\n{}",
                timestamp(),
                Backtrace::force_capture()
            );
            let _ = log.record(&line);
        }
    }
}

struct TimingLog {
    path: PathBuf,
    output: TimingOutput,
    since: web_time::Instant,
    recent: std::collections::VecDeque<String>,
    bytes: usize,
}

enum TimingOutput {
    Supplied(File),
    Managed(RollingLog),
}

impl TimingLog {
    fn record(&mut self, line: String) {
        let _ = match &mut self.output {
            TimingOutput::Supplied(file) => file.write_all(line.as_bytes()),
            TimingOutput::Managed(file) => file.record(&line),
        };
        if line.len() > TIMING_BYTES {
            return;
        }
        self.bytes += line.len();
        self.recent.push_back(line);
        while self.bytes > TIMING_BYTES {
            if let Some(old) = self.recent.pop_front() {
                self.bytes -= old.len();
            }
        }
    }
}

/// Keep a bounded copy of the records Laika writes, not the arbitrary file pointed at by
/// LAIKA_TIMING. Its prior contents may be unrelated to Laika or include private information.
pub(crate) fn note_timing(line: impl FnOnce() -> String) {
    let supplied = EnvSwitch::Timing.path();
    let external = supplied.is_some();
    let Some(path) = supplied.or_else(|| FRAME_TIMING.load(Relaxed).then(managed_timing_path))
    else {
        return;
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let _gate = if external {
        None
    } else {
        let Some(gate) = crate::storage::Store::Logs.try_gate() else {
            return;
        };
        Some(gate)
    };
    let Ok(mut state) = TIMING.lock() else { return };
    if state.as_ref().is_none_or(|log| log.path != path) {
        let output = if external {
            append(&path).map(TimingOutput::Supplied)
        } else {
            RollingLog::open(path.clone(), timing_file_limit()).map(TimingOutput::Managed)
        };
        let Ok(output) = output else { return };
        let previous = state.take();
        let (recent, bytes) = previous.map_or_else(Default::default, |log| (log.recent, log.bytes));
        let mut log = TimingLog {
            path,
            output,
            since: web_time::Instant::now(),
            recent,
            bytes,
        };
        let gpu = crate::imaging::gpu::adapter_name();
        log.record(format!(
            "GPU: {}\n",
            gpu.as_deref().unwrap_or("none; developing on the CPU")
        ));
        *state = Some(log);
    }
    let timing = state.as_mut().expect("timing opened above");
    if let TimingOutput::Managed(file) = &mut timing.output {
        file.limit = timing_file_limit();
    }
    let elapsed = timing.since.elapsed().as_secs_f64() * 1e3;
    timing.record(format!("{elapsed:>9.1} ms  {}\n", line()));
}

fn managed_timing_path() -> PathBuf {
    let active = LOGGER
        .get()
        .and_then(|logger| logger.file.lock().ok().map(|file| file.path.clone()));
    match active {
        Some(mut path) => {
            let suffix = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.strip_prefix("laika"))
                .unwrap_or("");
            path.set_file_name(format!("frame-timing{suffix}.log"));
            path
        }
        None => log_directory().join("frame-timing.log"),
    }
}

fn timing_file_limit() -> u64 {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return (crate::storage::log_budget() / 8).min(TIMING_BYTES as u64);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        TIMING_BYTES as u64
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn session_log_limit() -> u64 {
    crate::storage::log_budget().saturating_sub(2 * timing_file_limit()) / 2
}

pub(crate) fn trace_tile(line: impl FnOnce() -> String) {
    let external = EnvSwitch::TileTrace.value().is_some();
    if !external && !TILE_TRACING.load(Relaxed) {
        return;
    }
    let line = line();
    if external {
        eprintln!("{line}");
    }
    if let Some(log) = LOGGER.get() {
        log.record_local(&format!("{} TRACE Develop tiles: {line}", timestamp()));
    }
}

impl Log for SessionLog {
    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        meta.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Format before locking, so a message's Display impl cannot re-enter the file writer.
        let line = format!(
            "{} {:<5} {}: {}",
            timestamp(),
            record.level(),
            record.target(),
            record.args()
        );
        self.record_local(&line);
    }

    fn flush(&self) {
        if let Ok(mut state) = self.file.lock()
            && let Some(file) = &mut state.file
        {
            let _ = file.flush();
        }
    }
}

fn timestamp() -> impl std::fmt::Display {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn log_directory() -> PathBuf {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return crate::storage::Store::Logs.app_dir();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    EnvSwitch::Logs
        .path()
        .unwrap_or_else(crate::app_paths::log_dir)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn managed_log_name(name: &str) -> bool {
    let name = name.strip_suffix(".1").unwrap_or(name);
    matches!(name, "laika.log" | "frame-timing.log")
        || name
            .strip_prefix("laika-")
            .or_else(|| name.strip_prefix("frame-timing-"))
            .and_then(|name| name.strip_suffix(".log"))
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn managed_log_directory() -> PathBuf {
    LOGGER
        .get()
        .and_then(|logger| {
            let state = logger.file.lock().ok()?;
            state
                .path
                .parent()
                .map(|path| crate::storage::resolved(crate::storage::Store::Logs, path))
        })
        .unwrap_or_else(log_directory)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn startup_log_location() -> String {
    match LOGGER.get() {
        Some(logger) => {
            let log = logger
                .file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let path = std::path::absolute(&log.path).unwrap_or_else(|_| log.path.clone());
            format!("Log file: {}", path.display())
        }
        None => format!(
            "Laika could not write a log file in {}.",
            log_directory().display()
        ),
    }
}

/// Move the live writer and its ownership lock after Storage has committed the new path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn relocate_logs(dir: &Path) -> io::Result<()> {
    let Some(logger) = LOGGER.get() else {
        return Ok(());
    };
    let mut current = logger
        .file
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let owner = log_owner(dir);
    let name = if owner.is_some() {
        "laika.log".into()
    } else {
        format!("laika-{}.log", std::process::id())
    };
    *current = RollingLog::open(dir.join(name), session_log_limit())?;
    *logger
        .owner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = owner;
    Ok(())
}

pub(crate) fn verbose_override() -> bool {
    VERBOSE.load(Relaxed)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn apply_preferences(prefs: &crate::settings::Prefs) {
    use crate::settings::{
        FRAME_TIMING as TIMING_SETTING, LOG_LEVEL, TILE_TRACING as TRACE_SETTING,
    };
    FRAME_TIMING.store(prefs.value(&TIMING_SETTING), Relaxed);
    TILE_TRACING.store(prefs.value(&TRACE_SETTING), Relaxed);
    let saved = prefs.get(&LOG_LEVEL).parse().unwrap_or(LevelFilter::Info);
    log::set_max_level(if verbose_override() {
        saved.max(LevelFilter::Debug)
    } else {
        saved
    });
}

pub(crate) fn start(verbose: bool) {
    VERBOSE.store(verbose, Relaxed);
    log::set_max_level(if verbose {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if crate::app_paths::catalog_override().is_none() {
        crate::storage::configure(&crate::settings::Prefs::load(&crate::prefs::default_path()));
    }
    let dir = log_directory();
    let logger = match SessionLog::open(&dir) {
        Ok(logger) => logger,
        Err(error) => {
            eprintln!(
                "Laika could not open its log directory {}: {error}",
                dir.display()
            );
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let Ok(temporary) = tempfile::Builder::new().prefix("laika-logs-").tempdir() else {
                    return;
                };
                let Ok(logger) = SessionLog::open(temporary.path()) else {
                    return;
                };
                let _ = temporary.keep();
                logger
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            return;
        }
    };
    let logger = LOGGER.get_or_init(|| logger);
    if log::set_logger(logger).is_err() {
        return;
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        logger.panic(info);
        default_hook(info);
    }));

    log::info!(
        "Laika {} · {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    #[cfg(target_os = "macos")]
    log::info!(
        "macOS {} · model {}",
        command_value("/usr/bin/sw_vers", &["-productVersion"]),
        command_value("/usr/sbin/sysctl", &["-n", "hw.model"])
    );
    log::info!(
        "Display color space: {}",
        crate::imaging::space::display().name()
    );
}

#[cfg(target_os = "macos")]
fn command_value(program: &str, args: &[&str]) -> String {
    std::process::Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| "unknown".into())
}

const BUNDLE_NOTES: &str = "Laika diagnostics\n\nCreated locally at the user's request. Nothing has been uploaded.\nReview the logs before sharing. They may contain file and folder names or paths.\nThe catalog and preferences JSON files include only allowlisted diagnostic values.\nNo originals, previews, full catalog database, or unrecognized preferences are attached.\n";

fn redacted_preferences(prefs: &crate::settings::Prefs) -> Value {
    json!({
        "catalog_configured": prefs.get(&CATALOG).is_some(),
        "recent_catalog_count": prefs.get(&RECENT).len(),
        "external_editor_configured": prefs.get(&EDITOR).is_some(),
        "edit_options": prefs.value(&EDIT_OPTIONS).map(crate::external::Options::to_json),
    })
}

/// Do not copy arbitrary keys or strings from meta. For example, `ui` contains selected photo
/// and folder state, and `import_options` can include paths, author names and preset names.
fn redacted_meta(db: &crate::db::Db) -> Value {
    let option = |key, allowed: &[&str]| {
        db.meta(key)
            .filter(|value| allowed.contains(&value.as_str()))
    };
    json!({
        "schema_version": db.schema_version(),
        "meta": {
            "next_batch": db.meta("next_batch").and_then(|v| v.parse::<u64>().ok()),
            "show_subfolders": db.meta("show_subfolders").and_then(|v| v.parse::<bool>().ok()),
            "last_backup_at": db.meta("last_backup_at").and_then(|v| v.parse::<i64>().ok()),
            "backup_schedule": option("backup_schedule", &["weekly", "daily", "quit", "never"]),
            "auto_write_xmp": option("auto_write_xmp", &["on", "off"]),
            "photos_library_configured": db.meta("photos_library").is_some(),
        },
    })
}

fn snapshot_logs(logger: &SessionLog) -> Vec<(&'static str, Vec<u8>)> {
    let Ok(state) = logger.file.lock() else {
        return Vec::new();
    };
    let mut rotated = state.path.as_os_str().to_os_string();
    rotated.push(".1");
    [
        ("laika.log", state.path.clone()),
        ("laika.log.1", PathBuf::from(rotated)),
    ]
    .into_iter()
    .filter_map(|(name, path)| read_log_tail(&path).ok().map(|bytes| (name, bytes)))
    .collect()
}

fn read_log_tail(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(io::Error::other("not a regular log file"));
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > LOG_BYTES {
        file.seek(SeekFrom::Start(len - LOG_BYTES))?;
    }
    let mut bytes = Vec::new();
    file.take(LOG_BYTES).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn snapshot_timing() -> Option<String> {
    let timing = TIMING.lock().ok()?;
    Some(timing.as_ref()?.recent.iter().map(String::as_str).collect())
}

struct Entry {
    name: String,
    bytes: Vec<u8>,
}

struct Bundle {
    entries: Vec<Entry>,
}

impl Bundle {
    fn new(
        system: &Value,
        catalog: &Value,
        prefs: &Value,
        logs: &[(&str, Vec<u8>)],
        timing: Option<&str>,
    ) -> Self {
        let mut entries = vec![Entry {
            name: "README.txt".into(),
            bytes: BUNDLE_NOTES.as_bytes().to_vec(),
        }];
        entries.extend(
            [
                ("system.json", system),
                ("catalog-meta.json", catalog),
                ("preferences.json", prefs),
            ]
            .into_iter()
            .map(|(name, value)| Entry {
                name: name.into(),
                bytes: serde_json::to_vec_pretty(value).expect("a JSON value serializes as JSON"),
            }),
        );
        entries.extend(logs.iter().map(|(name, bytes)| Entry {
            name: (*name).into(),
            bytes: String::from_utf8_lossy(bytes).into_owned().into_bytes(),
        }));
        if let Some(timing) = timing {
            entries.push(Entry {
                name: "timing.txt".into(),
                bytes: timing.as_bytes().to_vec(),
            });
        }
        Self { entries }
    }

    fn write(&self, target: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let dir = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let mut zip = zip::ZipWriter::new(temp.as_file_mut());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(0o600);
        for entry in &self.entries {
            zip.start_file(&entry.name, options)?;
            zip.write_all(&entry.bytes)?;
        }
        zip.finish()?;
        temp.as_file().sync_all()?;
        // Never truncate an existing destination, even if it appears after the picker closes.
        temp.persist_noclobber(target).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
fn write_bundle(
    target: &Path,
    system: &Value,
    catalog: &Value,
    prefs: &Value,
    logs: &[(&str, Vec<u8>)],
    timing: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    Bundle::new(system, catalog, prefs, logs, timing).write(target)
}

fn collect_bundle(store: Option<crate::save::Store>, prefs: crate::settings::Prefs) -> Bundle {
    let logs = LOGGER.get().map_or_else(Vec::new, snapshot_logs);
    let timing = snapshot_timing();
    let catalog = match store {
        Some(store) => match store.try_lock() {
            Ok(db) => redacted_meta(&db),
            Err(_) => json!({"meta_available": false, "reason": "catalog busy"}),
        },
        None => json!({"meta_available": false, "reason": "no catalog open"}),
    };
    let mut system = json!({
        "app": "Laika",
        "version": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "display_color_space": crate::imaging::space::display().name(),
        "log_files": logs.len(),
        "timing_included": timing.is_some(),
    });
    if let Some(adapter) = crate::imaging::gpu::adapter_name() {
        system["gpu_adapter"] = json!(adapter);
    }
    #[cfg(target_os = "macos")]
    {
        system["os_version"] = json!(command_value("/usr/bin/sw_vers", &["-productVersion"]));
        system["hardware_model"] = json!(command_value("/usr/sbin/sysctl", &["-n", "hw.model"]));
    }
    Bundle::new(
        &system,
        &catalog,
        &redacted_preferences(&prefs),
        &logs,
        timing.as_deref(),
    )
}

#[path = "diagnostics_preview.rs"]
mod preview;

pub(crate) use preview::Diagnostics;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_rotation_bounds_both_files_and_preserves_utf8() {
        let dir = std::env::temp_dir().join(format!("laika-log-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("laika.log");
        let mut log = RollingLog::open(path.clone(), 16).unwrap();
        log.record("first record").unwrap();
        log.record("second record").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("laika.log.1")).unwrap(),
            "first record\n"
        );
        log.record("🇮🇸 a new, longer record").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("laika.log.1")).unwrap(),
            "second record\n"
        );
        let active = std::fs::read_to_string(path).unwrap();
        assert!(active.len() <= 16 && active.starts_with("🇮🇸"));
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundle_is_a_zip_with_only_intended_entries_and_redacts_catalog_and_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("diagnostics.zip");
        let mut prefs = crate::settings::Prefs::default();
        prefs.set(
            &CATALOG,
            Some("/private/catalogs/hidden-catalog.laika".into()),
        );
        prefs.set(
            &RECENT,
            vec!["/private/catalogs/hidden-recent.laika".into()],
        );
        prefs.set(&EDITOR, Some("/secret/private-editor".into()));
        prefs.set(
            &EDIT_OPTIONS,
            Some(crate::external::Options {
                what: crate::external::What::Copy,
                ..Default::default()
            }),
        );
        prefs.set(
            &DISPLAY,
            crate::settings::DisplayPreference::Profile("/secret/private-display.icc".into()),
        );
        let db = crate::db::Db::in_memory();
        for (key, value) in [
            ("name", "Hidden Family Album"),
            (
                "ui",
                r#"{"folder":"/secret/private-folder","photo":"/secret/photo.jpg"}"#,
            ),
            ("backup_schedule", "weekly"),
            ("auto_write_xmp", "/secret/wrong-typed-value"),
            ("photos_library", "/secret/private-library.photoslibrary"),
            ("/secret/arbitrary-key", "arbitrary-value"),
        ] {
            db.set_meta(key, value).unwrap();
        }
        let local_log = b"import ready /only-in-log/visible.jpg in 2 ms\n";
        let timing = "     12.4 ms  develop photo 42 GPU 1200x800\n";
        write_bundle(
            &target,
            &json!({"version": "test"}),
            &redacted_meta(&db),
            &redacted_preferences(&prefs),
            &[("laika.log", local_log.to_vec())],
            Some(timing),
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        assert_eq!(archive.len(), 6);
        let mut read = |name: &str| {
            let mut content = String::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_string(&mut content)
                .unwrap();
            content
        };
        let metadata = read("catalog-meta.json");
        let preferences = read("preferences.json");
        for secret in ["/private", "/secret", "Hidden Family", "arbitrary-value"] {
            assert!(!metadata.contains(secret) && !preferences.contains(secret));
        }
        assert!(metadata.contains("weekly") && metadata.contains("schema_version"));
        assert!(preferences.contains("copy"));
        assert_eq!(read("laika.log").as_bytes(), local_log);
        assert_eq!(read("timing.txt"), timing);
    }

    #[test]
    fn bundle_refuses_to_overwrite_and_does_not_leave_a_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("diagnostics.zip");
        std::fs::write(&target, b"keep this file").unwrap();
        assert!(
            write_bundle(&target, &Value::Null, &Value::Null, &Value::Null, &[], None).is_err()
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"keep this file");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn retained_timing_excludes_preexisting_contents_and_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timing.txt");
        std::fs::write(&path, b"/secret/unrelated-file-contents\n").unwrap();
        let mut log = TimingLog {
            path: path.clone(),
            output: TimingOutput::Supplied(append(&path).unwrap()),
            since: web_time::Instant::now(),
            recent: Default::default(),
            bytes: 0,
        };
        log.record("x".repeat(TIMING_BYTES - 5));
        log.record("kept record\n".into());
        assert_eq!(log.recent.iter().collect::<Vec<_>>(), vec!["kept record\n"]);
        assert_eq!(log.bytes, "kept record\n".len());
        assert!(
            std::fs::read(&path)
                .unwrap()
                .starts_with(b"/secret/unrelated-file-contents")
        );
    }
}
