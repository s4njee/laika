//! Culling: the pick/reject flag, colour labels, Caps Lock auto-advance, and Delete Rejected
//! Photos.
//!
//! Lightroom's flag, rating and label commands share the configured auto-advance behavior.
//! Delete Rejected Photos operates on the current source. Moving originals to the Trash is
//! available only from its confirmation dialog.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_pre::{AppContext, Context, IntoElement, Render, WeakEntity, Window, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::dialog::{Dialog, OpenChanged};

use crate::app::{Laika, LibraryView};
use crate::settings::{AUTO_ADVANCE, DELETE_CONFIRMATION, DELETE_THRESHOLD, RATE_FLAG_STACK};
use crate::catalog::{Flag, Origin, PhotoId};
use crate::host;
use crate::metadata;
use crate::ui::{self, palette, theme};

/// What Delete Rejected Photos would remove.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rejected {
    pub ids: Vec<PhotoId>,
    /// Files Laika may move to the Trash (with their XMP sidecars).
    pub files: Vec<(PhotoId, PathBuf)>,
    /// Apple Photos originals: only ever removed from the catalog.
    pub apple_photos: usize,
    /// Photos whose file stays because a version of it (the master or a virtual copy) stays.
    pub shared: usize,
}

/// What removing `ids` would do to files: a file can go to the Trash only when every photo
/// over it (the master and its virtual copies) is being removed.
pub fn removal(catalog: &crate::catalog::Catalog, ids: Vec<PhotoId>) -> Rejected {
    let going: HashSet<PhotoId> = ids.iter().copied().collect();
    let mut rejected = Rejected { ids, ..Default::default() };
    let mut listed: HashSet<PhotoId> = HashSet::new();
    for &id in &rejected.ids {
        let photo = catalog.photo(id);
        match &photo.origin {
            Origin::File { path } => {
                if !catalog.versions_of(id).iter().all(|v| going.contains(v)) {
                    rejected.shared += 1;
                } else if listed.insert(photo.master_id()) {
                    rejected.files.push((id, path.clone()));
                }
            }
            Origin::ApplePhotos { .. } => rejected.apple_photos += 1,
            Origin::Sample(_) => {}
        }
    }
    rejected
}

/// The confirmation's wording, so it can be tested: it names how many photos go and what happens
/// to their files.
pub fn confirmation(rejected: &Rejected) -> String {
    let n = rejected.ids.len();
    let photos = if n == 1 { "1 rejected photo".to_string() } else { format!("{n} rejected photos") };
    let mut text = format!("Remove {photos} from the catalog?");
    match rejected.files.len() {
        0 => {}
        1 => text.push_str(" Move to Trash also puts its file, and its XMP sidecar, in the Trash."),
        f if f == n => text.push_str(" Move to Trash also puts their files, and any XMP sidecars, in the Trash."),
        f => text.push_str(&format!(" Move to Trash also puts {f} files, and any XMP sidecars, in the Trash.")),
    }
    if !rejected.files.is_empty() {
        text.push_str(" Laika can't undo Move to Trash.");
    }
    match rejected.apple_photos {
        0 => {}
        1 => text.push_str(" 1 is an Apple Photos original, which stays in your Photos library either way."),
        a => text.push_str(&format!(" {a} are Apple Photos originals, which stay in your Photos library either way.")),
    }
    match rejected.shared {
        0 => {}
        1 => text.push_str(" 1 shares its file with a version that stays, so that file is kept."),
        s => text.push_str(&format!(" {s} share their files with versions that stay, so those files are kept.")),
    }
    text
}

/// Move a file to the Trash, where Finder's Put Back can restore it.
#[cfg(target_os = "macos")]
fn trash(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| e.localizedDescription().to_string())
}

#[cfg(target_os = "linux")]
fn trash(path: &Path) -> Result<(), String> {
    // GIO implements FreeDesktop Trash, including trash directories on removable volumes.
    let outcome = std::process::Command::new("gio").args(["trash", "--"]).arg(path).output()
        .map_err(|e| format!("Couldn't start the desktop Trash service. {e}"))?;
    if outcome.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&outcome.stderr);
    Err(if error.trim().is_empty() { format!("The Trash service returned {}", outcome.status) } else { error.trim().to_string() })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn trash(_: &Path) -> Result<(), String> {
    Err("Move to Trash is unavailable on this platform".into())
}

