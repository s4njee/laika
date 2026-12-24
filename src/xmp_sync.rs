//! Keeping the catalog and the files' XMP in step, as Lightroom's metadata commands do:
//! - **Save Metadata to File** (⌘S) writes the selected photo's rating, keywords, title, caption
//!   and develop settings into its file or sidecar.
//! - **Read Metadata from File** (⌘⌥R) replaces them with what the file says.
//! - **Automatically write changes into XMP** saves after each catalog write.
//! - Files are checked when the catalog opens, when the window comes forward and when a photo is
//!   selected. A file another app changed is flagged rather than overwritten.
//!
//! File work runs in the background. Apple Photos originals and samples are never written.

mod review;

use crate::settings::AUTO_WRITE_XMP;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_pre::{Context, Priority};

use crate::app::Laika;
use crate::catalog::{Photo, PhotoId};
use crate::host;
use crate::metadata::{self, Managed, SidecarEdit, Status};
use crate::metadata_policy::{KeywordOptions, WritePolicy};

/// After syncing with `file` (read from disk, with `stamp`): the catalog matches the file unless
/// it holds changes the file doesn't.
pub(crate) fn mark_synced(
    photo: &mut Photo, file: &Managed, stamp: String, policy: WritePolicy,
) {
    let catalog = Managed::of(photo).for_policy(policy);
    let on_disk = file.for_policy(policy);
    let digest = if catalog.same_as(&on_disk) { catalog.digest() } else { on_disk.digest() };
    photo.xmp.set_digests(&digest, &file.file_digest());
    photo.xmp.stamp = Some(stamp);
    photo.xmp.file_changed = false;
    photo.xmp.error = None;
}

type ReadResult = Result<(Managed, String), String>;
type Found = (PhotoId, PathBuf, Option<String>, Result<Option<(Managed, String)>, String>);

enum Written {
    Saved { stamp: String, file: String },
    FileChanged,
}

type WriteResult = Result<Written, String>;

fn external_change(path: &std::path::Path, sync: &metadata::Sync, as_shot: Option<(f32, f32)>, policy: WritePolicy) -> bool {
    if sync.stamp.is_none() { return false; }
    match metadata::changed_on_disk(path, sync, as_shot, policy) {
        Ok(None) => false,
        Ok(Some((file, _))) => sync.file_digest() != Some(file.file_digest().as_str()),
        Err(_) => true,
    }
}

/// Photos whose metadata [`Laika::save_metadata`] should write.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Overwrite {
    /// Only catalog changes; a file another app changed is left for the person to resolve.
    CatalogChanges,
    /// Whatever the file holds (Save Metadata to File).
    Always,
}

impl Laika {
    pub fn load_metadata_settings(&mut self) {
        self.auto_write_xmp = self.catalog_setting(&AUTO_WRITE_XMP).unwrap_or(false);
        self.backup_schedule = self.catalog_setting(&crate::settings::BACKUP_SCHEDULE)
            .unwrap_or(crate::save::BackupSchedule::Weekly);
    }

    /// Change the automatic write policy for the current catalog.
    pub fn set_auto_write(&mut self, on: bool, cx: &mut Context<Self>) {
        self.change_catalog_preferences(cx, |prefs| prefs.set(&AUTO_WRITE_XMP, Some(on)));
    }

    /// Photos Laika writes metadata for.
    fn file_photos(&self) -> Vec<PhotoId> {
        self.catalog.photos().iter().filter(|p| metadata::writable_path(p).is_some()).map(|p| p.id).collect()
    }

    pub(crate) fn metadata_status(&self, photo: &Photo) -> Status {
        metadata::status_with(photo, WritePolicy::for_app(self))
    }

    pub fn unsaved_metadata_count(&self) -> usize {
        let policy = WritePolicy::for_app(self);
        self.catalog.photos().iter().filter(|p| metadata::status_with(p, policy) == Status::CatalogNewer).count()
    }

