//! Managed storage locations and cross-volume moves.

use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

use crate::{app::Laika, app_paths, settings::*};

pub(crate) const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Store {
    Thumbnails,
    SmartPreviews,
    MapTiles,
    VideoProxies,
    Models,
    Logs,
    Backups,
}

impl Store {
    pub const ALL: [Self; 7] = [
        Self::Thumbnails,
        Self::SmartPreviews,
        Self::MapTiles,
        Self::VideoProxies,
        Self::Models,
        Self::Logs,
        Self::Backups,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Thumbnails => "thumbnails",
            Self::SmartPreviews => "smart-previews",
            Self::MapTiles => "map-tiles",
            Self::VideoProxies => "video-proxies",
            Self::Models => "models",
            Self::Logs => "logs",
            Self::Backups => "backups",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Thumbnails => "Thumbnails",
            Self::SmartPreviews => "Smart Previews",
            Self::MapTiles => "Map Tiles",
            Self::VideoProxies => "Video Proxies",
            Self::Models => "Local Models",
            Self::Logs => "Logs",
            Self::Backups => "Catalog Backups",
        }
    }

    pub fn path_setting(self) -> &'static Setting<Option<PathBuf>> {
        match self {
            Self::Thumbnails => &THUMBNAIL_FOLDER,
            Self::SmartPreviews => &SMART_PREVIEW_FOLDER,
            Self::MapTiles => &MAP_CACHE_FOLDER,
            Self::VideoProxies => &VIDEO_PROXY_FOLDER,
            Self::Models => &MODEL_FOLDER,
            Self::Logs => &LOG_FOLDER,
            Self::Backups => &BACKUP_FOLDER,
        }
    }

    pub fn limit(self, prefs: &Prefs) -> u64 {
        let mib = match self {
            Self::Thumbnails => u64::from(prefs.value(&THUMBNAIL_CACHE_MB)),
            Self::SmartPreviews => prefs.value(&SMART_PREVIEW_LIMIT_MB),
            Self::MapTiles => u64::from(prefs.value(&MAP_CACHE_MB)),
            Self::VideoProxies => prefs.value(&VIDEO_PROXY_LIMIT_MB),
            Self::Models => prefs.value(&MODEL_LIMIT_MB),
            Self::Logs => prefs.value(&LOG_LIMIT_MB),
            Self::Backups => prefs.value(&BACKUP_LIMIT_MB),
        };
        mib * MIB
    }

    pub fn for_catalog(self) -> bool {
        matches!(self, Self::SmartPreviews | Self::Backups)
    }

    fn default_dir(self) -> PathBuf {
        match self {
            Self::Thumbnails => app_paths::cache_dir().join("thumbs"),
            Self::Logs => app_paths::log_dir(),
            Self::Models => app_paths::data_dir().join("models"),
            _ => app_paths::cache_dir().join(self.id()),
        }
    }

    pub fn app_dir(self) -> PathBuf {
        if self == Self::Logs && let Some(path) = crate::runtime_options::EnvSwitch::Logs.path() {
            return path;
        }
        let paths = PATHS.read().unwrap_or_else(|err| err.into_inner());
        paths
            .iter()
            .find(|(store, _)| *store == self)
            .map(|(_, path)| path.clone())
            .unwrap_or_else(|| self.default_dir())
    }

    pub fn gate(self) -> MutexGuard<'static, ()> {
        GATES[self as usize]
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    pub fn try_gate(self) -> Option<MutexGuard<'static, ()>> {
        GATES[self as usize].try_lock().ok()
    }

    fn owns(self, name: &str, catalog: &Path) -> bool {
        match self {
            Self::Thumbnails => {
                name.ends_with(".jpg") && (name.starts_with("file-") || name.starts_with("apple-"))
            }
            Self::SmartPreviews => {
                name.ends_with(".spreview")
                    && (name.starts_with("file-") || name.starts_with("apple-"))
            }
            Self::MapTiles => name.ends_with(".tile"),
            Self::Logs => crate::diagnostics::managed_log_name(name),
            Self::Backups => crate::save::is_catalog_backup(catalog, name),
            Self::VideoProxies | Self::Models => !name.starts_with(".laika-move-"),
        }
    }

    fn nested(self) -> bool {
        matches!(self, Self::VideoProxies | Self::Models)
    }
}

static GATES: [Mutex<()>; 7] = [const { Mutex::new(()) }; 7];
static PATHS: RwLock<Vec<(Store, PathBuf)>> = RwLock::new(Vec::new());
static MOVES: LazyLock<RwLock<std::collections::HashMap<(Store, PathBuf), PathBuf>>> =
    LazyLock::new(|| RwLock::new(std::collections::HashMap::new()));

