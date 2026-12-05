//! Keeping the catalog and the files' XMP in step, as Lightroom's metadata commands do:
//! - **Save Metadata to File** (⌘S) writes the selected photo's rating, keywords, title, caption
//!   and develop settings into its file or sidecar.
//! - **Read Metadata from File** (⌘⌥R) replaces them with what the file says.
//! - **Automatically write changes into XMP** (a catalog setting) saves after every change.
//! - Files are checked when the catalog opens, when the window comes forward and when a photo is
//!   selected. A file another app changed is flagged rather than overwritten.
//!
//! File work runs in the background. Apple Photos originals and samples are never written.

use std::collections::HashSet;

use gpui_pre::Context;

use crate::app::Laika;
use crate::catalog::{Photo, PhotoId};
use crate::host;
use crate::metadata::{self, Managed, Status};

/// Catalog meta key for the auto-write setting.
const AUTO_WRITE: &str = "auto_write_xmp";

/// After syncing with `file` (read from disk, with `stamp`): the catalog matches the file unless
/// it holds changes the file doesn't.
pub fn mark_synced(photo: &mut Photo, file: &Managed, stamp: String) {
    let catalog = Managed::of(photo);
    photo.xmp.digest = Some(if catalog.same_as(file) { catalog.digest() } else { file.digest() });
    photo.xmp.stamp = Some(stamp);
    photo.xmp.file_changed = false;
    photo.xmp.error = None;
}