    /// Write every photo whose catalog metadata is ahead of its file.
    pub fn save_all_metadata(&mut self, cx: &mut Context<Self>) {
        let policy = WritePolicy::for_app(self);
        let captures = self.save_sidecar_edits(&self.file_photos(), true, false, cx);
        let ids: Vec<PhotoId> = self
            .catalog
            .photos()
            .iter()
            .filter(|p| !p.xmp.pending(policy) && matches!(metadata::status_with(p, policy), Status::CatalogNewer | Status::Failed))
            .map(|p| p.id)
            .collect();
        if ids.is_empty() {
            if captures == 0 {
                self.show_notice("Every file's metadata is up to date", cx);
            }
            return;
        }
        let count = ids.len();
        self.save_metadata(ids, Overwrite::CatalogChanges, cx);
        self.show_notice(format!("Saving metadata to {count} file{}", if count == 1 { "" } else { "s" }), cx);
    }

    /// Called after a catalog write: with auto-write on, save the photos it carried to their files.
    pub fn after_catalog_write(&mut self, written: &[PhotoId], cx: &mut Context<Self>) {
        if !host::FILES {
            return;
        }
        let policy = WritePolicy::for_app(self);
        self.save_sidecar_edits(written, false, false, cx);
        if !self.auto_write_xmp {
            return;
        }
        let due: Vec<PhotoId> = written
            .iter()
            .copied()
            .filter(|&id| {
                if !self.catalog.contains(id) {
                    return false;
                }
                let photo = self.catalog.photo(id);
                !photo.xmp.pending(policy) && metadata::status_with(photo, policy) == Status::CatalogNewer
                    && !photo.xmp.capture_only_digest.as_ref().is_some_and(|digest| *digest == Managed::of(photo).for_policy(policy).digest())
            })
            .collect();
        if !due.is_empty() {
            self.save_metadata(due, Overwrite::CatalogChanges, cx);
        }
    }

    /// Save Metadata to File(s) for the photos the action applies to.
    pub fn save_selected_metadata(&mut self, cx: &mut Context<Self>) {
        if !host::FILES || !self.has_photos() {
            return;
        }
        let targets = self.targets();
        let writable: Vec<PhotoId> =
            targets.iter().copied().filter(|id| metadata::writable_path(self.catalog.photo(*id)).is_some()).collect();
        if writable.is_empty() {
            let why = match self.photo().origin {
                crate::catalog::Origin::ApplePhotos { .. } => "Apple Photos originals are never written to",
                _ => "There is no file to write to",
            };
            self.show_notice(format!("{why}; the metadata stays in the catalog"), cx);
            return;
        }
        if targets.len() > 1 {
            let skipped = targets.len() - writable.len();
            let note = if skipped > 0 { format!(" ({skipped} without a writable file skipped)") } else { String::new() };
            self.show_notice(format!("Saving metadata to {} files{note}", writable.len()), cx);
        }
        self.save_sidecar_edits(&writable, true, true, cx);
        self.save_metadata(writable, Overwrite::Always, cx);
    }