pub(crate) fn configure(prefs: &Prefs) {
    crate::diagnostics::apply_preferences(prefs);
    LOG_BUDGET.store(prefs.value(&LOG_LIMIT_MB) * MIB, Relaxed);
    PAUSE_ON_DC.store(prefs.value(&PAUSE_ON_BATTERY), Relaxed);
    crate::imaging::set_reserved_cores(prefs.value(&WORKER_CORES_FREE));
    *PATHS.write().unwrap_or_else(|err| err.into_inner()) = Store::ALL
        .into_iter()
        .filter(|store| !store.for_catalog())
        .filter_map(|store| {
            prefs
                .get(store.path_setting())
                .clone()
                .map(|path| (store, path))
        })
        .collect();
}

pub(crate) fn resolved(store: Store, path: &Path) -> PathBuf {
    MOVES
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .get(&(store, path.to_owned()))
        .cloned()
        .unwrap_or_else(|| path.to_owned())
}

fn redirect(store: Store, from: &Path, to: &Path) {
    let mut moves = MOVES.write().unwrap_or_else(|err| err.into_inner());
    moves.retain(|(kind, old), _| *kind != store || old != to);
    for ((kind, _), next) in &mut *moves {
        if *kind == store && *next == from {
            *next = to.to_owned();
        }
    }
    moves.insert((store, from.to_owned()), to.to_owned());
}

#[derive(Clone, Debug)]
pub(crate) struct Location {
    pub store: Store,
    pub path: PathBuf,
    pub alternate: Option<PathBuf>,
    catalog: PathBuf,
}

impl Location {
    pub fn for_app(store: Store, app: &Laika) -> Self {
        let catalog = app.catalog_path.clone();
        let path = match store {
            Store::SmartPreviews => app.smart_preview_folder(),
            Store::Backups => app.catalog_backup_location(),
            Store::Logs => crate::diagnostics::managed_log_directory(),
            _ => store.app_dir(),
        };
        let alternate = (store == Store::Backups)
            .then(|| crate::save::backup_dir(&catalog))
            .filter(|legacy| *legacy != path);
        Self {
            store,
            path,
            alternate,
            catalog,
        }
    }

    pub fn destination(&self, parent: &Path) -> (PathBuf, PathBuf) {
        if self.store == Store::Backups {
            return (
                parent.to_owned(),
                crate::save::backup_location(&self.catalog, Some(parent)),
            );
        }
        let leaf = if self.store == Store::SmartPreviews {
            crate::smart_preview::folder_for(&self.catalog)
                .file_name()
                .unwrap_or_default()
                .to_owned()
        } else {
            std::ffi::OsString::from(format!("Laika {}", self.store.label()))
        };
        let folder = parent.join(leaf);
        (folder.clone(), folder)
    }

