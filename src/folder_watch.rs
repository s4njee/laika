//! Catalog-scoped watch rules, disk observations, and background imports.

mod review;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, SystemTime},
};

use gpui_pre::{AppContext, Context, Task};

use crate::{
    activity::{Failure, Id as ActivityId, Meter, Note},
    app::Laika,
    catalog::{Origin, PhotoId},
    folders::{WatchFolder, WatchSettings, file_of},
    ingest::{self, Candidate, Plan, Progress, Report},
    settings::{METADATA_PRESETS, WATCHED_FOLDERS},
    tether::Capture,
};

const INTERVAL: Duration = Duration::from_millis(750);
const ACTIVITY: &str = "Import";

#[derive(Default)]
pub(crate) struct State {
    config: WatchSettings,
    capture: Option<Capture>,
    task: Option<Task<()>>,
    tracking: Option<(u64, Arc<Vec<Tracked>>)>,
    importing: Option<(Option<ActivityId>, Arc<AtomicBool>)>,
    changes: BTreeMap<PhotoId, Change>,
    missing: HashSet<PhotoId>,
    offline: HashSet<PathBuf>,
    dismissed: BTreeMap<PhotoId, Change>,
    pub(crate) review: Option<review::DialogState>,
}

#[derive(Clone)]
struct Tracked {
    id: PhotoId,
    path: PathBuf,
    size: Option<u64>,
    hash: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn read(path: &Path) -> Option<Self> {
        let file = fs::symlink_metadata(path)
            .ok()
            .filter(fs::Metadata::is_file)?;
        Self::of(&file)
    }

    fn of(file: &fs::Metadata) -> Option<Self> {
        Some(Self {
            size: file.len(),
            modified: file.modified().ok()?,
            device: file.dev(),
            inode: file.ino(),
            changed: (file.ctime(), file.ctime_nsec()),
        })
    }

    fn identity(self) -> (u64, u64) {
        (self.device, self.inode)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Change {
    original: PathBuf,
    moved: Option<(PathBuf, Stamp)>,
}

struct Seen {
    stamp: Stamp,
    hash: Option<String>,
}

#[derive(Default)]
struct Scanner {
    observed: HashMap<PathBuf, Seen>,
    attempted: HashMap<PathBuf, Stamp>,
    tracked: HashMap<PathBuf, Stamp>,
    absent: HashSet<PathBuf>,
}

struct Discovery {
    changes: BTreeMap<PhotoId, Change>,
    offline: HashSet<PathBuf>,
    ready: BTreeMap<PathBuf, Vec<(Candidate, Stamp)>>,
}

fn matching_folder<'a>(path: &Path, config: &'a WatchSettings) -> Option<&'a WatchFolder> {
    config
        .folders
        .iter()
        .filter(|folder| folder.contains(path))
        .max_by_key(|folder| folder.path.components().count())
}

