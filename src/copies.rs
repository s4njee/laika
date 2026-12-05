//! Virtual copies (L15): more than one version of a photo over the same file.
//!
//! - **Create Virtual Copy** (⌘', or right-click a thumbnail) makes a copy of each selected
//!   photo, starting from its settings, metadata, history and snapshots. From then on the two
//!   are independent: develop one black & white and the other colour, rate them apart, export
//!   them as two files.
//! - A copy shows a badge with its name in the grid and filmstrip.
//! - A copy lives in the catalog only. The file's XMP belongs to the master, and removing a
//!   copy never touches the file. **Set Copy as Master** swaps the two roles.

use gpui_pre::{Context, IntoElement, Pixels, Point, Window};
use mkit::badge::{Badge, Status as BadgeStatus};
use mkit::context_menu::MenuItem;

use crate::app::Laika;
use crate::catalog::{Photo, PhotoId, Source};
use crate::history::MenuTarget;
use crate::host;

/// The badge a virtual copy carries on its thumbnail. `compact` is for the filmstrip.
pub fn copy_badge(photo: &Photo, compact: bool) -> Option<impl IntoElement + use<>> {
    if !photo.is_virtual_copy() {
        return None;
    }
    let name = photo.copy_name.trim();
    let label = match name.strip_prefix("Copy ") {
        // A proof copy is named after its profile, which says nothing in three letters.
        _ if compact && photo.proof.is_some() => "Proof".to_string(),
        Some(number) if compact => format!("C{number}"),
        _ if compact => name.chars().take(3).collect(),
        _ => name.to_string(),
    };
    let kind = if photo.proof.is_some() { "Proof copy" } else { "Virtual copy" };
    Some(Badge::status(BadgeStatus::Neutral, label).aria_label(format!("{kind}: {name}")))
}

impl Laika {
    /// ⌘': a virtual copy of every selected photo. The new copy (or the first of them)
    /// becomes the selection.
    pub fn create_virtual_copies(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() {
            return;
        }
        let sources = self.selected_photos();
        // Copies made while looking at a collection join it, as in Lightroom.
        let collection = match &self.source {
            Source::Collection(id) => {
                self.catalog.collections.iter().position(|c| &c.id == id && c.takes_photos())
            }
            _ => None,
        };
        let mut copies = Vec::with_capacity(sources.len());
        for id in sources {
            let copy = self.catalog.virtual_copy(id);
            self.dirty.insert(copy);
            if let Some(at) = collection
                && self.catalog.collections[at].members.contains(&id)
            {
                self.catalog.collections[at].members.insert(copy);
                self.catalog_dirty = true;
            }
            copies.push(copy);
        }
        self.gallery = None;
        self.timeline = None;
        self.save_now(cx);
        let Some(&first) = copies.first() else { return };
        self.select(first, cx);
        let text = match copies.as_slice() {
            [one] => {
                let photo = self.catalog.photo(*one);
                format!("Created {} of {}", photo.copy_name, photo.name)
            }
            many => format!("Created {} virtual copies", many.len()),
        };
        self.show_notice(text, cx);
    }

    /// Make a virtual copy the master of its file, and the old master a copy.
    pub fn set_copy_as_master(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if !self.catalog.contains(id) {
            return;
        }
        let changed = self.catalog.set_copy_as_master(id);
        if changed.is_empty() {
            return;
        }
        self.dirty.extend(changed);
        self.gallery = None;
        self.timeline = None;
        self.save_now(cx);
        let name = self.catalog.photo(id).name.clone();
        self.show_notice(format!("This version is now the master of {name}"), cx);
        cx.notify();
    }

    /// Take virtual copies out of the catalog. Their files are never touched.
    pub fn remove_virtual_copies(&mut self, ids: Vec<PhotoId>, cx: &mut Context<Self>) {
        let ids: Vec<PhotoId> =
            ids.into_iter().filter(|id| self.catalog.contains(*id) && self.catalog.photo(*id).is_virtual_copy()).collect();
        if !ids.is_empty() {
            self.finish_remove(ids, 0, Vec::new(), cx);
        }
    }

    /// A right-click on a thumbnail: act on that photo (and the selection it's part of).
    pub fn photo_context_menu(&mut self, id: PhotoId, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selected(id) {
            self.select(id, cx);
        }
        self.open_menu(MenuTarget::Photo(id), position, window, cx);
    }

    pub(crate) fn photo_menu(&self, id: PhotoId) -> Vec<MenuItem> {
        if !self.catalog.contains(id) {
            return Vec::new();
        }
        let many = self.selected_photos().len() > 1;
        let mut items = vec![
            MenuItem::new("copy", if many { "Create virtual copies" } else { "Create virtual copy" }).shortcut("cmd-'"),
        ];
        if self.catalog.photo(id).is_virtual_copy() {
            items.push(MenuItem::new("master", "Set copy as master"));
            items.push(MenuItem::new("remove-copy", "Remove virtual copy"));
        }
        // Smart previews stand in for files: the sample photos have none.
        if host::FILES && self.can_have_smart_previews(&self.selected_photos()) {
            items.push(MenuItem::new("build-smart-previews", "Build smart previews"));
            items.push(MenuItem::new("discard-smart-previews", "Discard smart previews"));
        }
        // A photo with a file can be shown in Finder, and found again if the file has gone.
        if host::FILES && self.file_of(id).is_some() {
            if self.is_missing(id) {
                items.push(MenuItem::new("locate", "Locate missing photo…"));
            } else if host::PROGRAMS {
                items.push(MenuItem::new("finder", "Show in Finder"));
            }
        }
        if host::PROGRAMS {
            items.push(match self.edit_in.usual() {
                Some(editor) => MenuItem::new("edit-in", format!("Edit in {}…", editor.name)).shortcut("cmd-e"),
                None => MenuItem::new("edit-in", "Edit in another app…").shortcut("cmd-e"),
            });
        }
        // Last, so the items above keep their places.
        if self.reference_photo() == Some(id) && self.reference.on {
            items.push(MenuItem::new("clear-reference", "Clear reference photo"));
        } else {
            items.push(MenuItem::new("reference", "Set as reference photo"));
        }
        items
    }

    pub(crate) fn photo_menu_chosen(&mut self, id: PhotoId, item: &str, cx: &mut Context<Self>) {
        match item {
            "copy" => self.create_virtual_copies(cx),
            "finder" => self.show_photo_in_finder(id),
            "locate" => self.locate_photo(id, cx),
            "master" => self.set_copy_as_master(id, cx),
            "edit-in" => self.edit_in(cx),
            "reference" => self.set_reference(Some(id), cx),
            "clear-reference" => self.set_reference(None, cx),
            "remove-copy" => {
                // The copy that was clicked, and any other copies selected with it.
                let mut ids = self.selected_photos();
                if !ids.contains(&id) {
                    ids = vec![id];
                }
                self.remove_virtual_copies(ids, cx)
            }
            "build-smart-previews" => self.build_smart_previews(self.selected_photos(), cx),
            "discard-smart-previews" => self.discard_smart_previews(self.selected_photos(), cx),
            _ => {}
        }
    }
}
