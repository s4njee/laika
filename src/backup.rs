//! Compressed catalog backups, verification, and recovery into a new catalog.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};

use crate::{
    app::Laika,
    catalog::Catalog,
    db::Db,
    save::{BackupSchedule, Store, lock},
    settings::transfer::{Archive, Group, MAX_ARCHIVE_BYTES},
    settings::{
        BACKUP_FOLDER, BACKUP_KEEP_DAYS, BACKUP_LIMIT_MB, BACKUP_RETENTION, BACKUPS_TO_KEEP,
    },
};

const MANIFEST: &str = "manifest.json";
const CATALOG: &str = "catalog.sqlite.gz";
const SETTINGS: &str = "settings.laika-settings";
const FORMAT: u32 = 1;
const MANIFEST_LIMIT: u64 = 8192;
const DAY: i64 = 86_400;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    created_at: i64,
    photos: u64,
    catalog_bytes: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct Details {
    pub photos: Option<u64>,
    pub written_at: SystemTime,
    pub kind: BackupKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackupKind {
    VerifiedArchive,
    Legacy,
    Unreadable,
}

impl Details {
    pub fn read(path: &Path, modified: SystemTime) -> Self {
        match inspect(path) {
            Ok(Some(manifest)) => Self {
                photos: Some(manifest.photos),
                written_at: UNIX_EPOCH + Duration::from_secs(manifest.created_at as u64),
                kind: BackupKind::VerifiedArchive,
            },
            Ok(None) => match Db::backup_photo_count(path, false) {
                Ok(photos) => Self {
                    photos: Some(photos),
                    written_at: modified,
                    kind: BackupKind::Legacy,
                },
                Err(_) => Self {
                    photos: None,
                    written_at: modified,
                    kind: BackupKind::Unreadable,
                },
            },
            Err(_) => Self {
                photos: None,
                written_at: modified,
                kind: BackupKind::Unreadable,
            },
        }
    }

    pub fn label(&self) -> &'static str {
        match self.kind {
            BackupKind::VerifiedArchive => "Verified when written",
            BackupKind::Legacy => "Older backup · verified on restore",
            BackupKind::Unreadable => "Unreadable backup",
        }
    }

    pub fn date(&self) -> String {
        chrono::DateTime::<chrono::Local>::from(self.written_at)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }
}

fn inspect(path: &Path) -> Result<Option<Manifest>, String> {
    let mut file = File::open(path).map_err(backup_error)?;
    let mut magic = [0; 16];
    file.read_exact(&mut magic).map_err(backup_error)?;
    if &magic == b"SQLite format 3\0" {
        return Ok(None);
    }
    let mut zip = open_archive(path)?;
    read_manifest(&mut zip).map(Some)
}

fn open_archive(path: &Path) -> Result<zip::ZipArchive<File>, String> {
    let file = File::open(path).map_err(backup_error)?;
    zip::ZipArchive::new(file).map_err(backup_error)
}

fn read_manifest(zip: &mut zip::ZipArchive<File>) -> Result<Manifest, String> {
    if zip.len() != 3 {
        return Err("The backup archive has unexpected entries.".into());
    }
    let mut bytes = Vec::new();
    zip.by_name(MANIFEST)
        .map_err(backup_error)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(backup_error)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(backup_error)?;
    if bytes.len() as u64 > MANIFEST_LIMIT
        || manifest.format != FORMAT
        || chrono::DateTime::from_timestamp(manifest.created_at, 0).is_none()
        || manifest.created_at < 0
        || manifest.catalog_bytes == 0
    {
        return Err("The backup archive has an invalid or unsupported manifest.".into());
    }
    zip.by_name(CATALOG).map_err(backup_error)?;
    if zip.by_name(SETTINGS).map_err(backup_error)?.size() > MAX_ARCHIVE_BYTES {
        return Err("The settings archive exceeds its size limit.".into());
    }
    Ok(manifest)
}

