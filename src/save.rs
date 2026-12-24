//! Saving: the background write queue, the save indicator and failure banner, notices shown as
//! toasts, and catalog backups (on a schedule, on demand, and restore).
//!
//! Writes run one at a time on a background thread, each a snapshot of what changed. Edits made
//! while a write runs go into the next one, so an older snapshot can never land after a newer
//! one. A failed write puts everything it carried back into the dirty set: edits stay in memory
//! and are retried until a write succeeds.

use crate::settings::{BACKUPS_TO_KEEP, BACKUP_FOLDER, BACKUP_SCHEDULE};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_pre::{AppContext, Context, Entity, IntoElement, SharedString, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::inline_alert::{ActionInvoked, InlineAlert, Severity};
use mkit::toast::{OpenChanged, Toast};
use mkit::tooltip::Tooltip;

use crate::app::Laika;
use crate::assets::Icon;
use crate::db::{CatalogMeta, Db, WriteBatch};
use crate::host;
use crate::ui::{self, icon, layout, palette, theme};

type NoticeHandler = Rc<dyn Fn(&mut Laika, &mut Context<Laika>)>;

pub(crate) struct Notice {
    toast: Entity<Toast>,
    action: Option<(&'static str, NoticeHandler)>,
    _dismissed: Subscription,
}

/// The open catalog's database, shared with background writes.
pub type Store = Arc<Mutex<Db>>;

pub fn lock(store: &Store) -> MutexGuard<'_, Db> {
    store.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A queued write that either its worker or a foreground flush may finish. Both use the same
/// receipt, so a worker that starts late cannot reapply an old snapshot after the flush.
pub(crate) struct PendingWrite {
    pub(crate) batch: WriteBatch,
    result: Mutex<Option<Result<(), String>>>,
}

impl PendingWrite {
    fn new(batch: WriteBatch) -> Self {
        Self { batch, result: Mutex::new(None) }
    }

    fn complete(&self, store: &Store) -> Result<(), String> {
        let mut result = self.result.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        result.get_or_insert_with(|| lock(store).write(&self.batch)).clone()
    }
}

/// After a failed write, try again this often.
const RETRY_AFTER: Duration = Duration::from_secs(10);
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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub details: crate::backup::Details,
}

pub fn backup_dir(catalog: &Path) -> PathBuf {
    catalog.parent().map_or_else(|| PathBuf::from("Backups"), |dir| dir.join("Backups"))
}

/// A custom parent has a separate directory for each catalog, even when names match.
pub(crate) fn backup_location(catalog: &Path, selected: Option<&Path>) -> PathBuf {
    let Some(parent) = selected else { return backup_dir(catalog) };
    use sha2::{Digest, Sha256};
    let catalog = std::path::absolute(catalog).unwrap_or_else(|_| catalog.to_owned());
    let hash = format!("{:x}", Sha256::digest(catalog.as_os_str().as_encoded_bytes()));
    parent.join(format!("{}-{}", stem(&catalog), &hash[..16]))
}

fn stem(catalog: &Path) -> String {
    catalog.file_stem().map_or_else(|| "Catalog".into(), |s| s.to_string_lossy().into_owned())
}

/// The catalog's backups, newest first.
pub(crate) fn list_backups(catalog: &Path, dir: &Path) -> Vec<Backup> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut backups: Vec<(SystemTime, Backup)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let label = backup_label(catalog, name)?.to_owned();
            let meta = entry.metadata().ok()?;
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            meta.is_file().then(|| (modified, Backup {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                details: crate::backup::Details::read(&path, modified),
                path, label, size: meta.len(),
            }))
        })
        .collect();
    backups.sort_by(|a, b| b.0.cmp(&a.0));
    backups.into_iter().map(|(_, b)| b).collect()
}