    fn roots(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.path.as_path()).chain(self.alternate.as_deref())
    }

    fn files(&self) -> io::Result<Vec<StoredFile>> {
        let mut files = Vec::new();
        for root in self.roots() {
            self.scan(root, root, &mut files)?;
        }
        Ok(files)
    }

    fn scan(&self, root: &Path, directory: &Path, output: &mut Vec<StoredFile>) -> io::Result<()> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            };
            if meta.is_dir() && self.store.nested() {
                self.scan(root, &path, output)?;
            } else if meta.is_file()
                && self
                    .store
                    .owns(&entry.file_name().to_string_lossy(), &self.catalog)
            {
                output.push(StoredFile {
                    relative: path
                        .strip_prefix(root)
                        .expect("path in managed store")
                        .to_owned(),
                    path,
                    meta,
                });
            }
        }
        Ok(())
    }

    pub fn usage(&self) -> io::Result<u64> {
        let mut measured = std::collections::HashSet::new();
        let mut bytes = 0;
        for file in self.files()? {
            if measured.insert((file.meta.dev(), file.meta.ino())) {
                bytes += file.meta.blocks() * 512;
            }
            // Backups can share their directory with other catalogs. Measure only their files.
            if self.store != Store::Backups && self.store.nested() {
                for parent in file.path.ancestors().skip(1) {
                    if let Ok(meta) = fs::symlink_metadata(parent)
                        && measured.insert((meta.dev(), meta.ino()))
                    {
                        bytes += meta.blocks() * 512;
                    }
                    if parent == self.path {
                        break;
                    }
                }
            }
        }
        if self.store != Store::Backups {
            for root in self.roots() {
                if let Ok(meta) = fs::metadata(root)
                    && measured.insert((meta.dev(), meta.ino()))
                {
                    bytes += meta.blocks() * 512;
                }
            }
        }
        Ok(bytes)
    }

    pub fn purge(&self) -> io::Result<()> {
        if self.store == Store::Thumbnails {
            return crate::thumbs::disk::maintain(true).map(|_| ());
        }
        let _gate = self.store.gate();
        for file in self.files()? {
            remove_if_present(&file.path)?;
        }
        Ok(())
    }

    pub fn trim_to(&self, limit: u64) -> io::Result<()> {
        if limit == 0 {
            return Ok(());
        }
        let _gate = self.store.gate();
        let mut files = self.files()?;
        let mut bytes = files.iter().map(|file| file.meta.len()).sum::<u64>();
        files.sort_by_key(|file| file.meta.modified().ok());
        for file in files {
            if bytes <= limit {
                break;
            }
            remove_if_present(&file.path)?;
            bytes -= file.meta.len();
        }
        Ok(())
    }

    /// The writer gate stays closed between the verified copy and the settings commit.
    /// A crash at any intermediate step leaves at least one complete copy on disk.
    pub fn move_to(&self, target: &Path, commit: impl FnOnce() -> bool) -> io::Result<()> {
        let _gate = self.store.gate();
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other("Choose a parent folder"))?;
        let destination = fs::canonicalize(parent)?.join(target.file_name().unwrap_or_default());
        for root in self.roots() {
            let source = fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
            if destination == source
                || destination.starts_with(&source)
                || source.starts_with(&destination)
            {
                return Err(io::Error::other(
                    "Choose a location outside the current storage folder",
                ));
            }
        }

        let files = self.files()?;
        ensure_directory(&destination)?;
        let mut staged = Vec::new();
        let copy = (|| {
            for file in &files {
                let to = destination.join(&file.relative);
                let mut folder = destination.clone();
                if let Some(parent) = file.relative.parent() {
                    for component in parent {
                        folder.push(component);
                        ensure_directory(&folder)?;
                    }
                }
                match fs::symlink_metadata(&to) {
                    Ok(meta) if meta.is_file() && equal_files(&file.path, &to)? => continue,
                    Ok(_) => {
                        return Err(io::Error::other(
                            "A different file already exists at the destination",
                        ));
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
                let mut output = tempfile::Builder::new()
                    .prefix(".laika-move-")
                    .tempfile_in(&folder)?;
                copy_file(file, output.as_file_mut())?;
                if !equal_files(&file.path, output.path())? {
                    return Err(io::Error::other("The copied file could not be verified"));
                }
                output.persist_noclobber(&to)?;
                staged.push(to);
                File::open(folder)?.sync_all()?;
            }
            File::open(&destination)?.sync_all()?;
            File::open(parent)?.sync_all()
        })();
        if let Err(error) = copy {
            for file in staged {
                let _ = remove_if_present(&file);
            }
            return Err(error);
        }
        if !commit() {
            // Leave a verified copy available if the settings or catalog write failed after
            // partially committing. The original stays complete.
            return Err(io::Error::other(
                "The new location could not be saved. The original and the verified copy were kept",
            ));
        }
        if self.store == Store::Logs {
            crate::diagnostics::relocate_logs(target)?;
        }
        for root in self.roots() {
            redirect(self.store, root, target);
        }
        for file in files {
            if fs::symlink_metadata(&file.path).is_ok_and(|meta| unchanged(&file.meta, &meta)) {
                remove_if_present(&file.path)?;
            }
        }
        Ok(())
    }
}

struct StoredFile {
    relative: PathBuf,
    path: PathBuf,
    meta: fs::Metadata,
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) =>
        {
            Ok(())
        }
        result => result,
    }
}

fn copy_file(file: &StoredFile, output: &mut File) -> io::Result<()> {
    let mut source = File::open(&file.path)?;
    io::copy(&mut source, output)?;
    output.set_permissions(file.meta.permissions())?;
    if let Ok(modified) = file.meta.modified() {
        output.set_modified(modified)?;
    }
    output.sync_all()
}

fn equal_files(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut one, mut two) = ([0; 64 * 1024], [0; 64 * 1024]);
    loop {
        let length = a.read(&mut one)?;
        if length == 0 {
            return Ok(b.read(&mut two[..1])? == 0);
        }
        b.read_exact(&mut two[..length])?;
        if one[..length] != two[..length] {
            return Ok(false);
        }
    }
}