/// Trash a photo's file and its sidecar. Separate a sidecar failure from a failed original.
fn trash_photo(path: &Path) -> Result<Option<String>, String> {
    if path.exists() {
        trash(path)?;
    }
    let sidecar = metadata::sidecar_path(path);
    if sidecar.exists() {
        if let Err(error) = trash(&sidecar) {
            let name = sidecar.file_name().unwrap_or(sidecar.as_os_str()).to_string_lossy();
            return Ok(Some(format!("The sidecar “{name}” stayed in its folder ({error})")));
        }
    }
    Ok(None)
}

/// The confirmation dialog's content.
pub struct RejectPanel {
    app: WeakEntity<Laika>,
    rejected: Rejected,
}

impl Render for RejectPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let p = palette(cx);
        let can_trash = host::FILES && !self.rejected.files.is_empty();
        let act = |to_trash: bool| {
            cx.listener(move |panel: &mut Self, _, window, cx| {
                let rejected = panel.rejected.clone();
                panel.app.update(cx, |app, cx| {
                    app.remove_rejected(rejected, to_trash, cx);
                    if app.reject_dialog.is_none() {
                        window.focus(&app.focus, cx);
                    }
                }).ok();
            })
        };
        div()
            .w(px(440.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.large))
            .text_color(p.text)
            .child(confirmation(&self.rejected))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("reject-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.app.update(cx, |app, cx| {
                                    app.close_reject_dialog(cx);
                                    window.focus(&app.focus, cx);
                                }).ok();
                            })),
                    )
                    .when(can_trash, |e| {
                        e.child(
                            Button::new("Move to Trash")
                                .id(ui::id("reject-trash"))
                                .variant(ButtonVariant::Destructive)
                                .size(ButtonSize::Small)
                                .on_click(act(true)),
                        )
                    })
                    .child(
                        Button::new("Remove from catalog")
                            .id(ui::id("reject-remove"))
                            .variant(ButtonVariant::Default)
                            .size(ButtonSize::Small)
                            .on_click(act(false)),
                    ),
            )
    }
}