impl Scanner {
    fn scan(&mut self, config: &WatchSettings, tracked: &[Tracked]) -> Discovery {
        let mut available = HashSet::new();
        let mut offline = HashSet::new();
        let cancel = AtomicBool::new(false);
        let mut candidates = BTreeMap::new();
        let known: HashSet<_> = tracked.iter().map(|photo| photo.path.as_path()).collect();
        let mut on_disk = HashSet::new();
        let mut incoming = HashMap::new();
        for folder in &config.folders {
            if fs::read_dir(&folder.path).is_err() {
                offline.insert(folder.path.clone());
                continue;
            }
            available.insert(&folder.path);
            let files =
                ingest::scan_watched(&folder.path, folder.recursive, &cancel, |path, metadata| {
                    if let Some(stamp) = Stamp::of(metadata) {
                        if known.contains(path) {
                            self.tracked.insert(path.to_owned(), stamp);
                        } else {
                            incoming.insert(path.to_owned(), stamp);
                        }
                    }
                });
            for candidate in files {
                if known.contains(candidate.path.as_path()) {
                    on_disk.insert(candidate.path);
                } else {
                    candidates.insert(candidate.path.clone(), candidate);
                }
            }
        }

        self.tracked
            .retain(|path, _| known.contains(path.as_path()));
        let mut changes = BTreeMap::new();
        let mut missing = Vec::new();
        let mut absent = HashSet::new();
        for photo in tracked {
            if on_disk.contains(&photo.path) {
                continue;
            }
            if let Some(stamp) = Stamp::read(&photo.path) {
                self.tracked.insert(photo.path.clone(), stamp);
            } else if matching_folder(&photo.path, config)
                .is_some_and(|folder| available.contains(&folder.path))
                && fs::symlink_metadata(&photo.path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                absent.insert(photo.path.clone());
                missing.push(photo);
                if self.absent.contains(&photo.path) {
                    changes.insert(
                        photo.id,
                        Change {
                            original: photo.path.clone(),
                            moved: None,
                        },
                    );
                }
            }
        }
        self.absent = absent;

        self.observed
            .retain(|path, _| candidates.contains_key(path));
        self.attempted
            .retain(|path, _| candidates.contains_key(path) || on_disk.contains(path));
        let mut ready = BTreeMap::<PathBuf, Vec<_>>::new();
        let mut moves = HashMap::<PhotoId, Vec<_>>::new();
        let by_inode = index_by(missing.iter().copied(), |p| {
            let stamp = self.tracked.get(&p.path)?;
            Some((stamp.identity(), stamp.size, stamp.modified))
        });
        let by_hash: HashMap<_, Vec<_>> = index_by(missing.iter().copied(), |p| p.hash.as_deref());
        let sizes: HashSet<_> = missing
            .iter()
            .filter(|p| p.hash.is_some())
            .map(|p| p.size)
            .collect();

        for (path, candidate) in candidates {
            let Some(stamp) = incoming.get(&path).copied().filter(|stamp| stamp.size > 0) else {
                continue;
            };
            use std::collections::hash_map::Entry;
            let seen = match self.observed.entry(path.clone()) {
                Entry::Vacant(entry) => {
                    entry.insert(Seen { stamp, hash: None });
                    continue;
                }
                Entry::Occupied(entry) => entry.into_mut(),
            };
            // Observe the same file across two scans before handing it to the importer.
            if seen.stamp != stamp {
                *seen = Seen { stamp, hash: None };
                self.attempted.remove(&path);
                continue;
            }
            if candidate.size != stamp.size {
                continue;
            }

            let inode_match = by_inode.get(&(stamp.identity(), stamp.size, stamp.modified));
            let digest_match = if inode_match.is_none()
                && (sizes.contains(&Some(stamp.size)) || sizes.contains(&None))
            {
                if seen.hash.is_none() {
                    seen.hash = ingest::hash_file(&path, &cancel).ok();
                }
                seen.hash.as_deref().and_then(|hash| by_hash.get(hash))
            } else {
                None
            };
            if let Some(matches) = inode_match.or(digest_match) {
                if let [photo] = matches.as_slice() {
                    moves.entry(photo.id).or_default().push((path, stamp));
                }
                // Leave an ambiguous move in the review as missing and let the user locate it.
                continue;
            }
            if self.attempted.get(&path) != Some(&stamp)
                && let Some(folder) = matching_folder(&path, config)
            {
                ready
                    .entry(folder.path.clone())
                    .or_default()
                    .push((candidate, stamp));
            }
        }
        for (id, mut paths) in moves {
            if paths.len() == 1 {
                if let Some(change) = changes.get_mut(&id) {
                    change.moved = paths.pop();
                }
            }
        }
        Discovery {
            changes,
            offline,
            ready,
        }
    }
}

fn index_by<'a, K: std::hash::Hash + Eq>(
    photos: impl Iterator<Item = &'a Tracked>,
    key: impl Fn(&'a Tracked) -> Option<K>,
) -> HashMap<K, Vec<&'a Tracked>> {
    let mut index = HashMap::<_, Vec<_>>::new();
    for photo in photos {
        if let Some(key) = key(photo) {
            index.entry(key).or_default().push(photo);
        }
    }
    index
}

