//! Saving: the background write queue, the save indicator and failure banner, notices shown as
//! toasts, and catalog backups (on a schedule, on demand, and restore).
//!
//! Writes run one at a time on a background thread, each a snapshot of what changed. Edits made
//! while a write runs go into the next one, so an older snapshot can never land after a newer
//! one. A failed write puts everything it carried back into the dirty set: edits stay in memory
//! and are retried until a write succeeds.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_pre::{AppContext, Context, IntoElement, SharedString, div, prelude::*, px};
use mkit::inline_alert::{ActionInvoked, InlineAlert, Severity};
use mkit::toast::{OpenChanged, Toast};
use mkit::tooltip::Tooltip;

use crate::app::Laika;
use crate::assets::Icon;
use crate::db::{CatalogMeta, Db, WriteBatch};
use crate::host;
use crate::ui::{self, icon, layout, palette, theme};

/// The open catalog's database, shared with background writes.
pub type Store = Arc<Mutex<Db>>;

pub fn lock(store: &Store) -> MutexGuard<'_, Db> {
    store.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// After a failed write, try again this often.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// Backups kept per catalog; older ones are removed after a new one is made.
const KEEP_BACKUPS: usize = 10;
const BACKUP_EXTENSION: &str = "laika-backup";
const LEGACY_BACKUP_EXTENSION: &str = "silverprint-backup";

#[derive(Clone, Debug, PartialEq)]
pub enum SaveStatus {
    Saved,
    Pending,
    Saving,
    Failed(String),
    /// The catalog couldn't be opened at all; nothing can be saved.
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupSchedule {
    Never,
    OnQuit,
    Daily,
    Weekly,
}

impl BackupSchedule {
    pub const ALL: [BackupSchedule; 4] =
        [BackupSchedule::Weekly, BackupSchedule::Daily, BackupSchedule::OnQuit, BackupSchedule::Never];

    pub fn id(self) -> &'static str {
        match self {
            BackupSchedule::Never => "never",
            BackupSchedule::OnQuit => "quit",
            BackupSchedule::Daily => "daily",
            BackupSchedule::Weekly => "weekly",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BackupSchedule::Never => "Never",
            BackupSchedule::OnQuit => "Every time Laika quits",
            BackupSchedule::Daily => "Once a day, when Laika quits",
            BackupSchedule::Weekly => "Once a week, when Laika quits",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or(BackupSchedule::Weekly)
    }

    /// Whether a backup is due at quit, given when the last one was made.
    pub fn due(self, last: Option<i64>, now: i64) -> bool {
        let since = now - last.unwrap_or(i64::MIN / 2);
        match self {
            BackupSchedule::Never => false,
            BackupSchedule::OnQuit => true,
            BackupSchedule::Daily => since >= 86_400,
            BackupSchedule::Weekly => since >= 7 * 86_400,
        }
    }
}

/// A backup file next to the catalog, newest first in listings.
#[derive(Clone, Debug)]
pub struct Backup {
    pub path: PathBuf,
    pub label: String,
    pub size: u64,
}

pub fn backup_dir(catalog: &Path) -> PathBuf {
    catalog.parent().map_or_else(|| PathBuf::from("Backups"), |dir| dir.join("Backups"))
}

fn stem(catalog: &Path) -> String {
    catalog.file_stem().map_or_else(|| "Catalog".into(), |s| s.to_string_lossy().into_owned())
}

/// The catalog's backups, newest first.
pub fn list_backups(catalog: &Path) -> Vec<Backup> {
    let prefix = format!("{} ", stem(catalog));
    let Ok(entries) = std::fs::read_dir(backup_dir(catalog)) else { return Vec::new() };
    let mut backups: Vec<(SystemTime, Backup)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let is_backup = path.extension().is_some_and(|e| e == BACKUP_EXTENSION || e == LEGACY_BACKUP_EXTENSION)
                && name.starts_with(&prefix);
            let meta = entry.metadata().ok()?;
            is_backup.then(|| {
                let label = name[prefix.len()..].to_string();
                (meta.modified().unwrap_or(UNIX_EPOCH), Backup { path, label, size: meta.len() })
            })
        })
        .collect();
    backups.sort_by(|a, b| b.0.cmp(&a.0));
    backups.into_iter().map(|(_, b)| b).collect()
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `<stem> 2026-10-01 153012[ <note>].laika-backup`
fn backup_path(catalog: &Path, note: Option<&str>) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    let note = note.map_or(String::new(), |n| format!(" {n}"));
    backup_dir(catalog).join(format!("{} {stamp}{note}.{BACKUP_EXTENSION}", stem(catalog)))
}

