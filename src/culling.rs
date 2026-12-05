//! Culling: the pick/reject flag, colour labels, Caps Lock auto-advance, and Delete Rejected
//! Photos.
//!
//! Lightroom's keys: P picks, X rejects, U unflags, 6–9 set the red, yellow, green and blue
//! labels (again to clear), and with Caps Lock on each of those, and a rating, moves to the next
//! photo. ⌘⌫ removes the rejected photos in the current source after a confirmation that offers
//! removing them from the catalog or also moving their files to the Trash.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_pre::{AppContext, Context, IntoElement, Render, WeakEntity, Window, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::dialog::{Dialog, OpenChanged};

use crate::app::Laika;
use crate::catalog::{Flag, Origin, PhotoId};
use crate::host;
use crate::metadata::{self, Store};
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

#[cfg(not(target_os = "macos"))]
fn trash(_: &Path) -> Result<(), String> {
    Err("moving files to the Trash needs macOS".into())
}

/// Trash a photo's file and its sidecar. A file that's already gone counts as done.
fn trash_photo(path: &Path) -> Result<(), String> {
    if path.exists() {
        trash(path)?;
    }
    if let Store::Sidecar(sidecar) = metadata::store_for(path)
        && sidecar.exists()
    {
        trash(&sidecar)?;
    }
    Ok(())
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
            cx.listener(move |panel: &mut Self, _, _, cx| {
                let rejected = panel.rejected.clone();
                panel.app.update(cx, |app, cx| app.remove_rejected(rejected, to_trash, cx)).ok();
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
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.app.update(cx, |app, cx| app.close_reject_dialog(cx)).ok();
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
        div().flex().items_center().gap(px(t.spacing.small)).children(names.into_iter().enumerate().map(|(index, name)| {
            let tip = match index {
                0..=3 => format!("{name}  {}", index + 6),
                _ => name,
            };
            mkit::tooltip::Tooltip::new(
                tip,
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
                    .on_click(cx.listener(move |this, _, _, cx| this.set_label(index, cx))),
            )
            .id(ui::id(&format!("label-swatch-{index}-tip")))
        }))
    }

    /// Rename one of the five label colours for this catalog.
    pub fn rename_label(&mut self, index: usize, name: &str, cx: &mut Context<Self>) {
        let before = self.catalog.label_names[index].clone();
        let changed = self.catalog.rename_label(index, name);
        if self.catalog.label_names[index] == before {
            return;
        }
        self.dirty.extend(changed);
        self.catalog_dirty = true;
        self.save_now(cx);
        cx.notify();
    }

    /// Set the flag of every targeted photo.
    pub fn set_flag(&mut self, flag: Flag, cx: &mut Context<Self>) {
        let count = self.mark_all(cx, |photo| photo.flag = flag);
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
        let count = self.mark_all(cx, |photo| photo.label = label.clone());
        self.notice_batch(
            count,
            |n| if label.is_empty() { format!("Removed the {name} label from {n} photos") } else { format!("Labelled {n} photos {name}") },
            cx,
        );
    }

    /// Caps Lock auto-advance: after flagging, rating or labelling one photo from the keyboard,
    /// move to the next.
    pub fn auto_advance(&mut self, window: &Window, cx: &mut Context<Self>) {
        if window.capslock().on && self.selection.len() < 2 {
            self.step_selection(1, cx);
        }
    }

    /// The rejected photos in the current source (whatever the filter or search shows).
    pub fn rejected_in_source(&self) -> Rejected {
        let in_source = self.catalog.matcher(&self.source);
        let ids = self.catalog.photos().iter().filter(|p| p.rejected() && in_source(p)).map(|p| p.id).collect();
        removal(&self.catalog, ids)
    }

    /// ⌘⌫: ask before removing the rejected photos.
    pub fn delete_rejected(&mut self, cx: &mut Context<Self>) {
        if self.reject_dialog.is_some() {
            return;
        }
        let rejected = self.rejected_in_source();
        if rejected.ids.is_empty() {
            let place = self.catalog.source_name(&self.source);
            self.show_notice(format!("No rejected photos in {place}"), cx);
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
        self.close_reject_dialog(cx);
        if !to_trash {
            self.finish_remove(rejected.ids, 0, Vec::new(), cx);
            return;
        }
        let generation = self.generation;
        let files = rejected.files.clone();
        let task = cx.background_executor().spawn(async move {
            files.into_iter().map(|(id, path)| (id, trash_photo(&path).map_err(|e| (path, e)))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                let mut failed = Vec::new();
                let mut keep = HashSet::new();
                let mut trashed = 0;
                for (id, result) in results {
                    match result {
                        Ok(()) => trashed += 1,
                        Err((path, error)) => {
                            keep.insert(id);
                            failed.push((path, error));
                        }
                    }
                }
                let ids = rejected.ids.into_iter().filter(|id| !keep.contains(id)).collect();
                this.finish_remove(ids, trashed, failed, cx);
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
        let ids: Vec<PhotoId> = ids.into_iter().filter(|id| self.catalog.contains(*id)).collect();
        let deleted = self.db.as_ref().map(|store| crate::save::lock(store).delete_photos(&ids));
        if let Some(Err(e)) = deleted {
            let text = if trashed > 0 {
                format!("Moved {trashed} files to the Trash, but couldn't update the catalog: {e}")
            } else {
                format!("Couldn't remove the photos: {e}")
            };
            self.show_notice(text, cx);
            return;
        }
        let gone: HashSet<PhotoId> = ids.iter().copied().collect();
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
        for id in &ids {
            self.dirty.remove(id);
            self.thumb_failed.remove(id);
            self.thumb_seen.remove(id);
            if let Some(thumb) = self.thumbs.remove(id) {
                cx.drop_image(thumb.image, None);
            }
        }
        self.gallery = None;
        self.timeline = None;
        if self.previous_selection.is_some_and(|id| gone.contains(&id)) {
            self.previous_selection = None;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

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