struct Import {
    task: Task<WatchedReport>,
    edits: crate::importer::ImportEdits,
    activity: Option<ActivityId>,
    folder: PathBuf,
    capture: bool,
    attempted: Vec<(PathBuf, Stamp)>,
}

impl Laika {
    pub(crate) fn folder_watch_settings(&self) -> WatchSettings {
        self.catalog
            .settings
            .override_value(&WATCHED_FOLDERS)
            .unwrap_or_default()
    }

    pub(crate) fn edit_folder_watches(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut WatchSettings),
    ) {
        if self.db.is_none() || self.sample_session.is_some() {
            return;
        }
        let mut config = self.folder_watch_settings();
        let old = config.clone();
        edit(&mut config);
        config.folders.sort_by(|a, b| a.path.cmp(&b.path));
        if config == old {
            return;
        }
        self.change_catalog_preferences(cx, |prefs| prefs.set(&WATCHED_FOLDERS, config));
    }

    pub(crate) fn add_folder_watch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Ok(path) = path.canonicalize() else {
            self.show_notice("Choose an accessible folder to watch.", cx);
            return;
        };
        if !path.is_dir() {
            self.show_notice("Choose an accessible folder to watch.", cx);
            return;
        }
        self.edit_folder_watches(cx, |config| {
            if !config.folders.iter().any(|folder| folder.path == path) {
                config.folders.push(WatchFolder {
                    path,
                    recursive: false,
                    develop: None,
                    metadata: None,
                });
            }
        });
    }

    pub(crate) fn remove_folder_watch(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.edit_folder_watches(cx, |config| {
            config.folders.retain(|folder| folder.path != path)
        });
    }

    pub(crate) fn folder_watches_moved(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) {
        self.edit_folder_watches(cx, |config| {
            for folder in &mut config.folders {
                if let Some(path) = crate::folders::rebased(&folder.path, old, new) {
                    folder.path = path;
                }
            }
            let mut seen = HashSet::new();
            config
                .folders
                .retain(|folder| seen.insert(folder.path.clone()));
        });
    }

    pub(crate) fn folder_watch_reviews(&self) -> usize {
        self.folder_watch.changes.len()
    }

    pub(crate) fn watch_folder_offline(&self, path: &Path) -> bool {
        self.folder_watch.offline.contains(path)
    }

    pub(crate) fn stop_folder_watches(&mut self, cx: &mut Context<Self>) {
        self.stop_watch_worker(cx);
        self.folder_watch = State::default();
    }

    fn stop_watch_worker(&mut self, cx: &mut Context<Self>) {
        self.folder_watch.task = None;
        if let Some((id, cancel)) = self.folder_watch.importing.take() {
            cancel.store(true, Relaxed);
            self.finish_activity(id, "Watched folder import stopped", Vec::new(), None, cx);
        }
    }

    pub(crate) fn refresh_folder_watches(&mut self, cx: &mut Context<Self>) {
        let mut config = if self.db.is_some() && self.sample_session.is_none() {
            self.folder_watch_settings()
        } else {
            WatchSettings::default()
        };
        let capture = self.tether_capture().cloned();
        if let Some(capture) = &capture {
            // Starting a session explicitly enables its input. Other watches may stay paused.
            if config.paused {
                config.folders.clear();
                config.paused = false;
            }
            if !config
                .folders
                .iter()
                .any(|folder| folder.path == capture.folder)
            {
                config.folders.push(WatchFolder {
                    path: capture.folder.clone(),
                    recursive: false,
                    develop: None,
                    metadata: None,
                });
            }
        }
        if config == self.folder_watch.config && capture == self.folder_watch.capture {
            return;
        }
        self.stop_watch_worker(cx);
        self.folder_watch.config = config.clone();
        self.folder_watch.capture = capture;
        self.folder_watch.tracking = None;
        self.folder_watch
            .offline
            .retain(|path| config.folders.iter().any(|folder| &folder.path == path));
        self.folder_watch
            .changes
            .retain(|_, change| matching_folder(&change.original, &config).is_some());
        self.folder_watch
            .dismissed
            .retain(|_, change| matching_folder(&change.original, &config).is_some());
        self.refresh_watch_review(cx);
        self.invalidate_folder_tree();
        if config.paused || config.folders.is_empty() {
            return;
        }
        self.folder_watch.task = Some(cx.spawn(async move |app, cx| {
            let mut scanner = Scanner::default();
            loop {
                let Ok(tracked) = app.update(cx, |app, _| app.watch_tracked()) else {
                    return;
                };
                let copied_config = config.clone();
                let scan = cx.background_spawn(async move {
                    let found = scanner.scan(&copied_config, &tracked);
                    (scanner, found)
                });
                let (next, found) = scan.await;
                scanner = next;
                let Ok(job) = app.update(cx, |app, cx| app.watch_discovered(found, cx)) else {
                    return;
                };
                if let Some(job) = job {
                    let Import {
                        task,
                        edits,
                        activity,
                        attempted,
                        folder,
                        capture,
                    } = job;
                    let report = task.await;
                    let accepted: Vec<_> = attempted
                        .into_iter()
                        .filter(|(path, _)| !report.unstable.contains(path))
                        .collect();
                    let Ok(saved) = app.update(cx, |app, cx| {
                        app.finish_watch_import(report, edits, activity, &folder, capture, cx)
                    }) else {
                        return;
                    };
                    if saved {
                        scanner.attempted.extend(accepted);
                    } else {
                        // Keep the queue on a failed catalog write and back off before retrying.
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                    }
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        }));
    }

    fn watch_tracked(&mut self) -> Arc<Vec<Tracked>> {
        let revision = self.catalog.revision();
        if let Some((at, photos)) = &self.folder_watch.tracking
            && revision == *at
        {
            return photos.clone();
        }
        let photos = Arc::new(
            self.catalog
                .photos()
                .iter()
                .filter_map(|photo| {
                    let path = file_of(photo)?;
                    (photo.copy_of.is_none()
                        && matching_folder(path, &self.folder_watch.config).is_some())
                    .then(|| Tracked {
                        id: photo.id,
                        path: path.to_owned(),
                        hash: photo.content_hash.clone(),
                        size: photo.file_size,
                    })
                })
                .collect(),
        );
        self.folder_watch.tracking = Some((revision, Arc::clone(&photos)));
        photos
    }

    fn watch_discovered(&mut self, mut found: Discovery, cx: &mut Context<Self>) -> Option<Import> {
        if found.offline != self.folder_watch.offline {
            let newly_offline = found.offline.difference(&self.folder_watch.offline).count();
            self.folder_watch.offline = found.offline;
            self.tether_availability(cx);
            self.check_folders(cx);
            if newly_offline > 0 {
                self.show_notice_with_action(
                    format!(
                        "{newly_offline} watched folder{} unavailable",
                        if newly_offline == 1 { " is" } else { "s are" }
                    ),
                    "Review watched folders",
                    |app, cx| app.open_settings_at(WATCHED_FOLDERS.definition.id, cx),
                    cx,
                );
            }
            cx.notify();
        }
        // The catalog can change while the worker is reading the disk.
        found
            .changes
            .retain(|id, change| self.watch_row_is_current(*id, change));
        let missing: HashSet<_> = found.changes.keys().copied().collect();
        if missing != self.folder_watch.missing {
            self.folder_watch.missing = missing;
            self.check_folders(cx);
        }
        self.folder_watch
            .dismissed
            .retain(|id, change| found.changes.get(id) == Some(change));
        found
            .changes
            .retain(|id, _| !self.folder_watch.dismissed.contains_key(id));
        if found.changes != self.folder_watch.changes {
            let fresh = found
                .changes
                .iter()
                .filter(|(id, change)| self.folder_watch.changes.get(id) != Some(change))
                .count();
            self.folder_watch.changes = found.changes;
            self.refresh_watch_review(cx);
            if fresh > 0 {
                self.show_notice_with_action(
                    format!(
                        "{fresh} watched folder change{}",
                        if fresh == 1 { "" } else { "s" }
                    ),
                    "Review changes",
                    |app, cx| app.open_watch_review(cx),
                    cx,
                );
            }
            cx.notify();
        }
        if self.import_dialog.is_some()
            || self.importing
            || self.activity.running(ACTIVITY)
            || self.lightroom_dialog.is_some()
            || self.catalog_transfer_dialog.is_some()
        {
            return None;
        }
        let capture = self.folder_watch.capture.clone();
        let mut arrivals = Vec::new();
        if let Some(capture) = &capture
            && let Some(ready) = found.ready.get_mut(&capture.folder)
        {
            for (candidate, stamp) in std::mem::take(ready) {
                if capture.accepts(&candidate.path) {
                    arrivals.push((candidate, stamp));
                } else if candidate.path.parent() != Some(capture.folder.as_path()) {
                    // A recursive W25 watch can still import from its other subfolders.
                    ready.push((candidate, stamp));
                }
            }
        }
        let (path, mut ready, capture) =
            if let Some(capture) = capture.filter(|_| !arrivals.is_empty()) {
                // The scanner lists by path. Deliver a burst in file-time order.
                arrivals.sort_by_key(|(_, stamp)| stamp.modified);
                (capture.folder.clone(), arrivals, Some(capture))
            } else {
                let (path, ready) = found
                    .ready
                    .into_iter()
                    .find(|(_, ready)| !ready.is_empty())?;
                (path, ready, None)
            };
        let settings = self
            .folder_watch
            .config
            .folders
            .iter()
            .find(|folder| folder.path == path)?;
        let known = self.known_files();
        ready.retain(|(candidate, _)| !known.paths.contains(&candidate.path));
        if ready.is_empty() {
            return None;
        }
        let edits = crate::importer::ImportEdits::watched(
            capture.as_ref().map_or_else(
                || settings.develop.clone(),
                |session| session.develop.clone(),
            ),
            settings
                .metadata
                .as_ref()
                .and_then(|name| self.prefs.get(&METADATA_PRESETS).get(name).cloned()),
        );
        let treatment = crate::develop_defaults::ImportDevelop::new(self);
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress {
            phase: ingest::Phase::Importing,
            done: 0,
            total: ready.len(),
        }));
        let id = self.start_activity(
            ACTIVITY,
            Meter::Import(progress.clone(), cancel.clone()),
            cx,
        );
        self.activity_notes(
            id,
            vec![Note {
                subject: if capture.is_some() {
                    "Tethered capture"
                } else {
                    "Watched folder"
                }
                .into(),
                detail: path.display().to_string(),
            }],
        );
        self.folder_watch.importing = Some((id, cancel.clone()));
        let attempted = ready
            .iter()
            .map(|(candidate, stamp)| (candidate.path.clone(), *stamp))
            .collect();
        let is_capture = capture.is_some();
        let task = cx.background_spawn(async move {
            prepare_import(ready, known, treatment, capture, &cancel, &progress)
        });
        Some(Import {
            task,
            edits,
            activity: id,
            folder: path,
            capture: is_capture,
            attempted,
        })
    }

    fn finish_watch_import(
        &mut self,
        mut run: WatchedReport,
        edits: crate::importer::ImportEdits,
        id: Option<ActivityId>,
        folder: &Path,
        capture: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut failures: Vec<_> = run
            .report
            .failed
            .iter()
            .map(|(path, reason)| Failure::file(path.clone(), reason.clone()))
            .collect();
        let cancel = self
            .folder_watch
            .importing
            .take()
            .is_none_or(|(_, cancel)| cancel.load(Relaxed));
        let mut saved = true;
        let mut summary = if cancel || run.report.cancelled {
            "Watched folder import canceled".into()
        } else {
            match self.commit_watched_import(&run.report, edits, cx) {
                Ok(count) => {
                    run.rollback = None;
                    if capture
                        && count > 0
                        && let Some(photo) = self.catalog.photos().last()
                    {
                        self.tether_received(folder, photo.id, count, cx);
                    }
                    format!(
                        "Added {count} from {}",
                        folder
                            .file_name()
                            .unwrap_or(folder.as_os_str())
                            .to_string_lossy()
                    )
                }
                Err(error) => {
                    saved = false;
                    failures.push(Failure::new(None, "Catalog", error));
                    "Couldn’t record watched folder import".into()
                }
            }
        };
        if !run.report.duplicates.is_empty() {
            summary.push_str(&format!(
                " · {} duplicates skipped",
                run.report.duplicates.len()
            ));
        }
        if !failures.is_empty() {
            summary.push_str(&format!(" · {} failures", failures.len()));
        }
        self.finish_activity(id, summary, failures, None, cx);
        saved
    }

    fn watch_row_is_current(&self, id: PhotoId, change: &Change) -> bool {
        self.catalog.contains(id) && file_of(self.catalog.photo(id)) == Some(&change.original)
    }
}