/// Back the catalog up and keep only the newest backups. Runs with the database locked.
fn make_backup(db: &Db, catalog: &Path, note: Option<&str>) -> Result<PathBuf, String> {
    let target = backup_path(catalog, note);
    db.backup_to(&target)?;
    db.set_meta("last_backup_at", &now_secs().to_string())?;
    for old in list_backups(catalog).into_iter().skip(KEEP_BACKUPS) {
        let _ = std::fs::remove_file(old.path);
    }
    Ok(target)
}

impl Laika {
    pub fn has_unsaved(&self) -> bool {
        !self.dirty.is_empty() || self.catalog_dirty || self.pending_ui.is_some()
    }

    pub fn save_status(&self) -> SaveStatus {
        match (&self.db, &self.save_error) {
            (None, error) => SaveStatus::Unavailable(error.clone().unwrap_or_else(|| "The catalog isn't open.".into())),
            (Some(_), Some(error)) => SaveStatus::Failed(error.clone()),
            _ if self.writing => SaveStatus::Saving,
            _ if self.has_unsaved() => SaveStatus::Pending,
            _ => SaveStatus::Saved,
        }
    }

    /// Everything changed since the last write, taken out of the dirty set.
    fn take_batch(&mut self) -> WriteBatch {
        let photos = self
            .dirty
            .drain()
            .filter(|id| self.catalog.contains(*id))
            .map(|id| self.catalog.photo(id).clone())
            .collect();
        let meta = std::mem::take(&mut self.catalog_dirty).then(|| CatalogMeta::of(&self.catalog));
        WriteBatch { photos, meta, ui: self.pending_ui.take() }
    }

    /// Put a batch that didn't land back into the dirty set, without overwriting anything newer.
    fn restore_batch(&mut self, batch: WriteBatch) {
        self.dirty.extend(batch.photos.iter().map(|p| p.id));
        self.catalog_dirty |= batch.meta.is_some();
        if self.pending_ui.is_none() {
            self.pending_ui = batch.ui;
        }
    }

    /// Write whatever has changed in the background. If a write is already running, the
    /// changes go into the next one, which starts as soon as it finishes.
    pub fn save_now(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        if self.writing {
            return;
        }
        let batch = self.take_batch();
        if batch.is_empty() {
            return;
        }
        self.writing = true;
        let generation = self.generation;
        let job = cx.background_executor().spawn({
            let batch = batch.clone();
            async move { lock(&store).write(&batch) }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| this.finish_write(generation, batch, result, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_write(&mut self, generation: u64, batch: WriteBatch, result: Result<(), String>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return; // That catalog was flushed and closed when another opened.
        }
        self.writing = false;
        match result {
            Ok(()) => {
                self.save_error = None;
                self.retry_task = None;
                self.last_saved = Some(chrono::Local::now());
                if batch.ui.is_some() {
                    self.saved_ui = batch.ui.clone();
                }
                let written: Vec<_> = batch.photos.iter().map(|p| p.id).collect();
                self.after_catalog_write(&written, cx);
                if self.has_unsaved() {
                    self.save_now(cx);
                }
            }
            Err(error) => {
                self.restore_batch(batch);
                self.save_error = Some(error);
                self.schedule_retry(cx);
            }
        }
        self.sync_failure_alert(cx);
        cx.notify();
    }

    fn schedule_retry(&mut self, cx: &mut Context<Self>) {
        if self.retry_task.is_some() {
            return;
        }
        self.retry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            this.update(cx, |this, cx| {
                this.retry_task = None;
                this.save_now(cx);
            })
            .ok();
        }));
    }

    pub fn retry_save(&mut self, cx: &mut Context<Self>) {
        self.retry_task = None;
        if self.db.is_none() {
            self.open_catalogs(cx);
            return;
        }
        self.save_now(cx);
    }