fn copy_settings(zip: &mut zip::ZipArchive<File>, target: &mut File) -> Result<(), String> {
    let size = io::copy(
        &mut zip
            .by_name(SETTINGS)
            .map_err(backup_error)?
            .take(MAX_ARCHIVE_BYTES + 1),
        target,
    )
    .map_err(backup_error)?;
    if size > MAX_ARCHIVE_BYTES {
        return Err("The settings archive exceeds its size limit.".into());
    }
    target.sync_all().map_err(backup_error)
}

fn verify_archive(path: &Path, scratch: &Path) -> Result<PathBuf, String> {
    let mut zip = open_archive(path)?;
    let manifest = read_manifest(&mut zip)?;
    let catalog = scratch.join("verified.sqlite");
    let mut output = File::create_new(&catalog).map_err(backup_error)?;
    {
        let mut compressed = zip.by_name(CATALOG).map_err(backup_error)?;
        let read = io::copy(
            &mut GzDecoder::new(&mut compressed).take(manifest.catalog_bytes.saturating_add(1)),
            &mut output,
        )
        .map_err(backup_error)?;
        if read != manifest.catalog_bytes {
            return Err(
                "The backup catalog is incomplete or larger than its recorded size.".into(),
            );
        }
        // Also finish the outer ZIP entry's checksum before accepting the catalog.
        io::copy(&mut compressed, &mut io::sink()).map_err(backup_error)?;
    }
    output.sync_all().map_err(backup_error)?;
    drop(output);
    let photos = Db::backup_photo_count(&catalog, true)
        .map_err(|error| format!("Catalog verification failed. {error}"))?;
    if photos != manifest.photos {
        return Err(
            "The verified catalog’s photo count does not match the backup manifest.".into(),
        );
    }
    let mut settings = tempfile::NamedTempFile::new_in(scratch).map_err(backup_error)?;
    copy_settings(&mut zip, settings.as_file_mut())?;
    Archive::read(settings.path())
        .map_err(|error| format!("Settings verification failed. {error}"))?;
    Ok(catalog)
}

fn pack(
    output: &mut File,
    snapshot: &Path,
    settings: &Path,
    manifest: &Manifest,
) -> Result<(), String> {
    let mut zip = zip::ZipWriter::new(output);
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o600);
    zip.start_file(CATALOG, options.large_file(true))
        .map_err(backup_error)?;
    let mut compressed = GzEncoder::new(&mut zip, Compression::default());
    io::copy(
        &mut File::open(snapshot).map_err(backup_error)?,
        &mut compressed,
    )
    .map_err(backup_error)?;
    compressed.finish().map_err(backup_error)?;
    zip.start_file(SETTINGS, options).map_err(backup_error)?;
    io::copy(&mut File::open(settings).map_err(backup_error)?, &mut zip).map_err(backup_error)?;
    zip.start_file(MANIFEST, options).map_err(backup_error)?;
    zip.write_all(&serde_json::to_vec(manifest).map_err(backup_error)?)
        .map_err(backup_error)?;
    zip.finish()
        .map_err(backup_error)?
        .sync_all()
        .map_err(backup_error)
}

pub(crate) fn recover(source: &Path, destination: &Path) -> Result<(Db, Catalog), String> {
    if source == destination || destination.exists() {
        return Err("Choose a new filename for the restored catalog.".into());
    }
    if inspect(source)?.is_none() {
        Db::backup_photo_count(source, true)?;
        return Db::recover_to(source, destination);
    }
    let scratch = tempfile::tempdir().map_err(backup_error)?;
    let checked = verify_archive(source, scratch.path())?;
    Db::recover_to(&checked, destination)
}

pub(crate) fn export_settings(source: &Path, destination: &Path) -> Result<(), String> {
    let dir = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(backup_error)?;
    let mut zip = open_archive(source)?;
    read_manifest(&mut zip)?;
    copy_settings(&mut zip, file.as_file_mut())?;
    Archive::read(file.path())?;
    file.persist_noclobber(destination).map_err(backup_error)?;
    Ok(())
}

fn backup_error(error: impl std::fmt::Display) -> String {
    format!("Couldn’t read or write the backup. {error}")
}

#[derive(Clone, Copy)]
enum Retention {
    Count(usize),
    Age(u32),
}

#[derive(Clone)]
pub(crate) struct Plan {
    catalog: PathBuf,
    folder: PathBuf,
    custom_parent: Option<PathBuf>,
    schedule: BackupSchedule,
    retention: Retention,
    limit: u64,
}