/// What a background check or read found for one photo.
type Found = (PhotoId, Result<Option<(Managed, String)>, String>);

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
        self.auto_write_xmp = self.db.as_ref().and_then(|db| crate::save::lock(db).meta(AUTO_WRITE)).as_deref() == Some("on");
    }

    /// Turn "Automatically write changes into XMP" on or off. Turning it on writes every photo
    /// with unsaved changes, as Lightroom does.
    pub fn set_auto_write(&mut self, on: bool, cx: &mut Context<Self>) {
        self.auto_write_xmp = on;
        let saved = self.db.as_ref().map(|db| crate::save::lock(db).set_meta(AUTO_WRITE, if on { "on" } else { "off" }));
        if let Some(Err(e)) = saved {
            self.show_notice(format!("Couldn't save the setting: {e}"), cx);
        }
        if on {
            self.save_all_metadata(cx);
        }
        cx.notify();
    }

    /// Photos Laika writes metadata for.
    fn file_photos(&self) -> Vec<PhotoId> {
        self.catalog.photos().iter().filter(|p| metadata::writable_path(p).is_some()).map(|p| p.id).collect()
    }

    pub fn unsaved_metadata_count(&self) -> usize {
        self.catalog.photos().iter().filter(|p| metadata::status(p) == Status::CatalogNewer).count()
    }

    /// Write every photo whose catalog metadata is ahead of its file.
    pub fn save_all_metadata(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<PhotoId> = self
            .catalog
            .photos()
            .iter()
            .filter(|p| matches!(metadata::status(p), Status::CatalogNewer | Status::Failed))
            .map(|p| p.id)
            .collect();
        if ids.is_empty() {
            self.show_notice("Every file's metadata is up to date", cx);
            return;
        }
        let count = ids.len();
        self.save_metadata(ids, Overwrite::CatalogChanges, cx);
        self.show_notice(format!("Saving metadata to {count} file{}", if count == 1 { "" } else { "s" }), cx);
    }

    /// Called after a catalog write: with auto-write on, save the photos it carried to their files.
    pub fn after_catalog_write(&mut self, written: &[PhotoId], cx: &mut Context<Self>) {
        if !host::FILES || !self.auto_write_xmp {
            return;
        }
        let due: Vec<PhotoId> = written
            .iter()
            .copied()
            .filter(|id| self.catalog.contains(*id) && metadata::status(self.catalog.photo(*id)) == Status::CatalogNewer)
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
        self.save_metadata(writable, Overwrite::Always, cx);
    }

    /// Write the catalog's metadata for `ids` into their files, in the background.
    pub fn save_metadata(&mut self, ids: Vec<PhotoId>, overwrite: Overwrite, cx: &mut Context<Self>) {
        let mut jobs = Vec::new();
        for id in ids {
            if !self.catalog.contains(id) {
                continue;
            }
            if self.xmp_writing.contains(&id) {
                // Already being written: write again once that finishes, with whatever is newest.
                self.xmp_rewrite.insert(id);
                continue;
            }
            let photo = self.catalog.photo(id);
            let Some(path) = metadata::writable_path(photo) else { continue };
            if overwrite == Overwrite::CatalogChanges && photo.xmp.file_changed {
                continue;
            }
            self.xmp_writing.insert(id);
            jobs.push((id, path.to_path_buf(), Managed::of(photo), photo.as_shot));
        }
        if jobs.is_empty() {
            return;
        }
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(id, path, managed, as_shot)| {
                    let result = metadata::write(&path, &managed, as_shot);
                    (id, managed, result)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| this.finish_save(generation, results, overwrite, cx)).ok();
        })
        .detach();
    }

    fn finish_save(
        &mut self,
        generation: u64,
        results: Vec<(PhotoId, Managed, Result<String, String>)>,
        overwrite: Overwrite,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        let mut failures = Vec::new();
        let mut again = Vec::new();
        for (id, written, result) in results {
            self.xmp_writing.remove(&id);
            if !self.catalog.contains(id) {
                continue;
            }
            let photo = self.catalog.photo_mut(id);
            match result {
                Ok(stamp) => {
                    photo.xmp.digest = Some(written.digest());
                    photo.xmp.stamp = Some(stamp);
                    photo.xmp.file_changed = false;
                    photo.xmp.error = None;
                }
                Err(error) => {
                    failures.push(format!("{}: {error}", photo.name));
                    photo.xmp.error = Some(error);
                }
            }
            self.dirty.insert(id);
            if self.xmp_rewrite.remove(&id) {
                again.push(id);
            }
        }
        if !again.is_empty() {
            self.save_metadata(again, overwrite, cx);
        }
        match failures.as_slice() {
            [] => {}
            [one] => self.show_notice(format!("Couldn't save metadata to {one}"), cx),
            [first, rest @ ..] => {
                self.show_notice(format!("Couldn't save metadata to {first}, and {} more", rest.len()), cx)
            }
        }
        cx.notify();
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
        let jobs: Vec<_> = ids
            .into_iter()
            .filter(|id| !self.xmp_writing.contains(id))
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                let path = metadata::writable_path(photo)?.to_path_buf();
                Some((id, path, photo.xmp.clone(), photo.as_shot))
            })
            .collect();
        let generation = self.generation;
        let whole = only.is_none();
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .filter(|(_, path, _, _)| path.exists())
                .map(|(id, path, sync, as_shot)| (id, metadata::changed_on_disk(&path, &sync, as_shot)))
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
        let mut flagged = 0;
        for (id, result) in found {
            // A write that started meanwhile has newer information.
            if !self.catalog.contains(id) || self.xmp_writing.contains(&id) {
                continue;
            }
            let Ok(Some((file, stamp))) = result else { continue };
            let photo = self.catalog.photo_mut(id);
            let catalog = Managed::of(photo);
            if photo.xmp.stamp.is_none() || file.same_as(&catalog) {
                // First look at this file, or it changed without saying anything different.
                mark_synced(photo, &file, stamp);
            } else if !photo.xmp.file_changed {
                photo.xmp.file_changed = true;
                flagged += 1;
            } else {
                continue;
            }
            self.dirty.insert(id);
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
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                Some((id, metadata::writable_path(photo)?.to_path_buf(), photo.as_shot))
            })
            .collect();
        if jobs.is_empty() {
            self.show_notice("This photo's metadata lives only in the catalog", cx);
            return;
        }
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter().map(|(id, path, as_shot)| (id, metadata::read(&path, as_shot))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let (mut read, mut failed) = (0, None);
                for (id, result) in results {
                    if !this.catalog.contains(id) {
                        continue;
                    }
                    match result {
                        Ok((file, stamp)) => {
                            this.apply_file_metadata(id, file, stamp, cx);
                            read += 1;
                        }
                        Err(e) => failed = Some(e),
                    }
                }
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

    fn apply_file_metadata(&mut self, id: PhotoId, file: Managed, stamp: String, cx: &mut Context<Self>) {
        let photo = self.catalog.photo_mut(id);
        let settings_changed = photo.settings != file.settings;
        file.apply_to(photo);
        if settings_changed {
            let key = format!("read-metadata-{}", photo.history.len());
            photo.record(key, "Read metadata", "");
        }
        mark_synced(photo, &file, stamp);
        self.dirty.insert(id);
        if id == self.selected {
            self.sync_controls(cx);
            self.sync_metadata(cx);
            self.request_develop(cx);
        }
        cx.notify();
    }

    /// Forget sync work from the previous catalog.
    pub fn reset_metadata_sync(&mut self) {
        self.xmp_writing = HashSet::new();
        self.xmp_rewrite = HashSet::new();
        self.xmp_checking = false;
        self.load_metadata_settings();
    }
}