fn backup_label<'a>(catalog: &Path, name: &'a str) -> Option<&'a str> {
    let (name, extension) = name.rsplit_once('.')?;
    if extension != BACKUP_EXTENSION && extension != LEGACY_BACKUP_EXTENSION {
        return None;
    }
    let label = name.strip_prefix(&format!("{} ", stem(catalog)))?;
    // Backup names begin with a timestamp. A longer catalog name may share the prefix.
    chrono::NaiveDateTime::parse_from_str(label.get(..17)?, "%Y-%m-%d %H%M%S").ok()?;
    Some(label)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn is_catalog_backup(catalog: &Path, name: &str) -> bool {
    backup_label(catalog, name).is_some()
}

pub(crate) fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `<stem> 2026-10-01 153012[ <note>].laika-backup`
pub(crate) fn backup_path(catalog: &Path, dir: &Path, note: Option<&str>) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M%S%.3f");
    let note = note.map_or(String::new(), |n| format!(" {n}"));
    let base = format!("{} {stamp}{note}", stem(catalog));
    let mut path = dir.join(format!("{base}.{BACKUP_EXTENSION}"));
    let mut suffix = 2;
    while path.exists() {
        path = dir.join(format!("{base} ({suffix}).{BACKUP_EXTENSION}"));
        suffix += 1;
    }
    path
}

/// Back the catalog up and keep only the newest backups. Runs with the database locked.
#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
fn make_backup(db: &Db, catalog: &Path, dir: &Path, note: Option<&str>) -> Result<PathBuf, String> {
    let target = backup_path(catalog, dir, note);
    db.backup_to(&target)?;
    db.set_meta("last_backup_at", &now_secs().to_string())?;
    Ok(target)
}

#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
fn prune_backups(catalog: &Path, dir: &Path, newest: &Path, keep: usize, limit: u64) {
    let mut retained = 1;
    let mut bytes = std::fs::metadata(newest).map_or(0, |meta| meta.len());
    for backup in list_backups(catalog, dir).into_iter().filter(|backup| backup.path != newest) {
        let next = bytes.saturating_add(backup.size);
        if retained < keep && (limit == 0 || next <= limit) {
            retained += 1;
            bytes = next;
        } else {
            let _ = std::fs::remove_file(backup.path);
        }
    }
}

impl Laika {
    pub fn has_unsaved(&self) -> bool {
        !self.dirty.is_empty() || !self.deleted.is_empty() || self.catalog_dirty || self.pending_ui.is_some()
    }