    /// Write everything now, waiting for a running write to finish first. Used at quit and when
    /// switching catalogs.
    pub fn flush_blocking(&mut self) -> Result<(), String> {
        let Some(store) = self.db.clone() else { return Ok(()) };
        let batch = self.take_batch();
        if batch.is_empty() {
            return Ok(());
        }
        let result = lock(&store).write(&batch);
        match &result {
            Ok(()) => {
                self.save_error = None;
                self.last_saved = Some(chrono::Local::now());
                if batch.ui.is_some() {
                    self.saved_ui = batch.ui;
                }
            }
            Err(error) => {
                self.save_error = Some(error.clone());
                self.restore_batch(batch);
            }
        }
        result
    }

    /// Keep the failure banner in step with the save state.
    pub fn sync_failure_alert(&mut self, cx: &mut Context<Self>) {
        let (title, message, action) = match self.save_status() {
            SaveStatus::Failed(reason) => (
                "Changes aren't being saved",
                format!("{reason} Your edits are kept and saved as soon as the catalog can be written. Retrying every 10 seconds."),
                "Retry now",
            ),
            SaveStatus::Unavailable(reason) => (
                "This catalog couldn't be opened",
                format!("{reason} Edits made now are lost when Laika quits."),
                "Open another catalog…",
            ),
            _ => {
                self.failure_alert = None;
                return;
            }
        };
        if self.failure_alert.as_ref().is_some_and(|(shown, ..)| *shown == message) {
            return;
        }
        let alert = cx.new(|_| {
            InlineAlert::new(Severity::Error, message.clone()).id("save-failure").title(title).action(action)
        });
        let subscription = cx.subscribe(&alert, |this, _, _: &ActionInvoked, cx| this.retry_save(cx));
        self.failure_alert = Some((message, alert, subscription));
    }

    /// The header's save indicator.
    pub fn render_save_status(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let danger = t.colors.danger;
        let saved_at = self
            .last_saved
            .map(|time| format!("All changes saved · {}", time.format("%H:%M:%S")));
        let (label, tip, failed): (&str, String, bool) = match self.save_status() {
            SaveStatus::Saved => ("Saved", saved_at.unwrap_or_else(|| "All changes saved".into()), false),
            SaveStatus::Pending | SaveStatus::Saving => ("Saving…", "Writing changes to the catalog".into(), false),
            SaveStatus::Failed(reason) => ("Not saved", format!("{reason} Click to retry."), true),
            SaveStatus::Unavailable(reason) => ("Not saved", reason, true),
        };
        Tooltip::new(
            tip,
            div()
                .id("save-status")
                .flex()
                .items_center()
                .gap(px(t.spacing.xsmall))
                .h(px(t.controls.xsmall))
                .px(px(t.spacing.small))
                .rounded(px(t.radii.medium))
                .text_size(px(t.typography.caption))
                .text_color(if failed { danger } else { p.text_muted })
                .when(label == "Saved", |e| e.child(icon(Icon::Check, layout::ICON_SMALL, p.text_muted)))
                .when(failed, |e| e.cursor_pointer().hover(move |s| s.bg(p.muted)))
                .child(label)
                .when(failed, |e| e.on_click(cx.listener(|this, _, _, cx| this.retry_save(cx)))),
        )
        .id(ui::id("save-status-tip"))
    }

    // ---------------------------------------------------------------- notices

    /// Show a short message as a toast in the bottom-right corner.
    pub fn show_notice(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text: SharedString = text.into();
        let toast = cx.new(|_| Toast::new(text.to_string(), ""));
        let subscription = cx.subscribe(&toast, |this, toast, e: &OpenChanged, cx| {
            if !e.0 {
                this.toasts.retain(|(t, _)| t != &toast);
                cx.notify();
            }
        });
        self.toasts.push((toast, subscription));
        // Keep a short stack.
        if self.toasts.len() > 3 {
            drop(self.toasts.remove(0));
        }
        cx.notify();
    }