impl Plan {
    pub(crate) fn of(app: &Laika) -> Self {
        let prefs = app.catalog.settings.resolve(&app.prefs);
        let mut plan = Self::from_prefs(&app.catalog_path, &prefs);
        plan.schedule = app.backup_schedule;
        plan
    }

    pub(crate) fn from_prefs(catalog: &Path, prefs: &crate::settings::Prefs) -> Self {
        let custom_parent = prefs.get(&BACKUP_FOLDER).clone();
        let folder = crate::save::backup_location(catalog, custom_parent.as_deref());
        let retention = if prefs.get(&BACKUP_RETENTION) == "age" {
            Retention::Age(prefs.value(&BACKUP_KEEP_DAYS))
        } else {
            Retention::Count(prefs.value(&BACKUPS_TO_KEEP))
        };
        Self {
            catalog: catalog.to_owned(),
            folder,
            custom_parent,
            schedule: prefs.value(&crate::settings::BACKUP_SCHEDULE).unwrap_or(BackupSchedule::Weekly),
            retention,
            limit: prefs.value(&BACKUP_LIMIT_MB) * 1_048_576,
        }
    }

    pub(crate) fn resolved(mut self) -> Self {
        let folder = crate::storage::resolved(crate::storage::Store::Backups, &self.folder);
        if folder != self.folder {
            self.custom_parent = folder.parent().map(Path::to_owned);
            self.folder = folder;
        }
        self
    }