    pub fn save_status(&self) -> SaveStatus {
        match (&self.db, &self.save_error) {
            (None, error) => SaveStatus::Unavailable(error.clone().unwrap_or_else(|| "The catalog isn't open.".into())),
            (Some(_), Some(error)) => SaveStatus::Failed(error.clone()),
            _ if self.pending_write.is_some() => SaveStatus::Saving,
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
        let deleted = self.deleted.drain().filter(|id| !self.catalog.contains(*id)).collect();
        WriteBatch { photos, deleted, meta, ui: self.pending_ui.take() }
    }

    /// Put a batch that didn't land back into the dirty set, without overwriting anything newer.
    fn restore_batch(&mut self, batch: &WriteBatch) {
        self.dirty.extend(batch.photos.iter().map(|p| p.id).filter(|id| self.catalog.contains(*id)));
        self.deleted.extend(batch.deleted.iter().copied().filter(|id| !self.catalog.contains(*id)));
        self.catalog_dirty |= batch.meta.is_some();
        if self.pending_ui.is_none() {
            self.pending_ui = batch.ui.clone();
        }
    }

    /// Write whatever has changed in the background. If a write is already running, the
    /// changes go into the next one, which starts as soon as it finishes.
    pub fn save_now(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        if self.pending_write.is_some() {
            return;
        }
        let batch = self.take_batch();
        if batch.is_empty() {
            return;
        }
        let write = Arc::new(PendingWrite::new(batch));
        self.pending_write = Some(write.clone());
        let generation = self.generation;
        let job = cx.background_executor().spawn({
            let write = write.clone();
            async move { write.complete(&store) }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| this.finish_write(generation, write, result, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_write(&mut self, generation: u64, write: Arc<PendingWrite>, result: Result<(), String>, cx: &mut Context<Self>) {
        if generation != self.generation || !self.pending_write.as_ref().is_some_and(|pending| Arc::ptr_eq(pending, &write)) {
            return; // A foreground flush already handled this write, or its catalog was closed.
        }
        self.pending_write = None;
        let batch = &write.batch;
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
                log::error!("Background catalog write failed: {error}");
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
        if let Some(write) = self.pending_write.take() {
            match write.complete(&store) {
                Ok(()) => self.note_flushed(&write.batch),
                // Rebuild from current state, including photos this job was carrying. If the
                // database is still unavailable, the retry puts everything back in the queue.
                Err(_) => self.restore_batch(&write.batch),
            }
        }
        let batch = self.take_batch();
        if batch.is_empty() {
            return Ok(());
        }
        let result = lock(&store).write(&batch);
        match &result {
            Ok(()) => self.note_flushed(&batch),
            Err(error) => {
                log::error!("Final catalog flush failed: {error}");
                self.save_error = Some(error.clone());
                self.restore_batch(&batch);
            }
        }
        result
    }

    fn note_flushed(&mut self, batch: &WriteBatch) {
        self.save_error = None;
        self.retry_task = None;
        self.last_saved = Some(chrono::Local::now());
        if let Some(ui) = &batch.ui {
            self.saved_ui = Some(ui.clone());
        }
    }

    /// Keep the failure banner in step with the save state.
    pub fn sync_failure_alert(&mut self, cx: &mut Context<Self>) {
        if self.safe_mode && self.db.is_none() {
            self.failure_alert = None;
            return;
        }
        let (title, message, action) = match self.save_status() {
            SaveStatus::Failed(reason) => (
                "Changes aren't being saved",
                format!("{reason} Your edits are kept and saved as soon as the catalog can be written. Retrying every 10 seconds."),
                "Retry now",
            ),
            SaveStatus::Unavailable(reason) => (
                "This catalog couldn't be opened",
                reason,
                "Open Catalogs…",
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
            SaveStatus::Unavailable(_) if self.safe_mode => ("No catalog open", "Choose a catalog when you’re ready.".into(), false),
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
        self.push_notice(text.into(), None, cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn show_notice_with_action(
        &mut self,
        text: impl Into<SharedString>,
        label: &'static str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.push_notice(text.into(), Some((label, Rc::new(action))), cx);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn show_settings_notice(
        &mut self,
        text: impl Into<SharedString>,
        setting: &'static crate::settings::Definition,
        cx: &mut Context<Self>,
    ) {
        self.show_notice_with_action(text, "Open Setting", move |app, cx| {
            if app.catalog.settings.uses_override(setting) {
                app.open_catalog_setting_at(setting, cx);
            } else {
                app.open_settings_at(setting.id, cx);
            }
        }, cx);
    }

    fn push_notice(
        &mut self,
        text: SharedString,
        action: Option<(&'static str, NoticeHandler)>,
        cx: &mut Context<Self>,
    ) {
        let toast = cx.new(|_| Toast::new(text.to_string(), ""));
        let subscription = cx.subscribe(&toast, |this, toast, e: &OpenChanged, cx| {
            if !e.0 {
                this.toasts.retain(|notice| notice.toast != toast);
                cx.notify();
            }
        });
        self.toasts.push(Notice { toast, action, _dismissed: subscription });
        // Keep a short stack.
        if self.toasts.len() > 3 {
            drop(self.toasts.remove(0));
        }
        cx.notify();
    }

    pub fn render_toasts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .absolute()
            .right(px(16.0))
            .bottom(px(16.0))
            .w(px(360.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(self.toasts.iter().map(|notice| {
                let toast = notice.toast.clone();
                let action = notice.action.clone();
                div().relative().flex_none().child(toast.clone()).when_some(action, |row, (label, handler)| {
                    row.child(
                        div().absolute().bottom(px(7.0)).right(px(12.0))
                            .when(label == "Open Setting", |button| button.debug_selector(|| "notice-open-setting".into())).child(
                            Button::new(label)
                                .id(ui::id(&format!("notice-action-{:?}", toast.entity_id())))
                                .size(Size::Small)
                                .variant(Variant::Outline)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.toasts.retain(|notice| notice.toast != toast);
                                    handler(app, cx);
                                    cx.notify();
                                })),
                        ),
                    )
                })
            }))
    }

    // ---------------------------------------------------------------- backups

    pub(crate) fn catalog_backup_location(&self) -> PathBuf {
        backup_location(&self.catalog_path, self.catalog_setting(&BACKUP_FOLDER).as_deref())
    }

    pub(crate) fn catalog_backups(&self) -> Vec<Backup> {
        let dir = self.catalog_backup_location();
        let mut backups = list_backups(&self.catalog_path, &dir);
        let legacy = backup_dir(&self.catalog_path);
        if legacy != dir {
            backups.extend(list_backups(&self.catalog_path, &legacy));
            backups.sort_by(|a, b| b.label.cmp(&a.label));
        }
        backups
    }

    pub fn set_backup_schedule(&mut self, schedule: BackupSchedule, cx: &mut Context<Self>) {
        self.change_catalog_preferences(cx, |prefs| prefs.set(&BACKUP_SCHEDULE, Some(schedule)));
    }

    /// Back up now, in the background.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn back_up_now(&mut self, cx: &mut Context<Self>) {
        self.back_up_verified(cx);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn back_up_now(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.db.clone() else { return };
        if let Err(e) = self.flush_blocking() {
            self.show_notice(format!("Couldn't back up: unsaved changes couldn't be written ({e})"), cx);
            return;
        }
        let catalog = self.catalog_path.clone();
        let (dir, keep) = (self.catalog_backup_location(), self.catalog_setting(&BACKUPS_TO_KEEP));
        let limit = self.catalog_setting(&crate::settings::BACKUP_LIMIT_MB) * 1_048_576;
        let job = cx.background_executor().spawn(async move {
            let db = lock(&store);
            let target = make_backup(&db, &catalog, &dir, None)?;
            prune_backups(&catalog, &dir, &target, keep, limit);
            Ok::<_, String>(target)
        });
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
    pub fn quit_tasks(&mut self) -> Result<(), String> {
        if self.quit_done {
            return Ok(());
        }
        if !self.undo_log.trash_pending.is_empty() {
            return Err("Move to Trash is still running.".into());
        }
        if self.activity.running("Import") || self.activity.running("Import from Apple Photos") {
            return Err("An import is still running. Let it finish or cancel it in Activity before quitting.".into());
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.actions.running {
            return Err("An Action is still running. Let it finish or cancel it in Activity before quitting.".into());
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _gate = crate::storage::Store::Backups.try_gate().ok_or("Catalog backup storage is busy.")?;
        self.save_ui_state();
        self.flush_blocking()?;
        self.quit_done = true;
        // A catalog that isn't a file has nothing to back up to.
        if !host::CATALOG_FILES {
            return Ok(());
        }
        let Some(store) = self.db.clone() else { return Ok(()) };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let skip = std::mem::take(&mut self.backup_watch.skip_quit_backup);
            let at = now_secs();
            if !skip && crate::backup::due(&store, self.backup_schedule, at) {
                let plan = crate::backup::Plan::of(self).resolved();
                let settings = crate::backup::capture_settings(self);
                match crate::backup::perform(&store, &plan, settings, at) {
                    Ok(completed) => {
                        if let Some(message) = completed.retention_notice {
                            log::warn!("{message}");
                        }
                    }
                    Err(error) => {
                        log::warn!("Scheduled catalog backup failed: {error}");
                        self.backup_watch.quit_warning = Some(format!(
                            "Scheduled backup failed. {error} Choose Quit again to close Laika."
                        ));
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
        let db = lock(&store);
        let last = db.meta("last_backup_at").and_then(|v| v.parse().ok());
        if self.backup_schedule.due(last, now_secs()) {
            let dir = self.catalog_backup_location();
            match make_backup(&db, &self.catalog_path, &dir, None) {
                Ok(target) => prune_backups(&self.catalog_path, &dir, &target, self.catalog_setting(&BACKUPS_TO_KEEP),
                    self.catalog_setting(&crate::settings::BACKUP_LIMIT_MB) * 1_048_576),
                Err(error) => log::warn!("Scheduled catalog backup failed: {error}"),
            }
        }
        }
        Ok(())
    }

    pub(crate) fn keep_open_on_save_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.sync_failure_alert(cx);
        self.schedule_retry(cx);
        self.show_notice(format!("Laika stayed open because it couldn't save your edits: {error}"), cx);
        cx.notify();
    }

    /// Replace the catalog with a backup. The current catalog is backed up first, so a restore
    /// can itself be undone.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn restore_backup(&mut self, backup: PathBuf, cx: &mut Context<Self>) {
        if !self.undo_log.trash_pending.is_empty() {
            self.show_notice("Wait for Move to Trash to finish before restoring a catalog.", cx);
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let Some(_gate) = crate::storage::Store::Backups.try_gate() else {
            self.show_notice("Wait for catalog backup storage to finish before restoring.", cx);
            return;
        };
        let Some(store) = self.db.clone() else { return };
        if let Err(error) = self.flush_blocking() {
            self.sync_failure_alert(cx);
            self.schedule_retry(cx);
            self.show_notice(format!("Restore cancelled because Laika couldn't save your current edits: {error}"), cx);
            cx.notify();
            return;
        }
        let catalog_path = self.catalog_path.clone();
        let dir = self.catalog_backup_location();
        let restored = {
            let mut db = lock(&store);
            make_backup(&db, &catalog_path, &dir, Some("before restore")).and_then(|safety| {
                db.restore_from(&backup)?;
                let loaded = db.load()?;
                prune_backups(&catalog_path, &dir, &safety, self.catalog_setting(&BACKUPS_TO_KEEP),
                    self.catalog_setting(&crate::settings::BACKUP_LIMIT_MB) * 1_048_576);
                Ok(loaded)
            })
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
    fn delayed_background_write_cannot_overwrite_a_foreground_flush() {
        let store = Arc::new(Mutex::new(Db::in_memory()));
        let older = PendingWrite::new(WriteBatch { ui: Some(serde_json::json!({ "selected": 1 })), ..Default::default() });
        // The foreground flush finishes the older job it found queued, then writes newer changes.
        older.complete(&store).unwrap();
        lock(&store).write(&WriteBatch { ui: Some(serde_json::json!({ "selected": 2 })), ..Default::default() }).unwrap();
        older.complete(&store).unwrap(); // only now does the worker get CPU time
        assert_eq!(lock(&store).load_ui().unwrap()["selected"], 2);
    }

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
        let keep = BACKUPS_TO_KEEP.default_value();
        let dir = std::env::temp_dir().join(format!("laika-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let catalog = dir.join("Trips.laika");
        let (db, _) = Db::create(&catalog, "Trips").unwrap();
        let backups = backup_dir(&catalog);
        let other = backups.join(format!("Trips West 2026-01-01 000000.{BACKUP_EXTENSION}"));
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(&other, b"not ours").unwrap();
        for i in 0..keep + 2 {
            let path = backups.join(format!("Trips 2026-01-01 0000{i:02}.{BACKUP_EXTENSION}"));
            db.backup_to(&path).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + i as u64);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        let legacy = backups.join(format!("Trips 2026-01-01 000100.{LEGACY_BACKUP_EXTENSION}"));
        db.backup_to(&legacy).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000);
        std::fs::File::options().write(true).open(&legacy).unwrap().set_modified(time).unwrap();
        let made = make_backup(&db, &catalog, &backups, None).unwrap();
        prune_backups(&catalog, &backups, &made, keep, 0);
        let backups = list_backups(&catalog, &backups);
        assert_eq!(backups.len(), keep);
        assert_eq!(backups[0].path, made, "newest first");
        assert_eq!(backups[1].path, legacy, "backups from before the rename are still listed");
        assert!(backups.iter().all(|b| b.path != other), "another catalog's backups are left alone");
        assert!(other.exists());
        assert!(db.meta("last_backup_at").is_some());
    }
}