    pub fn render_toasts(&self) -> impl IntoElement + use<> {
        div()
            .absolute()
            .right(px(16.0))
            .bottom(px(16.0))
            .w(px(360.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(self.toasts.iter().map(|(toast, _)| toast.clone()))
    }

    // ---------------------------------------------------------------- backups

    pub fn set_backup_schedule(&mut self, schedule: BackupSchedule, cx: &mut Context<Self>) {
        self.backup_schedule = schedule;
        let result = self.db.as_ref().map(|store| lock(store).set_meta("backup_schedule", schedule.id()));
        if let Some(Err(e)) = result {
            self.show_notice(format!("Couldn't save the backup setting: {e}"), cx);
        }
        cx.notify();
    }

    /// Back up now, in the background.
    pub fn back_up_now(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        if let Err(e) = self.flush_blocking() {
            self.show_notice(format!("Couldn't back up: unsaved changes couldn't be written ({e})"), cx);
            return;
        }
        let catalog = self.catalog_path.clone();
        let job = cx.background_executor().spawn(async move { make_backup(&lock(&store), &catalog, None) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(path) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.show_notice(format!("Backed up to {name}"), cx);
                    }
                    Err(e) => this.show_notice(e, cx),
                }
                this.refresh_catalog_panel(cx);
            })
            .ok();
        })
        .detach();
    }

    /// At quit: write everything, then back up if the schedule says one is due.
    pub fn quit_tasks(&mut self) {
        if std::mem::replace(&mut self.quit_done, true) {
            return;
        }
        self.save_ui_state();
        let _ = self.flush_blocking();
        // A catalog that isn't a file has nothing to back up to.
        if !host::CATALOG_FILES {
            return;
        }
        let Some(store) = self.db.clone() else { return };
        let db = lock(&store);
        let last = db.meta("last_backup_at").and_then(|v| v.parse().ok());
        if self.backup_schedule.due(last, now_secs()) {
            let _ = make_backup(&db, &self.catalog_path, None);
        }
    }

    /// Replace the catalog with a backup. The current catalog is backed up first, so a restore
    /// can itself be undone.
    pub fn restore_backup(&mut self, backup: PathBuf, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        let _ = self.flush_blocking();
        let catalog_path = self.catalog_path.clone();
        let restored = {
            let mut db = lock(&store);
            make_backup(&db, &catalog_path, Some("before restore"))
                .and_then(|_| db.restore_from(&backup))
                .and_then(|_| db.load())
        };
        match restored {
            Ok(Some(catalog)) => {
                let label = backup.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.replace_catalog(store, catalog, catalog_path, cx);
                self.show_notice(format!("Restored {label}"), cx);
            }
            Ok(None) => self.show_notice("That backup doesn't contain a catalog.", cx),
            Err(e) => self.show_notice(e, cx),
        }
        self.refresh_catalog_panel(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_decide_when_a_backup_is_due() {
        let day = 86_400;
        assert!(!BackupSchedule::Never.due(None, 10 * day));
        assert!(BackupSchedule::OnQuit.due(Some(10 * day), 10 * day));
        assert!(BackupSchedule::Daily.due(None, 10 * day));
        assert!(!BackupSchedule::Daily.due(Some(10 * day - 3600), 10 * day));
        assert!(BackupSchedule::Weekly.due(Some(2 * day), 10 * day));
        assert!(!BackupSchedule::Weekly.due(Some(5 * day), 10 * day));
        assert_eq!(BackupSchedule::from_id("daily"), BackupSchedule::Daily);
        assert_eq!(BackupSchedule::from_id("nonsense"), BackupSchedule::Weekly);
    }

    #[test]
    fn backups_are_listed_newest_first_and_pruned() {
        let dir = std::env::temp_dir().join(format!("laika-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let catalog = dir.join("Trips.laika");
        let (db, _) = Db::create(&catalog, "Trips").unwrap();
        let other = backup_dir(&catalog).join(format!("Other 2026-01-01 000000.{BACKUP_EXTENSION}"));
        std::fs::create_dir_all(backup_dir(&catalog)).unwrap();
        std::fs::write(&other, b"not ours").unwrap();
        for i in 0..KEEP_BACKUPS + 2 {
            let path = backup_dir(&catalog).join(format!("Trips 2026-01-01 0000{i:02}.{BACKUP_EXTENSION}"));
            db.backup_to(&path).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + i as u64);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        let legacy = backup_dir(&catalog).join(format!("Trips 2026-01-01 000100.{LEGACY_BACKUP_EXTENSION}"));
        db.backup_to(&legacy).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000);
        std::fs::File::options().write(true).open(&legacy).unwrap().set_modified(time).unwrap();
        let made = make_backup(&db, &catalog, None).unwrap();
        let backups = list_backups(&catalog);
        assert_eq!(backups.len(), KEEP_BACKUPS);
        assert_eq!(backups[0].path, made, "newest first");
        assert_eq!(backups[1].path, legacy, "backups from before the rename are still listed");
        assert!(backups.iter().all(|b| b.path != other), "another catalog's backups are left alone");
        assert!(other.exists());
        assert!(db.meta("last_backup_at").is_some());
    }
}