    fn check_folder(&self, device: Option<u64>) -> Result<u64, String> {
        use std::os::unix::fs::MetadataExt;
        let parent = self
            .custom_parent
            .as_deref()
            .or_else(|| self.catalog.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let meta = fs::metadata(parent)
            .map_err(|_| format!("Backup folder “{}” is unavailable.", parent.display()))?;
        if !meta.is_dir() || device.is_some_and(|device| device != meta.dev()) {
            return Err(format!(
                "Backup folder “{}” is unavailable.",
                parent.display()
            ));
        }
        Ok(meta.dev())
    }

    fn prune(&self, newest: &Path, now: i64) -> Result<(), String> {
        let mut retained = 1;
        let mut bytes = fs::metadata(newest).map_err(backup_error)?.len();
        let mut failure = None;
        for backup in crate::save::list_backups(&self.catalog, &self.folder) {
            if backup.path == newest || backup.details.kind == BackupKind::Unreadable {
                continue;
            }
            let next = bytes.saturating_add(backup.size);
            let within_retention = match self.retention {
                Retention::Count(count) => retained < count,
                Retention::Age(days) => {
                    timestamp(backup.details.written_at)
                        >= now.saturating_sub(i64::from(days) * DAY)
                }
            };
            if within_retention && (self.limit == 0 || next <= self.limit) {
                retained += 1;
                bytes = next;
            } else if let Err(error) = fs::remove_file(&backup.path)
                && error.kind() != io::ErrorKind::NotFound
            {
                failure = Some(format!("Couldn’t remove an older backup. {error}"));
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

fn timestamp(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .unwrap_or(0)
}

pub(crate) fn capture_settings(app: &Laika) -> Result<Archive, String> {
    Archive::capture(app, &Group::ALL)
}

fn create(
    store: &Store,
    plan: &Plan,
    settings: &Archive,
    now: i64,
    device: u64,
) -> Result<PathBuf, String> {
    if let Err(error) = fs::create_dir(&plan.folder)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(backup_error(error));
    }
    let scratch = tempfile::tempdir_in(&plan.folder).map_err(backup_error)?;
    let snapshot = scratch.path().join("catalog.sqlite");
    lock(store).backup_to(&snapshot)?;
    let archive_settings = scratch.path().join(SETTINGS);
    settings.write(&archive_settings)?;
    let manifest = Manifest {
        format: FORMAT,
        created_at: now,
        photos: Db::backup_photo_count(&snapshot, false)?,
        catalog_bytes: fs::metadata(&snapshot).map_err(backup_error)?.len(),
    };
    let mut file = tempfile::NamedTempFile::new_in(scratch.path()).map_err(backup_error)?;
    pack(file.as_file_mut(), &snapshot, &archive_settings, &manifest)?;
    fs::remove_file(snapshot).map_err(backup_error)?;
    verify_archive(file.path(), scratch.path())?;
    plan.check_folder(Some(device))?;
    let path = crate::save::backup_path(&plan.catalog, &plan.folder, None);
    file.persist_noclobber(&path).map_err(backup_error)?;
    Ok(path)
}

const STATUS_KEY: &str = "backup_status";
const LAST_BACKUP: &str = "last_backup_at";
const POLL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Status {
    folder: PathBuf,
    device: Option<u64>,
    unavailable_since: Option<i64>,
    failure: Option<String>,
    attempted_at: Option<i64>,
}

impl Status {
    fn load(db: &Db, plan: &Plan) -> Self {
        db.meta(STATUS_KEY)
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .filter(|status| status.folder == plan.folder)
            .unwrap_or_else(|| Self {
                folder: plan.folder.clone(),
                ..Self::default()
            })
    }

    fn write(&self, db: &Db) -> Result<(), String> {
        db.set_meta(
            STATUS_KEY,
            &serde_json::to_string(self).map_err(backup_error)?,
        )
    }

    fn notice(&self, schedule: BackupSchedule, now: i64) -> Option<String> {
        if let Some(failure) = &self.failure {
            let at = self
                .attempted_at
                .and_then(|time| chrono::DateTime::from_timestamp(time, 0))
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                });
            return Some(match at {
                Some(at) => format!("Backup failed on {at}. {failure}"),
                None => format!("Backup failed. {failure}"),
            });
        }
        let since = self.unavailable_since?;
        let period = match schedule {
            BackupSchedule::Daily => DAY,
            BackupSchedule::Weekly => 7 * DAY,
            BackupSchedule::OnQuit => 0,
            BackupSchedule::Never => return None,
        };
        (now.saturating_sub(since) >= period).then(|| {
            format!(
                "Backup folder “{}” is unavailable. Reconnect it or choose another folder.",
                self.folder.display()
            )
        })
    }
}

pub(crate) fn due(store: &Store, schedule: BackupSchedule, now: i64) -> bool {
    schedule.due(last_backup(&lock(store)), now)
}

fn last_backup(db: &Db) -> Option<i64> {
    db.meta(LAST_BACKUP).and_then(|value| value.parse().ok())
}

fn check_availability(store: &Store, plan: &Plan, now: i64) -> Option<String> {
    let (mut status, last) = {
        let db = lock(store);
        (Status::load(&db, plan), last_backup(&db))
    };
    let previous = status.clone();
    match plan.check_folder(status.device) {
        Ok(device) => {
            status.device = Some(device);
            status.unavailable_since = None;
        }
        Err(_) => {
            status.unavailable_since.get_or_insert(last.unwrap_or(now));
        }
    }
    if previous != status {
        let db = lock(store);
        if previous == Status::load(&db, plan)
            && let Err(error) = status.write(&db)
        {
            log::warn!("Couldn’t save backup availability. {error}");
        }
    }
    status.notice(plan.schedule, now)
}

pub(crate) struct Completed {
    pub path: PathBuf,
    pub retention_notice: Option<String>,
}

pub(crate) fn perform(
    store: &Store,
    plan: &Plan,
    settings: Result<Archive, String>,
    now: i64,
) -> Result<Completed, String> {
    let mut status = Status::load(&lock(store), plan);
    let result = match plan.check_folder(status.device) {
        Err(error) => {
            status.unavailable_since.get_or_insert(now);
            Err(error)
        }
        Ok(device) => {
            status.device = Some(device);
            status.unavailable_since = None;
            settings.and_then(|settings| create(store, plan, &settings, now, device))
        }
    };
    status.attempted_at = Some(now);
    status.failure = result.as_ref().err().cloned();
    {
        let db = lock(store);
        if let Err(error) = status.write(&db) {
            log::warn!("Couldn’t save the backup result. {error}");
        }
        if result.is_ok()
            && let Err(error) = db.set_meta(LAST_BACKUP, &now.to_string())
        {
            log::warn!("Couldn’t save the last successful backup time. {error}");
        }
    }
    result.map(|path| Completed {
        retention_notice: plan.prune(&path, now).err(),
        path,
    })
}

#[derive(Default)]
pub(crate) struct Watch {
    poll: Option<gpui_pre::Task<()>>,
    pub notice: Option<String>,
    pub manual_busy: bool,
    pub quit_warning: Option<String>,
    pub skip_quit_backup: bool,
}

impl Laika {
    pub(crate) fn watch_backups(&mut self, cx: &mut gpui_pre::Context<Self>) {
        self.backup_watch.poll = None;
        self.backup_watch.notice = None;
        self.backup_watch.manual_busy = false;
        self.backup_watch.skip_quit_backup = false;
        if self.safe_mode || self.db.is_none() {
            return;
        }
        let generation = self.generation;
        self.backup_watch.poll = Some(cx.spawn(async move |app, cx| {
            loop {
                let Ok(Some((store, plan))) = app.update(cx, |app, _| {
                    (app.generation == generation)
                        .then(|| Some((app.db.clone()?, Plan::of(app))))
                        .flatten()
                }) else {
                    break;
                };
                let notice = cx
                    .background_executor()
                    .spawn(async move {
                        check_availability(&store, &plan.resolved(), crate::save::now_secs())
                    })
                    .await;
                if app
                    .update(cx, |app, cx| {
                        if app.generation == generation && app.backup_watch.notice != notice {
                            app.backup_watch.notice = notice.clone();
                            if let Some(message) = notice {
                                app.show_settings_notice(
                                    message,
                                    BACKUP_FOLDER.definition,
                                    cx,
                                );
                            }
                            app.refresh_catalog_panel(cx);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }

    pub(crate) fn back_up_verified(&mut self, cx: &mut gpui_pre::Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        if self.backup_watch.manual_busy {
            return;
        }
        if let Err(error) = self.flush_blocking() {
            self.show_notice(
                format!("Couldn’t back up because edits couldn’t be saved. {error}"),
                cx,
            );
            return;
        }
        let plan = Plan::of(self);
        let settings = capture_settings(self);
        let generation = self.generation;
        self.backup_watch.manual_busy = true;
        self.refresh_catalog_panel(cx);
        cx.notify();
        let work = cx.background_executor().spawn(async move {
            let _gate = crate::storage::Store::Backups.gate();
            let plan = plan.resolved();
            perform(&store, &plan, settings, crate::save::now_secs())
        });
        cx.spawn(async move |app, cx| {
            let result = work.await;
            let _ = app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                app.backup_watch.manual_busy = false;
                let text = match result {
                    Ok(completed) => {
                        app.backup_watch.skip_quit_backup = false;
                        app.backup_watch.notice = completed.retention_notice.clone();
                        completed.retention_notice.unwrap_or_else(|| {
                            let file = completed
                                .path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy();
                            format!("Backup verified and saved to {file}.")
                        })
                    }
                    Err(error) => {
                        let message = format!("Backup failed. {error}");
                        app.backup_watch.notice = Some(message.clone());
                        message
                    }
                };
                app.show_notice(text, cx);
                app.refresh_catalog_panel(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn take_quit_backup_warning(&mut self, cx: &mut gpui_pre::Context<Self>) -> bool {
        let Some(message) = self.backup_watch.quit_warning.take() else {
            return false;
        };
        self.quit_done = false;
        self.backup_watch.skip_quit_backup = true;
        self.backup_watch.notice = Some(message.clone());
        self.show_settings_notice(
            message,
            BACKUP_FOLDER.definition,
            cx,
        );
        self.refresh_catalog_panel(cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn setup() -> (tempfile::TempDir, Store, Plan) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Trips.laika");
        let (mut db, mut catalog) = Db::create(&path, "Trips").unwrap();
        catalog.add_photos(Catalog::sample().photos().to_vec());
        catalog.photo_mut(1).rating = 4;
        db.save_all(&catalog).unwrap();
        let store = Arc::new(Mutex::new(db));
        let plan = Plan {
            catalog: path,
            folder: root.path().join("Backups"),
            custom_parent: None,
            schedule: BackupSchedule::Weekly,
            retention: Retention::Count(10),
            limit: 0,
        };
        (root, store, plan)
    }

    fn archive() -> Archive {
        Archive::shortcut_set(&crate::shortcuts::Keymaps::default())
    }

    #[test]
    fn backup_rejects_a_new_archive_with_a_corrupted_catalog() {
        let (root, store, _) = setup();
        let dir = root.path();
        let damaged = dir.join("broken.sqlite");
        lock(&store).backup_to(&damaged).unwrap();
        let before = fs::metadata(&damaged).unwrap().len();
        // Remove a page’s worth of data while preserving the reported length.
        let data = fs::read(&damaged).unwrap();
        let mut truncated = data[..4096].to_vec();
        truncated.resize(data.len(), 0);
        fs::write(&damaged, truncated).unwrap();
        let settings = dir.join(SETTINGS);
        archive().write(&settings).unwrap();
        let output = dir.join("staged.laika-backup");
        pack(
            &mut File::create(&output).unwrap(),
            &damaged,
            &settings,
            &Manifest {
                format: FORMAT,
                created_at: 1_790_000_000,
                photos: 3,
                catalog_bytes: before,
            },
        )
        .unwrap();
        let result = verify_archive(&output, dir).unwrap_err();
        assert!(result.contains("Catalog verification failed"), "{result}");
        let destination = dir.join("Restore.laika");
        assert!(recover(&output, &destination).is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn backup_retention_uses_age_and_recovers_without_overwriting() {
        let (root, store, mut plan) = setup();
        fs::create_dir(&plan.folder).unwrap();
        plan.retention = Retention::Age(7);
        let now = crate::save::now_secs();
        let old = plan
            .folder
            .join("Trips 2022-01-01 000000.silverprint-backup");
        let recent = plan.folder.join("Trips 2026-01-01 000000.laika-backup");
        let other = plan.folder.join("Other 2022-01-01 000000.laika-backup");
        for (path, age) in [(&old, 8), (&other, 30), (&recent, 6)] {
            lock(&store).backup_to(path).unwrap();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs((now - age * DAY) as u64))
                .unwrap();
        }
        let completed = perform(&store, &plan, Ok(archive()), now).unwrap();
        assert!(!old.exists());
        assert!(recent.exists());
        assert!(other.exists());
        assert!(completed.retention_notice.is_none());
        assert!(recover(&completed.path, &plan.catalog).is_err());
        let copy = root.path().join("Trips Restored.laika");
        let (_, catalog) = recover(&completed.path, &copy).unwrap();
        assert_eq!(catalog.photo(1).rating, 4);
        let settings = root.path().join("Recovered.laika-settings");
        export_settings(&completed.path, &settings).unwrap();
        assert!(Archive::read(&settings).unwrap().only_shortcuts().is_ok());
    }

    #[test]
    fn backup_reports_missed_and_failed_attempts_without_recreating_an_absent_folder() {
        let (root, store, mut plan) = setup();
        let parent = root.path().join("External");
        plan.custom_parent = Some(parent.clone());
        plan.folder = parent.join("Trips");
        let at = 1_790_000_000;
        assert!(check_availability(&store, &plan, at).is_none());
        assert!(check_availability(&store, &plan, at + 7 * DAY - 1).is_none());
        assert!(
            check_availability(&store, &plan, at + 7 * DAY)
                .unwrap()
                .contains("unavailable")
        );
        assert!(perform(&store, &plan, Ok(archive()), at + 7 * DAY).is_err());
        assert!(
            check_availability(&store, &plan, at + 7 * DAY)
                .unwrap()
                .contains("Backup failed on")
        );
        assert!(last_backup(&lock(&store)).is_none());
        assert!(
            !parent.exists(),
            "never make up a replacement for the selected parent"
        );
        fs::create_dir(parent).unwrap();
        let created = perform(&store, &plan, Ok(archive()), at + 7 * DAY).unwrap();
        assert!(created.path.is_file());
        assert_eq!(last_backup(&lock(&store)), Some(at + 7 * DAY));
        assert!(check_availability(&store, &plan, at + 7 * DAY).is_none());
    }
}