struct WatchedReport {
    report: Report,
    unstable: HashSet<PathBuf>,
    // A cancelled worker can lose its awaiting task before returning to the app.
    rollback: Option<Plan>,
}

impl Drop for WatchedReport {
    fn drop(&mut self) {
        if let Some(plan) = &self.rollback {
            ingest::rollback(&mut self.report, plan);
        }
    }
}

fn prepare_import(
    ready: Vec<(Candidate, Stamp)>,
    known: ingest::Known,
    treatment: crate::develop_defaults::ImportDevelop,
    capture: Option<Capture>,
    cancel: &AtomicBool,
    progress: &Mutex<Progress>,
) -> WatchedReport {
    let (candidates, expected): (Vec<_>, Vec<_>) = ready.into_iter().unzip();
    let expected: HashMap<_, _> = candidates
        .iter()
        .map(|c| c.path.as_path())
        .zip(expected)
        .collect();
    let set = |p| *progress.lock().unwrap_or_else(|e| e.into_inner()) = p;
    let (plan, sequence) = match capture
        .as_ref()
        .map(|capture| capture.import_plan(&known))
        .transpose()
    {
        Ok(plan) => plan.unwrap_or_default(),
        Err(error) => {
            return WatchedReport {
                report: Report {
                    failed: vec![(capture.expect("capture plan").folder, error)],
                    ..Default::default()
                },
                unstable: HashSet::new(),
                rollback: None,
            };
        }
    };
    let mut report =
        ingest::run_starting_at(&candidates, &plan, &known, sequence.max(1), cancel, &set);
    let unstable: HashSet<PathBuf> = expected
        .into_iter()
        .filter_map(|(path, stamp)| (Stamp::read(path) != Some(stamp)).then(|| path.to_owned()))
        .collect();
    let discarded_stills: HashSet<_> = report.imported.iter()
        .filter(|file| unstable.contains(&file.source)).map(|file| file.path.clone()).collect();
    let mut discarded_clips = HashSet::new();
    report.motions.retain(|(still, clip)| {
        if discarded_stills.contains(still) {
            discarded_clips.insert(clip.clone());
            false
        } else {
            true
        }
    });
    report.imported.retain(|file| {
        if unstable.contains(&file.source) || discarded_clips.contains(&file.path) {
            ingest::discard_copy(file, &plan);
            false
        } else {
            true
        }
    });
    report.failed.retain(|(path, _)| !unstable.contains(path));
    report.duplicates.retain(|path| !unstable.contains(path));
    let total = report.imported.len();
    treatment.prepare_files(&mut report, cancel, |i, _| {
        set(Progress {
            phase: ingest::Phase::Previews,
            done: i,
            total,
        })
    });
    let rollback = (plan.mode == ingest::Mode::Copy || !report.motions.is_empty()).then_some(plan);
    WatchedReport {
        report,
        unstable,
        rollback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tether_session_discarded_report_rolls_back_uncommitted_copies() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().canonicalize().unwrap();
        let source = folder.join("camera.png");
        image::RgbImage::from_pixel(16, 12, image::Rgb([30, 90, 127]))
            .save(&source)
            .unwrap();
        let capture = Capture {
            folder,
            prefix: Some("Proof".into()),
            develop: None,
        };
        let cancel = AtomicBool::new(false);
        let known = ingest::Known::default();
        let (plan, sequence) = capture.import_plan(&known).unwrap();
        let candidates = ingest::scan_watched(&capture.folder, false, &cancel, |_, _| {});
        let report =
            ingest::run_starting_at(&candidates, &plan, &known, sequence, &cancel, &|_| {});
        let copy = capture.folder.join("Captures/Proof-0001.png");
        assert_eq!(report.imported.len(), 1);
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&source).unwrap());
        drop(WatchedReport {
            report,
            unstable: HashSet::new(),
            rollback: Some(plan),
        });
        assert!(!copy.exists());
        assert!(source.is_file());
    }

    #[test]
    fn watched_folder_waits_for_stable_files_and_excludes_nested_folders_by_default() {
        let root = tempfile::tempdir().unwrap();
        let mut config = WatchSettings {
            paused: false,
            folders: vec![WatchFolder {
                path: root.path().to_owned(),
                recursive: false,
                develop: None,
                metadata: None,
            }],
        };
        let original = root.path().join("arriving.jpg");
        let nested = root.path().join("subfolder");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("nested.jpg"), b"nested").unwrap();
        fs::write(&original, b"first part").unwrap();
        let mut scanner = Scanner::default();
        assert!(scanner.scan(&config, &[]).ready.is_empty());
        fs::write(&original, b"first and second parts").unwrap();
        assert!(scanner.scan(&config, &[]).ready.is_empty());
        let observation = scanner.scan(&config, &[]);
        assert_eq!(observation.ready[root.path()].len(), 1);
        assert_eq!(observation.ready[root.path()][0].0.path, original);
        let stamp = observation.ready[root.path()][0].1;
        scanner.attempted.insert(original, stamp);
        config.folders[0].recursive = true;
        assert!(scanner.scan(&config, &[]).ready.is_empty());
        assert_eq!(
            scanner.scan(&config, &[]).ready[root.path()][0].0.path,
            nested.join("nested.jpg")
        );
    }

    #[test]
    fn watched_folder_pairs_verified_moves_and_does_not_report_a_disconnected_root_as_deleted() {
        let root = tempfile::tempdir().unwrap();
        let watched = root.path().join("Inbox");
        fs::create_dir(&watched).unwrap();
        let config = WatchSettings {
            paused: false,
            folders: vec![WatchFolder {
                path: watched.clone(),
                recursive: true,
                develop: None,
                metadata: None,
            }],
        };
        let old = watched.join("original.jpg");
        let new = watched.join("renamed.jpg");
        fs::write(&old, b"original bytes").unwrap();
        let hash = ingest::hash_file(&old, &AtomicBool::new(false)).unwrap();
        let mut tracked = [Tracked {
            id: 23,
            path: old.clone(),
            size: Some(14),
            hash: Some(hash),
        }];
        let mut scanner = Scanner::default();
        assert!(scanner.scan(&config, &tracked).changes.is_empty());
        fs::rename(&old, &new).unwrap();
        assert!(scanner.scan(&config, &tracked).ready.is_empty());
        let noticed = scanner.scan(&config, &tracked);
        assert!(noticed.ready.is_empty());
        assert_eq!(noticed.changes[&23].original, old);
        assert_eq!(noticed.changes[&23].moved.as_ref().unwrap().0, new);
        tracked[0].path = new;
        let offline = root.path().join("Elsewhere");
        fs::rename(watched, offline).unwrap();
        let disconnected = scanner.scan(&config, &tracked);
        assert!(disconnected.changes.is_empty());
        assert!(disconnected.offline.contains(&config.folders[0].path));
        assert!(scanner.scan(&config, &tracked).changes.is_empty());
    }
}