impl Laika {
    /// The five label colours as clickable swatches; the active photo's label is ringed.
    pub fn render_label_swatches(&mut self, cx: &mut Context<Self>) -> gpui_pre::Div {
        let p = palette(cx);
        let t = theme(cx);
        let current = self.catalog.label_index(&self.photo().label);
        let names = self.catalog.label_names.clone();
        use crate::shortcuts::Command;
        let commands = [Command::LabelRed, Command::LabelYellow, Command::LabelGreen, Command::LabelBlue, Command::LabelPurple];
        div().flex().items_center().gap(px(t.spacing.small)).children(names.into_iter().enumerate().map(|(index, name)| {
            let key = commands[index].label(cx);
            let tip = if key.is_empty() { "Click to assign or clear".into() } else { key };
            mkit::tooltip::Tooltip::new(
                if self.module == crate::app::Module::Develop && crate::develop_help::SUPPORTED {
                    crate::develop_help::text(&format!("{name} label"), "Assign or clear this color label.", tip)
                } else { format!("{name}  {tip}") },
                div()
                    .id(("label-swatch", index))
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if current == Some(index) { p.text } else { gpui_pre::transparent_black().into() })
                    .child(ui::label_dot(index, 10.0))
                    .on_click(cx.listener(move |this, _, window, cx| this.cull(window, cx, |app, cx| app.set_label(index, cx)))),
            )
            .id(ui::id(&format!("label-swatch-{index}-tip")))
        }))
    }

    /// Rename one of the five label colours for this catalog.
    pub fn rename_label(&mut self, index: usize, name: &str, cx: &mut Context<Self>) {
        let mut names = self.catalog.label_names.clone();
        let name = name.trim();
        if name.is_empty() || names[index] == name
            || names.iter().enumerate().any(|(slot, value)| slot != index && value.eq_ignore_ascii_case(name))
        {
            return;
        }
        names[index] = name.to_owned();
        self.change_catalog_preferences_grouped(Some(crate::undo::Group::LabelName(index)), cx, |prefs| {
            prefs.set(&crate::settings::LABEL_NAMES, names)
        });
    }

    /// Set the flag of every targeted photo.
    pub fn set_flag(&mut self, flag: Flag, cx: &mut Context<Self>) {
        let ids = self.rating_and_flag_targets();
        let count = self.mark_photos(&ids, "flag", None, cx, |photo| photo.flag = flag);
        let what = match flag {
            Flag::Picked => "Picked",
            Flag::Rejected => "Rejected",
            Flag::Unflagged => "Unflagged",
        };
        self.notice_batch(count, |n| format!("{what} {n} photos"), cx);
        // The Picked and Rejected filters may no longer show these photos.
        self.gallery = None;
        self.timeline = None;
    }

    /// Give every targeted photo the label at `index` (0 red … 4 purple), or clear it when the
    /// active photo already has it.
    pub fn set_label(&mut self, index: usize, cx: &mut Context<Self>) {
        let name = self.catalog.label_names[index].clone();
        let label = if self.photo().label.eq_ignore_ascii_case(&name) { String::new() } else { name.clone() };
        let count = self.mark_all("color label", cx, |photo| photo.label = label.clone());
        self.notice_batch(
            count,
            |n| if label.is_empty() { format!("Removed the {name} label from {n} photos") } else { format!("Labelled {n} photos {name}") },
            cx,
        );
    }

    /// Flags and ratings can apply to a whole stack even when only the cover is visible.
    pub(crate) fn rating_and_flag_targets(&self) -> Vec<PhotoId> {
        let targets = self.targets();
        if !self.catalog_setting(&RATE_FLAG_STACK) || self.catalog.stacks.is_empty() {
            return targets;
        }
        let mut seen = HashSet::new();
        targets.iter().flat_map(|id| {
            self.catalog.stacks.containing(*id).map_or(std::slice::from_ref(id), |stack| stack.members.as_slice())
        }).copied().filter(|id| seen.insert(*id)).collect()
    }

    /// Keep the next photo from the order before the cull, since a flag, rating, or label
    /// can change sorting or remove the current photo from a filter.
    pub(crate) fn cull(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let advance = self.prefs.value(&AUTO_ADVANCE).enabled(window.capslock().on) && self.targets().len() == 1;
        let review_navigation = self.module == crate::app::Module::Library && self.review.preview.is_none()
            && matches!(self.library_view, LibraryView::Compare | LibraryView::Survey);
        let before = (advance && !review_navigation).then(|| (self.selected, self.navigation_order()));
        action(self, cx);
        if let Some((active, order)) = before {
            let remaining = self.navigation_order();
            if let Some(next) = next_after_culling(active, &order, &remaining) {
                self.select(next, cx);
            }
        } else if advance {
            self.step_selection(1, cx);
        }
    }

    pub(crate) fn rejected_ids_in_source(&self) -> impl Iterator<Item = PhotoId> + '_ {
        let in_source = self.catalog.matcher(&self.source);
        self.catalog.photos().iter().filter(move |p| p.rejected() && in_source(p)).map(|p| p.id)
    }

    /// The rejected photos in the current source (whatever the filter or search shows).
    pub fn rejected_in_source(&self) -> Rejected {
        removal(&self.catalog, self.rejected_ids_in_source().collect())
    }

    /// Remove rejected photos from the current source under the chosen confirmation policy.
    pub fn delete_rejected(&mut self, cx: &mut Context<Self>) {
        if self.reject_dialog.is_some() {
            return;
        }
        let rejected = self.rejected_in_source();
        if rejected.ids.is_empty() {
            let place = self.source_title(&self.source);
            self.show_notice(format!("No rejected photos in {place}"), cx);
            return;
        }
        if !self.prefs.value(&DELETE_CONFIRMATION).requires_confirmation(rejected.ids.len(), self.prefs.value(&DELETE_THRESHOLD)) {
            self.remove_rejected(rejected, false, cx);
            return;
        }
        let app = cx.entity().downgrade();
        let panel = cx.new(|_| RejectPanel { app, rejected });
        let focus = self.focus.clone();
        let dialog =
            cx.new(|_| Dialog::with_content("Delete rejected photos", move || panel.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.reject_dialog = None;
                cx.notify();
            }
        });
        self.reject_dialog = Some((dialog, subscription));
        cx.notify();
    }

    pub fn close_reject_dialog(&mut self, cx: &mut Context<Self>) {
        self.reject_dialog = None;
        cx.notify();
    }

    /// Carry out the confirmation's choice. Files go to the Trash first, in the background; a
    /// photo whose file couldn't be trashed stays in the catalog.
    pub fn remove_rejected(&mut self, rejected: Rejected, to_trash: bool, cx: &mut Context<Self>) {
        if to_trash && rejected.ids.iter().any(|id| self.xmp_writing.contains(id) || self.undo_log.trash_pending.contains(id)) {
            self.show_notice("Wait for the current file operation before moving these photos to Trash.", cx);
            return;
        }
        self.close_reject_dialog(cx);
        if !to_trash {
            self.finish_remove(rejected.ids, 0, Vec::new(), cx);
            return;
        }
        self.undo_log.trash_pending.extend(rejected.ids.iter().copied());
        let generation = self.generation;
        let files = rejected.files.clone();
        let task = cx.background_executor().spawn(async move {
            files.into_iter().map(|(_, path)| {
                let result = trash_photo(&path);
                (path, result)
            }).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let mut failed = Vec::new();
                let mut trashed = HashSet::new();
                let mut sidecars = Vec::new();
                for (path, result) in results {
                    match result {
                        Ok(note) => {
                            trashed.insert(path);
                            sidecars.extend(note);
                        }
                        Err(error) => failed.push((path, error)),
                    }
                }
                for id in &rejected.ids {
                    this.undo_log.trash_pending.remove(id);
                }
                let ids = rejected.ids.into_iter().filter(|&id| {
                    this.catalog.contains(id) && !matches!(&this.catalog.photo(id).origin,
                        Origin::File { path } if failed.iter().any(|(kept, _)| kept == path))
                }).collect();
                this.finish_remove_inner(ids, trashed.len(), failed, Some(trashed), cx);
                if let Some(note) = sidecars.first() {
                    this.show_notice(note.clone(), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn finish_remove(
        &mut self,
        ids: Vec<PhotoId>,
        trashed: usize,
        failed: Vec<(PathBuf, String)>,
        cx: &mut Context<Self>,
    ) {
        self.finish_remove_inner(ids, trashed, failed, None, cx);
    }

    pub(crate) fn queue_removed_rows(&mut self, gone: &HashSet<PhotoId>, cx: &mut Context<Self>) {
        for &id in gone {
            self.deleted.insert(id);
            self.dirty.remove(&id);
            self.thumb_seen.remove(&id);
            self.forget_thumb(id, cx);
        }
        self.gallery = None;
        self.timeline = None;
        if self.previous_selection.is_some_and(|id| gone.contains(&id)) {
            self.previous_selection = None;
        }
    }

    fn finish_remove_inner(
        &mut self, ids: Vec<PhotoId>, trashed: usize, failed: Vec<(PathBuf, String)>,
        permanently_trashed: Option<HashSet<PathBuf>>, cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = ids.into_iter().filter(|id| self.catalog.contains(*id)
            && !self.undo_log.trash_pending.contains(id)).collect();
        let gone: HashSet<_> = ids.iter().copied().collect();
        let before = if let Some(paths) = permanently_trashed {
            self.undo_log.forget_trashed(&gone, &paths);
            None
        } else {
            self.capture_removal(&gone)
        };
        let origins: Vec<_> = ids.iter().map(|id| self.catalog.photo(*id).origin.clone()).collect();
        // A virtual copy left without its master becomes the master.
        let promoted = self.catalog.remove_photos(&gone);
        self.leave_out_of_library(&origins);
        // Where a photo's smart preview is all there is of it, it goes with the last photo
        // made from it: there is no original it could be wanted for again.
        if !crate::host::FILES
            && let Some(proxies) = crate::smart_preview::Proxies::current()
        {
            let kept: HashSet<String> = self.catalog.photos().iter().filter_map(|photo| crate::smart_preview::key(&photo.origin)).collect();
            for origin in origins.iter().filter(|origin| crate::smart_preview::key(origin).is_some_and(|key| !kept.contains(&key))) {
                proxies.discard(origin);
            }
        }
        self.dirty.extend(promoted);
        self.queue_removed_rows(&gone, cx);
        self.record_removal(before);
        // Collections lost members.
        self.catalog_dirty = true;
        self.save_now(cx);
        // Land on a photo that's still there.
        let visible = self.visible_photos();
        let next = visible.first().copied().or_else(|| self.catalog.photos().first().map(|p| p.id));
        match next {
            Some(_) if self.catalog.contains(self.selected) && visible.contains(&self.selected) => {
                let mut active = self.selected;
                self.selection.retain_visible(&mut active, &visible);
            }
            Some(id) => self.select(id, cx),
            None => {}
        }
        let n = ids.len();
        let photos = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
        let mut text = if trashed > 0 {
            format!("Removed {photos} and moved {trashed} file{} to the Trash", if trashed == 1 { "" } else { "s" })
        } else {
            format!("Removed {photos} from the catalog")
        };
        if let Some((path, error)) = failed.first() {
            let name = path.file_name().map_or_else(|| path.display().to_string(), |f| f.to_string_lossy().into_owned());
            text.push_str(&format!(". {} couldn't be trashed and stayed ({name}: {error})", failed.len()));
        }
        self.show_notice(text, cx);
        cx.notify();
    }
}

fn next_after_culling(active: PhotoId, before: &[PhotoId], remaining: &[PhotoId]) -> Option<PhotoId> {
    let Some(index) = before.iter().position(|&id| id == active) else {
        return remaining.first().copied().filter(|&id| id != active);
    };
    if let Some(&next) = before.get(index + 1) && remaining.contains(&next) {
        return Some(next);
    }
    let still_visible: HashSet<_> = remaining.iter().copied().collect();
    if let Some(next) = before[index + 1..].iter().copied().find(|id| still_visible.contains(id)) {
        return Some(next);
    }
    if still_visible.contains(&active) {
        return None;
    }
    before[..index].iter().rev().copied().find(|id| still_visible.contains(id))
        .or_else(|| remaining.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_culling_advances_from_the_old_position_after_a_filter_or_sort_change() {
        assert_eq!(next_after_culling(2, &[1, 2, 3, 4], &[1, 3, 4]), Some(3));
        assert_eq!(next_after_culling(2, &[1, 2, 3, 4], &[2, 4, 3, 1]), Some(3));
        assert_eq!(next_after_culling(2, &[1, 2, 3, 4], &[1, 4]), Some(4));
        assert_eq!(next_after_culling(4, &[1, 2, 3, 4], &[1, 3]), Some(3));
        assert_eq!(next_after_culling(4, &[1, 2, 3, 4], &[1, 3, 4]), None);
    }

    #[test]
    fn the_confirmation_names_how_many_and_what_happens_to_files() {
        let rejected = Rejected {
            ids: (0..12).collect(),
            files: (0..10).map(|i| (i, PathBuf::from(format!("/p/{i}.nef")))).collect(),
            apple_photos: 2,
            shared: 0,
        };
        let text = confirmation(&rejected);
        assert!(text.starts_with("Remove 12 rejected photos from the catalog?"), "{text}");
        assert!(text.contains("puts 10 files") && text.contains("2 are Apple Photos originals"), "{text}");
        let one = Rejected { ids: vec![3], ..Default::default() };
        assert_eq!(confirmation(&one), "Remove 1 rejected photo from the catalog?");
        assert!(text.contains("can't undo Move to Trash"));
    }

    /// The backlog's check for virtual copies: deleting a copy never touches the original
    /// file. A file is only offered to the Trash when every version over it is going.
    #[test]
    fn a_file_is_trashed_only_when_all_its_versions_go() {
        let mut catalog = crate::catalog::Catalog::sample();
        for id in [0, 1, 2] {
            catalog.photo_mut(id).origin = Origin::File { path: PathBuf::from(format!("/p/{id}.nef")) };
        }
        let copy0 = catalog.virtual_copy(0);
        let copy1 = catalog.virtual_copy(1);
        let copy1b = catalog.virtual_copy(1);
        // A copy alone: nothing to trash.
        let plan = removal(&catalog, vec![copy0]);
        assert_eq!((plan.files.len(), plan.shared), (0, 1));
        assert!(confirmation(&plan).contains("shares its file with a version that stays"));
        // A master whose copy stays: the file stays too.
        let plan = removal(&catalog, vec![0]);
        assert_eq!((plan.files.len(), plan.shared), (0, 1));
        // The master and all its copies: the file goes, once.
        let plan = removal(&catalog, vec![copy1, 1, copy1b, 2]);
        assert_eq!(plan.shared, 0);
        assert_eq!(plan.files.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(), [PathBuf::from("/p/1.nef"), PathBuf::from("/p/2.nef")]);
        // Not all the copies: the file stays.
        let plan = removal(&catalog, vec![1, copy1]);
        assert_eq!((plan.files.len(), plan.shared), (0, 2));
    }

    /// A photo's file and its sidecar both go to the Trash; a missing file is not an error.
    #[test]
    #[ignore]
    fn trashes_a_file_with_its_sidecar() {
        let dir = std::env::temp_dir().join(format!("laika-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, sidecar) = (dir.join("laika-test.nef"), dir.join("laika-test.xmp"));
        std::fs::write(&raw, b"raw").unwrap();
        std::fs::write(&sidecar, b"xmp").unwrap();
        trash_photo(&raw).unwrap();
        assert!(!raw.exists() && !sidecar.exists());
        trash_photo(&raw).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}
