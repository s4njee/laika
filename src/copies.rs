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

use crate::shortcuts::Command;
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
        let before = self.catalog_before();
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
                let collection = self.catalog.collections[at].id.clone();
                self.catalog.add_to_collection(&collection, &[copy]);
                self.catalog_dirty = true;
            }
            copies.push(copy);
        }
        self.record_added(before, &copies, "create virtual copies");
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
        let family = self.catalog.versions_of(id);
        let before = self.capture_photos(&family, false);
        let changed = self.catalog.set_copy_as_master(id);
        if changed.is_empty() {
            return;
        }
        self.record_catalog_and_photos(None, "set copy as master", before, None);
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
        let many = self.selected_count() > 1;
        let mut items = vec![
            MenuItem::new("copy", if many { "Create virtual copies" } else { "Create virtual copy" }).shortcut(self.shortcut_label(Command::CreateVirtualCopy)),
        ];
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.catalog.photo(id).exif.video.is_none() {
            items.push(MenuItem::new("find-similar", "Find Similar"));
        }
        if self.module == crate::app::Module::Album && self.active_album().is_some_and(|album| album.cell(id).is_some()) {
            items.push(MenuItem::new("album-unplace", "Take Off Album Page")
                .shortcut(self.shortcut_label(Command::UnplaceAlbumPhotos)).disabled(!self.album_has_placed_selection()));
            items.push(MenuItem::new("album-remove", "Remove from Album"));
        }
        if self.catalog.photo(id).is_virtual_copy() {
            items.push(MenuItem::new("master", "Set copy as master"));
            items.push(MenuItem::new("remove-copy", "Remove virtual copy"));
        }
        // Smart previews stand in for files: the sample photos have none.
        if host::FILES && self.can_have_smart_previews(&self.selected_photos()) {
            items.push(MenuItem::new("build-smart-previews", "Build smart previews"));
            items.push(MenuItem::new("discard-smart-previews", "Discard smart previews"));
        }
        // A photo with a file can be shown in the file manager or reconnected if missing.
        if host::FILES && self.file_of(id).is_some() {
            if self.is_missing(id) {
                items.push(MenuItem::new("locate", "Locate missing photo…"));
            } else if crate::file_manager::AVAILABLE {
                items.push(MenuItem::new("finder", crate::file_manager::LABEL));
            }
        }
        if host::PROGRAMS {
            let dialog = match self.edit_in.usual() {
                Some(editor) => MenuItem::new("edit-in", format!("Edit in {}…", editor.name)).shortcut(self.shortcut_label(Command::EditIn)),
                None => MenuItem::new("edit-in", "Edit in another app…").shortcut(self.shortcut_label(Command::EditIn)),
            };
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let dialog = {
                use crate::settings::{EDITOR_PRESETS, SHORTCUTS};
                let editors = self.prefs.get(&EDITOR_PRESETS);
                if editors.is_empty() {
                    dialog
                } else {
                    let maps = self.prefs.get(&SHORTCUTS);
                    let presets = editors.iter().map(|preset| {
                        let item = MenuItem::new(format!("edit-in-preset-{}", preset.id), &preset.name);
                        match crate::shortcuts::editor_binding(preset, maps) {
                            Some(key) => item.shortcut(key.label(crate::shortcuts::Platform::CURRENT)),
                            None => item,
                        }
                    });
                    MenuItem::new("edit-in-menu", "Edit In").submenu(presets.chain([dialog]).collect())
                }
            };
            items.push(dialog);
        }
        // Keep the common photo actions above the stack commands.
        if self.reference_photo() == Some(id) && self.reference.on {
            items.push(MenuItem::new("clear-reference", "Clear reference photo"));
        } else {
            items.push(MenuItem::new("reference", "Set as reference photo"));
        }
        items.extend(self.stack_menu_items(id));
        if self.in_timeline_events() {
            items.extend(self.timeline_event_menu(id, id));
        }
        items.push(MenuItem::new("edit-capture-time", "Edit Capture Time…"));
        if crate::map::SUPPORTED {
            items.push(MenuItem::new("show-map", "Show on Map"));
            items.push(MenuItem::new("copy-location", "Copy Location").disabled(self.catalog.photo(id).gps().is_none()));
            items.push(MenuItem::new("paste-location", "Paste Location").disabled(!self.has_location_copy()));
            items.push(MenuItem::new("remove-location", "Remove Location"));
        }
        items
    }

    pub(crate) fn photo_menu_chosen(&mut self, id: PhotoId, item: &str, cx: &mut Context<Self>) {
        match item {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            "find-similar" => self.find_similar(id, cx),
            "album-unplace" => self.unplace_album_selection(cx),
            "album-remove" => self.remove_album_selection(cx),
            "edit-capture-time" => self.open_capture_time(cx),
            "show-map" => self.show_on_map(id, cx),
            "copy-location" => self.copy_photo_location(id),
            "paste-location" => self.map_menu_action("paste", cx),
            "remove-location" => self.map_menu_action("remove", cx),
            "copy" => self.create_virtual_copies(cx),
            "finder" => self.show_photo_location(id, cx),
            "locate" => self.locate_photo(id, cx),
            "master" => self.set_copy_as_master(id, cx),
            "edit-in" => self.edit_in(cx),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            item if item.starts_with("edit-in-preset-") => {
                if let Ok(preset_id) = item["edit-in-preset-".len()..].parse() {
                    self.send_to_editor_preset(preset_id, cx);
                }
            }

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
            "stack-group" => self.group_stack(cx),
            "stack-toggle" => self.toggle_stack(id, cx),
            "stack-cover" => self.set_stack_top(id, cx),
            "stack-ungroup" => self.unstack(id, cx),
            "stack-auto" => self.ask_auto_stack(cx),
            item if item.starts_with("event-") => self.timeline_event_action(id, id, item, cx),
            _ => {}
        }
    }
}