    /// Write the catalog's metadata for `ids` into their files, in the background.
    pub fn save_metadata(&mut self, ids: Vec<PhotoId>, overwrite: Overwrite, cx: &mut Context<Self>) {
        let policy = WritePolicy::for_app(self);
        let keyword_options = KeywordOptions::for_app(self);
        let mut jobs = Vec::new();
        for id in ids {
            if !self.catalog.contains(id) || self.undo_log.trash_pending.contains(&id) {
                continue;
            }
            if self.xmp_writing.contains(&id) {
                // Already being written: write again once that finishes, with whatever is newest.
                self.xmp_rewrite.entry(id).and_modify(|queued| {
                    if overwrite == Overwrite::Always {
                        *queued = overwrite;
                    }
                }).or_insert(overwrite);
                continue;
            }
            let photo = self.catalog.photo(id);
            let Some(path) = metadata::writable_path(photo) else { continue };
            if overwrite == Overwrite::CatalogChanges && photo.xmp.file_changed {
                continue;
            }
            self.xmp_writing.insert(id);
            let mut managed = Managed::of(photo);
            let digest = managed.for_policy(policy).digest();
            if policy.keywords {
                managed.keywords = self.catalog.keyword_book.output_words(&managed.keywords, keyword_options, false);
            }
            jobs.push((id, photo.name.clone(), path.to_path_buf(), managed, digest, photo.xmp.clone(), photo.as_shot));
        }
        if jobs.is_empty() {
            return;
        }
        let generation = self.generation;
        use std::sync::atomic::Ordering::Relaxed;
        let progress = Arc::new(crate::export::Progress::default());
        progress.total.store(jobs.len(), Relaxed);
        let activity = self.start_activity("Write metadata", crate::activity::Meter::Files(progress.clone()), cx);
        let worker_progress = progress.clone();
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(id, name, path, managed, digest, sync, as_shot)| {
                    let result = (!worker_progress.cancelled()).then(|| {
                        let result = if overwrite == Overwrite::CatalogChanges && external_change(&path, &sync, as_shot, policy) {
                            Ok(Written::FileChanged)
                        } else {
                            metadata::write_with(&path, &managed, as_shot, policy)
                                .map(|(stamp, file)| Written::Saved { stamp, file: file.file_digest() })
                        };
                        worker_progress.done.fetch_add(1, Relaxed);
                        result
                    });
                    (id, name, path, digest, result)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                let failures = results.iter().filter_map(|(id, name, _, _, result)| {
                    let error = result.as_ref()?.as_ref().err()?;
                    Some(crate::activity::Failure::new(Some(*id), name.clone(), error.clone()))
                }).collect();
                let done = progress.done.load(Relaxed);
                let summary = if progress.cancelled() && done < results.len() {
                    format!("Metadata write cancelled after {done} of {} files", results.len())
                } else { format!("Processed metadata for {done} files") };
                this.finish_activity(activity, summary, failures, None, cx);
                this.finish_save(generation, results, cx);
            }).ok();
        })
        .detach();
    }

    fn finish_save(
        &mut self,
        generation: u64,
        results: Vec<(PhotoId, String, PathBuf, String, Option<WriteResult>)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        let mut failures = Vec::new();
        let mut completed = Vec::new();
        for (id, _, path, written, result) in results {
            self.xmp_writing.remove(&id);
            completed.push(id);
            if !self.catalog.contains(id) {
                continue;
            }
            let Some(result) = result else { continue };
            let photo = self.catalog.photo_mut(id);
            if metadata::writable_path(photo) != Some(path.as_path()) { continue; }
            match result {
                Ok(Written::Saved { stamp, file }) => {
                    photo.xmp.set_digests(&written, &file);
                    photo.xmp.stamp = Some(stamp);
                    photo.xmp.file_changed = false;
                    photo.xmp.error = None;
                    photo.xmp.capture_only_digest = None;
                }
                Ok(Written::FileChanged) => photo.xmp.file_changed = true,
                Err(error) => {
                    failures.push(format!("{}: {error}", photo.name));
                    photo.xmp.error = Some(error);
                }
            }
            self.dirty.insert(id);
        }
        self.resume_metadata_writes(&completed, cx);
        self.save_now(cx);
        match failures.as_slice() {
            [] => {}
            [one] => self.show_notice(format!("Couldn't save metadata to {one}"), cx),
            [first, rest @ ..] => {
                self.show_notice(format!("Couldn't save metadata to {first}, and {} more", rest.len()), cx)
            }
        }
        cx.notify();
    }

    /// Share the per-photo writer with ordinary metadata, even for RAWs where both
    /// operations update the same packet. Capture time and GPS use the dedicated sidecar path.
    fn save_sidecar_edits(&mut self, ids: &[PhotoId], retry: bool, force: bool, cx: &mut Context<Self>) -> usize {
        if !host::FILES {
            return 0;
        }
        let policy = WritePolicy::for_app(self);
        let mut jobs = Vec::new();
        for &id in ids {
            if !self.catalog.contains(id) || self.xmp_writing.contains(&id) || self.undo_log.trash_pending.contains(&id) {
                continue;
            }
            let photo = self.catalog.photo(id);
            let Some(path) = metadata::writable_path(photo) else { continue };
            if photo.xmp.pending(policy) && (force || !photo.xmp.file_changed) && (retry || photo.xmp.error.is_none()) {
                let mut edit = SidecarEdit::of(photo);
                if !policy.location { edit.location = None; }
                self.xmp_writing.insert(id);
                let digest = Managed::of(photo).for_policy(policy).digest();
                jobs.push((id, photo.name.clone(), path.to_path_buf(), edit, digest, photo.xmp.clone(), photo.as_shot));
            }
        }
        let count = jobs.len();
        if count == 0 {
            return 0;
        }
        let generation = self.generation;
        use std::sync::atomic::Ordering::Relaxed;
        let progress = Arc::new(crate::export::Progress::default());
        progress.total.store(count, Relaxed);
        let activity = self.start_activity("Write photo corrections", crate::activity::Meter::Files(progress.clone()), cx);
        let worker = progress.clone();
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter().map(|(id, name, path, edit, digest, sync, as_shot)| {
                let result = (!worker.cancelled()).then(|| {
                    let result = if !force && external_change(&path, &sync, as_shot, policy) {
                        Ok(Written::FileChanged)
                    } else {
                        metadata::write_corrections(&path, edit, policy).and_then(|stamp| {
                            metadata::read_with(&path, as_shot, policy)
                                .map(|(file, _)| Written::Saved { stamp, file: file.file_digest() })
                        })
                    };
                    worker.done.fetch_add(1, Relaxed);
                    result
                });
                (id, name, path, edit, digest, result)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |app, cx| {
                let failures = results.iter().filter_map(|(id, name, _, _, _, result)| {
                    let error = result.as_ref()?.as_ref().err()?;
                    Some(crate::activity::Failure::new(Some(*id), name.clone(), error.clone()))
                }).collect();
                let done = progress.done.load(Relaxed);
                let summary = if progress.cancelled() && done < count {
                    format!("Correction write cancelled after {done} of {count} files")
                } else {
                    format!("Processed corrections for {done} files")
                };
                app.finish_activity(activity, summary, failures, None, cx);
                if app.generation == generation {
                    app.finish_sidecar_edits(results, cx);
                }
            }).ok();
        }).detach();
        count
    }

    fn finish_sidecar_edits(
        &mut self,
        results: Vec<(PhotoId, String, PathBuf, SidecarEdit, String, Option<WriteResult>)>,
        cx: &mut Context<Self>,
    ) {
        let mut completed = Vec::new();
        let mut failed = 0;
        let mut first_failure = None;
        for (id, name, path, edit, digest, result) in results {
            self.xmp_writing.remove(&id);
            let Some(result) = result else {
                // Keep the desired date pending for a retry.
                if self.catalog.contains(id) {
                    let photo = self.catalog.photo_mut(id);
                    photo.xmp.error = Some("Sidecar write cancelled".into());
                }
                completed.push(id);
                continue;
            };
            completed.push(id);
            if !self.catalog.contains(id) {
                continue;
            }
            let photo = self.catalog.photo_mut(id);
            if metadata::writable_path(photo) != Some(path.as_path()) { continue; }
            let current = SidecarEdit::of(photo);
            match result {
                Ok(Written::Saved { stamp, file }) => {
                    if let Some(catalog) = photo.xmp.catalog_digest().map(str::to_owned) {
                        photo.xmp.set_digests(&catalog, &file);
                    }
                    photo.xmp.stamp = Some(stamp);
                    if edit.date.is_some() && edit.date == current.date { photo.xmp.capture_pending = false; }
                    if edit.location.is_some() && edit.location == current.location { photo.xmp.location_pending = false; }
                    photo.xmp.capture_only_digest = Some(digest);
                    photo.xmp.error = None;
                }
                Ok(Written::FileChanged) => photo.xmp.file_changed = true,
                Err(error) => {
                    photo.xmp.error = Some(error.clone());
                    failed += 1;
                    first_failure.get_or_insert((name, error));
                }
            }
            self.dirty.insert(id);
        }
        self.resume_metadata_writes(&completed, cx);
        self.save_now(cx);
        if let Some((name, error)) = first_failure {
            let more = if failed > 1 { format!(" and {} more", failed - 1) } else { String::new() };
            self.show_notice(format!("Couldn't write corrections for {name}{more}: {error}"), cx);
        }
        cx.notify();
    }

    fn resume_metadata_writes(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        self.save_sidecar_edits(ids, false, false, cx);
        let (mut automatic, mut explicit) = (Vec::new(), Vec::new());
        for &id in ids {
            match self.xmp_rewrite.remove(&id) {
                Some(Overwrite::Always) => explicit.push(id),
                Some(Overwrite::CatalogChanges) => automatic.push(id),
                None => {}
            }
        }
        self.save_metadata(explicit, Overwrite::Always, cx);
        self.save_metadata(automatic, Overwrite::CatalogChanges, cx);
    }

    /// Check files for changes made by other apps: every file photo, or just `only`.
    pub fn check_files(&mut self, only: Option<PhotoId>, cx: &mut Context<Self>) {
        // Without files no other app has one to change.
        if !host::FILES {
            return;
        }
        let ids = match only {
            Some(id) if self.catalog.contains(id) => vec![id],
            Some(_) => return,
            None => {
                if self.xmp_checking {
                    return;
                }
                self.xmp_checking = true;
                self.file_photos()
            }
        };
        self.save_sidecar_edits(&ids, false, false, cx);
        let jobs: Vec<_> = ids
            .into_iter()
            .filter(|id| !self.xmp_writing.contains(id))
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                let path = metadata::writable_path(photo)?.to_path_buf();
                Some((id, path, photo.xmp.clone(), photo.as_shot))
            })
            .collect();
        let policy = WritePolicy::for_app(self);
        let generation = self.generation;
        let whole = only.is_none();
        let task = cx.background_executor().spawn_with_priority(Priority::Low, async move {
            jobs.into_iter()
                .filter(|(_, path, _, _)| path.exists())
                .map(|(id, path, sync, as_shot)| {
                    let found = metadata::changed_on_disk(&path, &sync, as_shot, policy);
                    (id, path, sync.stamp, found)
                })
                .collect::<Vec<Found>>()
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            this.update(cx, |this, cx| this.finish_check(generation, found, whole, cx)).ok();
        })
        .detach();
    }

    fn finish_check(&mut self, generation: u64, found: Vec<Found>, whole: bool, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        if whole {
            self.xmp_checking = false;
        }
        let policy = WritePolicy::for_app(self);
        let auto_read = self.catalog_setting(&crate::settings::XMP_READ_AUTO);
        let mut flagged = 0;
        let mut automatic = Vec::new();
        for (id, path, previous, result) in found {
            if !self.catalog.contains(id) || self.xmp_writing.contains(&id) { continue; }
            let Ok(Some((file, stamp))) = result else { continue };
            let photo = self.catalog.photo(id);
            if photo.xmp.stamp != previous || metadata::writable_path(photo) != Some(path.as_path()) {
                continue;
            }
            let file_digest = file.file_digest();
            let known = photo.xmp.file_digest() == Some(file_digest.as_str());
            let equivalent = file.same_as(&Managed::of(photo))
                && file.capture_time.is_none_or(|time| Some(time) == photo.capture_time)
                && file.location.is_none_or(|location| Some(location) == photo.location_edit);
            if known {
                let photo = self.catalog.photo_mut(id);
                photo.xmp.stamp = Some(stamp);
                photo.xmp.file_changed = false;
            } else if previous.is_none() || equivalent {
                mark_synced(self.catalog.photo_mut(id), &file, stamp, policy);
            } else if auto_read && matches!(metadata::status_with(photo, policy), Status::InSync | Status::FileNewer) {
                automatic.push((id, file, stamp));
                continue;
            } else if !photo.xmp.file_changed {
                self.catalog.photo_mut(id).xmp.file_changed = true;
                flagged += 1;
            } else {
                continue;
            }
            self.dirty.insert(id);
        }
        if !automatic.is_empty() {
            let count = automatic.len();
            let ids: Vec<_> = automatic.iter().map(|(id, ..)| *id).collect();
            let before = self.capture_photos(&ids, true);
            for (id, file, stamp) in automatic {
                self.apply_file_metadata(id, file, stamp, true, cx);
            }
            self.record_catalog_and_photos(None, "read file metadata", before, None);
            self.auto_sync_base = self.has_photos().then(|| (self.selected, self.photo().settings));
            self.save_now(cx);
            if flagged == 0 {
                self.show_notice(format!("Read external metadata for {count} photo{}", if count == 1 { "" } else { "s" }), cx);
            }
        }
        if flagged > 0 {
            self.show_notice(
                format!(
                    "{flagged} photo{} changed in another app. Select one to read or overwrite its metadata.",
                    if flagged == 1 { "'s metadata was" } else { "s' metadata was" }
                ),
                cx,
            );
        }
        cx.notify();
    }

    /// Read Metadata from File(s) for the photos the action applies to: each file's values
    /// replace the catalog's.
    pub fn read_selected_metadata(&mut self, cx: &mut Context<Self>) {
        if !host::FILES || !self.has_photos() {
            return;
        }
        let jobs: Vec<_> = self
            .targets()
            .into_iter()
            .filter(|id| !self.xmp_writing.contains(id))
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                Some((id, metadata::writable_path(photo)?.to_path_buf(), photo.as_shot, (photo.capture_time, photo.xmp.capture_pending), (photo.location_edit, photo.xmp.location_pending)))
            })
            .collect();
        if jobs.is_empty() {
            self.show_notice("This photo's metadata lives only in the catalog", cx);
            return;
        }
        let generation = self.generation;
        let policy = WritePolicy::for_app(self);
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter().map(|(id, path, as_shot, capture, location)| {
                let result: ReadResult = metadata::read_with(&path, as_shot, policy);
                (id, capture, location, result)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let ids: Vec<_> = results.iter().filter(|(_, _, _, result)| result.is_ok()).map(|(id, ..)| *id).collect();
                let before = this.capture_photos(&ids, true);
                let (mut read, mut failed) = (0, None);
                for (id, capture, location, result) in results {
                    if !this.catalog.contains(id) {
                        continue;
                    }
                    match result {
                        Ok((mut file, stamp)) => {
                            let current = this.catalog.photo(id);
                            if capture != (current.capture_time, current.xmp.capture_pending) {
                                file.capture_time = None;
                            }
                            if location != (current.location_edit, current.xmp.location_pending) {
                                file.location = None;
                            }
                            this.apply_file_metadata(id, file, stamp, false, cx);
                            read += 1;
                        }
                        Err(e) => failed = Some(e),
                    }
                }
                this.record_catalog_and_photos(None, "read file metadata", before, None);
                this.auto_sync_base = this.has_photos().then(|| (this.selected, this.photo().settings));
                this.save_now(cx);
                match (read, failed) {
                    (_, Some(e)) => this.show_notice(format!("Couldn't read metadata: {e}"), cx),
                    (1, None) => this.show_notice("Read metadata from the file", cx),
                    (n, None) => this.show_notice(format!("Read metadata from {n} files"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_file_metadata(&mut self, id: PhotoId, mut file: Managed, stamp: String, automatic: bool, cx: &mut Context<Self>) {
        let policy = WritePolicy::for_app(self);
        let photo = self.catalog.photo_mut(id);
        let file_digest = file.file_digest();
        if automatic { file.preserve_catalog_only(photo, policy); }
        let settings_changed = photo.settings != file.settings;
        let capture_changed = file.capture_time.is_some_and(|time| Some(time) != photo.capture_time);
        file.apply_to(photo);
        if file.capture_time.is_some() {
            photo.xmp.capture_pending = false;
        }
        if file.location.is_some() { photo.xmp.location_pending = false; }
        if settings_changed {
            let key = format!("read-metadata-{}", photo.history.len());
            photo.record(key, "Read metadata", "");
        }
        let digest = Managed::of(photo).for_policy(policy).digest();
        photo.xmp.set_digests(&digest, &file_digest);
        photo.xmp.stamp = Some(stamp);
        photo.xmp.file_changed = false;
        photo.xmp.error = None;
        self.dirty.insert(id);
        if capture_changed {
            self.reveal_pending = true;
        }
        if id == self.selected {
            self.sync_controls(cx);
            self.sync_metadata(cx);
            self.request_develop(cx);
        }
        cx.notify();
    }

    /// Forget sync work from the previous catalog.
    pub fn reset_metadata_sync(&mut self) {
        self.xmp_review_dialog = None;
        self.xmp_writing = HashSet::new();
        self.xmp_rewrite.clear();
        self.xmp_checking = false;
        self.load_metadata_settings();
    }
}