fn unchanged(before: &fs::Metadata, now: &fs::Metadata) -> bool {
    before.dev() == now.dev()
        && before.ino() == now.ino()
        && before.len() == now.len()
        && before.modified().ok() == now.modified().ok()
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

static LOG_BUDGET: AtomicU64 = AtomicU64::new(8 * MIB);
static PAUSE_ON_DC: AtomicBool = AtomicBool::new(false);
static ON_BATTERY: AtomicBool = AtomicBool::new(false);

pub(crate) fn log_budget() -> u64 {
    LOG_BUDGET.load(Relaxed)
}

pub(crate) fn background_paused() -> bool {
    PAUSE_ON_DC.load(Relaxed) && ON_BATTERY.load(Relaxed)
}

pub(crate) fn refresh_power() -> bool {
    let previous = background_paused();
    let on_battery = PAUSE_ON_DC.load(Relaxed) && on_battery();
    ON_BATTERY.store(on_battery, Relaxed);
    previous != background_paused()
}

#[cfg(target_os = "linux")]
fn on_battery() -> bool {
    fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            fs::read_to_string(path.join("type")).is_ok_and(|typ| typ.trim() == "Battery")
                && fs::read_to_string(path.join("status"))
                    .is_ok_and(|status| status.trim() == "Discharging")
        })
}

#[cfg(target_os = "macos")]
fn on_battery() -> bool {
    std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .is_some_and(|line| line.contains("'Battery Power'"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn managed_cache(base: &Path) -> (Location, PathBuf) {
        let path = base.join("thumbs");
        fs::create_dir(&path).unwrap();
        let sample = path.join("file-photo.jpg");
        let image = image::RgbImage::from_fn(640, 480, |x, y| {
            image::Rgb([(x * y) as u8, (x ^ (y * 7)) as u8, (y ^ (x * 13)) as u8])
        });
        image.save(&sample).unwrap();
        (
            Location {
                store: Store::Thumbnails,
                path,
                alternate: None,
                catalog: PathBuf::new(),
            },
            sample,
        )
    }

    #[test]
    fn storage_moves_thumbnail_cache_across_volumes_and_agrees_with_du() {
        let origin = tempfile::tempdir_in("/tmp").unwrap();
        let destination = match std::env::var_os("LAIKA_TEST_STORAGE_VOLUME") {
            Some(path) => tempfile::tempdir_in(path).unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let (location, source) = managed_cache(origin.path());
        let target = destination.path().join("Laika Thumbnails");
        if std::env::var_os("LAIKA_TEST_STORAGE_VOLUME").is_some() {
            assert_ne!(
                fs::metadata(&location.path).unwrap().dev(),
                fs::metadata(destination.path()).unwrap().dev()
            );
        }
        let expected = fs::read(&source).unwrap();
        let mut committed = false;
        location
            .move_to(&target, || {
                committed = true;
                assert_eq!(fs::read(&source).unwrap(), expected);
                assert_eq!(fs::read(target.join("file-photo.jpg")).unwrap(), expected);
                true
            })
            .unwrap();
        assert!(committed);
        assert!(!source.exists());
        assert_eq!(
            image::image_dimensions(target.join("file-photo.jpg")).unwrap(),
            (640, 480)
        );
        let moved = Location {
            path: target.clone(),
            ..location
        };
        let usage = moved.usage().unwrap();
        let du = std::process::Command::new("du")
            .arg("-sk")
            .arg(&target)
            .output()
            .unwrap();
        assert!(du.status.success());
        let actual = String::from_utf8(du.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            * 1024;
        assert!(
            usage.abs_diff(actual) * 100 <= actual,
            "storage counted {usage} bytes, du counted {actual}"
        );
    }

    #[test]
    fn storage_preserves_originals_on_a_failed_commit_and_never_copies_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let (location, source) = managed_cache(root.path());
        let target = root.path().join("target");
        std::os::unix::fs::symlink(&source, location.path.join("file-link.jpg")).unwrap();
        fs::write(location.path.join("notes.txt"), "leave me").unwrap();
        assert!(location.move_to(&target, || false).is_err());
        assert!(source.is_file());
        assert_eq!(
            fs::read(&source).unwrap(),
            fs::read(target.join("file-photo.jpg")).unwrap()
        );
        assert!(!target.join("notes.txt").exists());
        assert!(!target.join("file-link.jpg").exists());
        location.move_to(&target, || true).unwrap();
        assert!(!source.exists());
        assert!(location.path.join("file-link.jpg").is_symlink());
        assert!(location.path.join("notes.txt").is_file());
    }
}
