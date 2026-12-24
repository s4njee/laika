//! The Collections panel (L33): making, renaming, nesting and deleting collections, dragging
//! photos onto them, and the target collection that B adds to.
//!
//! The collections themselves, and what is in them, are the catalog's ([`crate::catalog`]);
//! smart collections' rules are [`crate::smart`] and their editor [`crate::smart_editor`].
//! A collection set holds collections and shows everything in them. Rows are dragged into a
//! set (or onto the panel's title, back to the top), and photos are dragged from the grid
//! onto a collection: the whole selection if the photo dragged is part of it.

use std::collections::HashSet;

use gpui_pre::{AnyElement, ClickEvent, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, Render, Window, div, prelude::*, px};
use mkit::context_menu::MenuItem;
use mkit::icon_button::{IconButton, Size as IconSize, Variant as IconVariant};
use mkit::tooltip::Tooltip;

use crate::app::Laika;
use crate::assets::Icon;
use crate::catalog::{PhotoId, Source};
use crate::history::MenuTarget;
use crate::ui::{self, icon, layout, list_row, numeric, palette, theme};

/// Photos on their way from the grid to a collection.
#[derive(Clone, Debug)]
pub struct DraggedPhotos {
    pub ids: std::rc::Rc<[PhotoId]>,
}

/// A collection on its way into a set.
#[derive(Clone, Debug)]
pub struct DraggedCollection {
    pub id: String,
    pub name: String,
}

/// What follows the pointer during a drag: how many photos, or the collection's name.
pub struct DragLabel(String);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        div()
            .px(px(t.spacing.small))
            .py(px(t.spacing.xsmall))
            .rounded(px(t.radii.medium))
            .bg(p.elevated)
            .border_1()
            .border_color(p.border)
            .text_size(px(t.typography.caption))
            .text_color(p.text)
            .child(self.0.clone())
    }
}

impl DraggedPhotos {
    pub fn label(&self) -> DragLabel {
        DragLabel(if self.ids.len() == 1 { "1 photo".into() } else { format!("{} photos", self.ids.len()) })
    }
}

/// What the name dialog is for.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    /// A new collection (or set) inside this set.
    New { set: bool, parent: Option<String>, photos: Vec<PhotoId> },
    /// A new album of these photos, inside this set.
    NewAlbum { parent: Option<String>, photos: Vec<PhotoId> },
    Rename(String),
    Delete(String),
}

#[derive(Default)]
pub struct CollectionsPanel {
    /// Sets whose contents are folded away.
    pub collapsed: HashSet<String>,
    pending: Option<Pending>,
}

/// The + button's menu, and a set's "make one in here".
pub fn new_collection_items() -> Vec<MenuItem> {
    vec![
        MenuItem::new("new-collection", "Create collection…"),
        MenuItem::new("new-smart", "Create smart collection…"),
        MenuItem::new("new-set", "Create collection set…"),
        MenuItem::new("new-album", "Create album…"),
    ]
}

fn photos(n: usize) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

impl Laika {
    /// The catalog's collections changed: write them, and let every view catch up.
    fn collections_changed(&mut self, cx: &mut Context<Self>) {
        self.catalog_dirty = true;
        self.save_now(cx);
        // What is showing may have gained or lost photos.
        let visible = self.selectable_order();
        if !visible.is_empty() {
            let mut active = self.selected;
            self.selection.retain_visible(&mut active, &visible);
            if active != self.selected {
                self.activate(active, cx);
            }
        }
        self.gallery = None;
        self.timeline = None;
        cx.notify();
    }

    /// Start one of the menu's three kinds of collection, inside `parent` if it is a set.
    pub(crate) fn create_collection_of_kind(&mut self, kind: &str, parent: Option<String>, cx: &mut Context<Self>) {
        match kind {
            "new-smart" => self.new_smart_collection(parent, cx),
            "new-album" => {
                let photos = if self.has_photos() { self.selected_photos() } else { Vec::new() };
                self.begin_album(parent, photos, cx);
            }
            "new-collection" | "new-set" => {
                let set = kind == "new-set";
                self.collections_panel.pending = Some(Pending::New { set, parent, photos: Vec::new() });
                self.ask_about_collection(false, if set { "Collection set" } else { "Collection" }.into(), cx);
            }
            _ => {}
        }
    }

    /// ⌘N in the Library: a new collection, beside the one showing (inside its set, if any).
    pub fn new_collection(&mut self, cx: &mut Context<Self>) {
        self.create_collection_of_kind("new-collection", self.collection_parent(), cx);
    }

    fn collection_parent(&self) -> Option<String> {
        match &self.source {
            Source::Collection(id) => self.catalog.collection(id).and_then(|c| if c.set { Some(c.id.clone()) } else { c.parent.clone() }),
            _ => None,
        }
    }

    pub(crate) fn new_collection_from_photos(&mut self, name: String, photos: Vec<PhotoId>, cx: &mut Context<Self>) {
        if self.history_dialog.is_none() && !photos.is_empty() {
            self.collections_panel.pending = Some(Pending::New { set: false, parent: self.collection_parent(), photos });
            self.ask_about_collection(false, name, cx);
        }
    }

    /// A new album of the selected photos, in the order shown, beside the collection showing.
    pub(crate) fn new_album_from_selection(&mut self, cx: &mut Context<Self>) {
        if self.has_photos() {
            self.create_collection_of_kind("new-album", self.collection_parent(), cx);
        }
    }

    pub(crate) fn new_empty_album(&mut self, cx: &mut Context<Self>) {
        self.begin_album(None, Vec::new(), cx);
    }

    pub(crate) fn new_album_from_picks(&mut self, cx: &mut Context<Self>) {
        let photos: Vec<_> = self.catalog.photos().iter()
            .filter(|photo| photo.picked())
            .map(|photo| photo.id)
            .collect();
        if !photos.is_empty() {
            self.begin_album(self.collection_parent(), photos, cx);
        }
    }

    fn begin_album(&mut self, parent: Option<String>, photos: Vec<PhotoId>, cx: &mut Context<Self>) {
        self.collections_panel.pending = Some(Pending::NewAlbum { parent, photos });
        self.ask_about_collection(false, "Album".into(), cx);
    }

    pub(crate) fn collection_dialog_title(&self) -> String {
        match &self.collections_panel.pending {
            Some(Pending::NewAlbum { .. }) => "New album".into(),
            Some(Pending::New { set: true, .. }) => "New collection set".into(),
            Some(Pending::New { .. }) => "New collection".into(),
            Some(Pending::Rename(_)) => "Rename collection".into(),
            Some(Pending::Delete(id)) => match self.catalog.collection(id) {
                Some(c) if c.set => format!("Delete the set “{}”?", c.name),
                Some(c) => format!("Delete “{}”?", c.name),
                None => "Delete collection".into(),
            },
            None => "Collection".into(),
        }
    }

    /// The name dialog was confirmed.
    pub(crate) fn finish_collection_name(&mut self, name: &str, cx: &mut Context<Self>) {
        match self.collections_panel.pending.take() {
            Some(Pending::New { set, parent, mut photos }) => {
                let before = self.catalog_before();
                let id = self.catalog.create_collection(name, parent.as_deref(), set, None);
                photos.retain(|&id| self.catalog.contains(id));
                if !photos.is_empty() {
                    self.catalog.add_to_collection(&id, &photos);
                }
                if let Some(parent) = &parent {
                    self.collections_panel.collapsed.remove(parent);
                }
                // A new collection with photos selected in a grid elsewhere is usually made
                // to put them in: it becomes the target, as Lightroom offers.
                let made = self.catalog.collection(&id).map(|c| c.name.clone()).unwrap_or_default();
                self.record_catalog(before, if set { "create collection set" } else { "create collection" });
                self.collections_changed(cx);
                self.show_notice(format!("Created {} “{made}”", if set { "the set" } else { "the collection" }), cx);
            }
            Some(Pending::NewAlbum { parent, photos: members }) => {
                let before = self.catalog_before();
                let id = self.catalog.create_album(name, parent.as_deref(), &members);
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if let Some(name) = self.catalog_setting(&crate::settings::ALBUM_ENCODING_PRESET)
                    && let Some(preset) = crate::album::output::available_presets(&crate::export::presets_path())
                        .find(|preset| preset.name == name)
                    && let Some(album) = self.catalog.albums.get_mut(&id)
                {
                    album.output = preset.settings;
                }
                if let Some(parent) = &parent {
                    self.collections_panel.collapsed.remove(parent);
                }
                let made = self.catalog.collection(&id).map(|c| c.name.clone()).unwrap_or_default();
                let count = self.catalog.albums.get(&id).map_or(0, |album| album.cells.len());
                self.record_catalog(before, "create album");
                self.remember_album(&id);
                if self.module == crate::app::Module::Album {
                    self.album_workspace.filter = Default::default();
                }
                self.collections_changed(cx);
                let what = if count == 0 { String::new() } else { format!(" with {}", photos(count)) };
                self.show_notice(format!("Created the album “{made}”{what}"), cx);
            }
            Some(Pending::Rename(id)) => {
                let before = self.catalog_before();
                if let Some(name) = self.catalog.rename_collection(&id, name) {
                    self.record_catalog(before, "rename collection");
                    self.collections_changed(cx);
                    self.show_notice(format!("Renamed to “{name}”"), cx);
                }
            }
            _ => {}
        }
    }

    /// Deleting was confirmed.
    pub(crate) fn finish_collection_delete(&mut self, cx: &mut Context<Self>) {
        let Some(Pending::Delete(id)) = self.collections_panel.pending.take() else { return };
        let Some(name) = self.catalog.collection(&id).map(|c| c.name.clone()) else { return };
        // Looking at it (or at something inside it) while it goes: back to everything.
        let showing_it = match &self.source {
            Source::Collection(shown) => {
                let mut up = Some(shown.clone());
                let mut inside = false;
                while let Some(at) = up {
                    if at == id {
                        inside = true;
                        break;
                    }
                    up = self.catalog.collection(&at).and_then(|c| c.parent.clone());
                }
                inside
            }
            _ => false,
        };
        let before = self.catalog_before();
        let gone = self.catalog.delete_collection(&id);
        self.record_catalog(before, "delete collection");
        if showing_it {
            self.set_source(Source::All, cx);
        }
        self.collections_changed(cx);
        let rest = if gone > 1 { format!(" and the {} in it", gone - 1) } else { String::new() };
        self.show_notice(format!("Deleted “{name}”{rest}. Its photos are still in the catalog."), cx);
    }

    fn rename_collection_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(name) = self.catalog.collection(id).map(|c| c.name.clone()) else { return };
        self.collections_panel.pending = Some(Pending::Rename(id.to_string()));
        self.ask_about_collection(false, name, cx);
    }

    fn delete_collection_dialog(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(collection) = self.catalog.collection(id) else { return };
        let inside = self.catalog.collections.iter().filter(|c| c.parent.as_deref() == Some(id)).count();
        let what = if collection.set && inside > 0 {
            format!("The set and everything in it ({inside} at its top level) will be deleted. The photos stay in the catalog.")
        } else {
            "The photos stay in the catalog.".to_string()
        };
        self.collections_panel.pending = Some(Pending::Delete(id.to_string()));
        self.ask_about_collection(true, what, cx);
    }

    /// What a right-click on a collection's row offers.
    pub(crate) fn collection_menu(&self, id: &str) -> Vec<MenuItem> {
        let Some(collection) = self.catalog.collection(id) else { return Vec::new() };
        let mut items = Vec::new();
        if collection.set {
            items.extend(new_collection_items());
        } else if collection.smart.is_some() {
            items.push(MenuItem::new("edit-smart", "Edit smart collection…"));
        } else if self.catalog.albums.get(id).is_some() {
            items.push(MenuItem::new("duplicate-album", "Duplicate album"));
        } else {
            let is_target = self.catalog.target.as_deref() == Some(id);
            items.push(MenuItem::new("target", if is_target { "Stop using as target collection" } else { "Set as target collection" }));
        }
        items.push(MenuItem::new("rename", "Rename…"));
        items.push(MenuItem::new("top", "Move to the top level").disabled(collection.parent.is_none()));
        items.push(MenuItem::new("delete", "Delete…"));
        items
    }

    pub(crate) fn collection_menu_chosen(&mut self, id: &str, item: &str, cx: &mut Context<Self>) {
        match item {
            "new-collection" | "new-smart" | "new-set" | "new-album" => self.create_collection_of_kind(item, Some(id.to_string()), cx),
            "edit-smart" => self.edit_smart_collection(id, cx),
            "duplicate-album" => self.duplicate_album(id, cx),
            "target" => self.toggle_target_collection(id, cx),
            "rename" => self.rename_collection_dialog(id, cx),
            "delete" => self.delete_collection_dialog(id, cx),
            "top" => self.move_collection(id, None, cx),
            _ => {}
        }
    }

    fn duplicate_album(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        let Some(copy) = self.catalog.duplicate_album(id) else { return };
        self.record_catalog(before, "duplicate album");
        self.collections_changed(cx);
        let name = self.catalog.collection(&copy).map(|c| c.name.clone()).unwrap_or_default();
        self.show_notice(format!("Duplicated as “{name}”"), cx);
    }

    /// Make a collection the one B works on, or (if it is already) give that back to the
    /// Quick collection.
    pub fn toggle_target_collection(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(collection) = self.catalog.collection(id).filter(|c| c.takes_photos()) else { return };
        let name = collection.name.clone();
        let before = self.catalog_before();
        if self.catalog.target.as_deref() == Some(id) {
            self.catalog.target = None;
            self.show_notice("B adds to the Quick collection again", cx);
        } else {
            self.catalog.target = Some(id.to_string());
            self.show_notice(format!("“{name}” is the target collection: B adds to it"), cx);
        }
        self.record_catalog(before, "target collection");
        self.collections_changed(cx);
    }

    /// B: put the selected photos into the target collection, or take them out if the active
    /// photo is already in it. Without a target it is the Quick collection.
    pub fn toggle_in_target(&mut self, cx: &mut Context<Self>) {
        let Some((id, name)) = self.catalog.target_collection().map(|c| (c.id.clone(), c.name.clone())) else {
            return self.toggle_quick_collection(cx);
        };
        let ids = self.targets();
        let inside = self.catalog.collection(&id).is_some_and(|c| c.members.contains(&self.selected));
        let before = self.catalog_before();
        let text = if inside {
            let n = self.catalog.remove_from_collection(&id, &ids);
            format!("Removed {} from {name}", photos(n))
        } else {
            let n = self.catalog.add_to_collection(&id, &ids);
            format!("Added {} to {name}", photos(n))
        };
        self.record_catalog(before, "collection membership");
        self.collections_changed(cx);
        self.show_notice(text, cx);
    }

    /// Put photos into a collection: the hover button, or a drop from the grid.
    pub fn add_photos_to_collection(&mut self, id: &str, ids: &[PhotoId], cx: &mut Context<Self>) {
        let Some(name) = self.catalog.collection(id).filter(|c| c.takes_photos()).map(|c| c.name.clone()) else { return };
        let before = self.catalog_before();
        let added = self.catalog.add_to_collection(id, ids);
        self.record_catalog(before, "add photos to collection");
        self.collections_changed(cx);
        let text = match (added, ids.len() - added) {
            (0, _) => format!("Already in {name}"),
            (n, 0) => format!("Added {} to {name}", photos(n)),
            (n, already) => format!("Added {n} to {name}; {already} already there"),
        };
        self.show_notice(text, cx);
    }

    /// Put a collection into a set, or back at the top.
    pub fn move_collection(&mut self, id: &str, parent: Option<&str>, cx: &mut Context<Self>) {
        let before = self.catalog_before();
        if self.catalog.move_collection(id, parent) {
            self.record_catalog(before, "move collection");
            if let Some(parent) = parent {
                self.collections_panel.collapsed.remove(parent);
            }
            self.collections_changed(cx);
        }
    }

    fn toggle_set(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.collections_panel.collapsed.remove(id) {
            self.collections_panel.collapsed.insert(id.to_string());
        }
        cx.notify();
    }

    /// What a grid cell hands over when it is dragged: the selection it is part of, or itself.
    pub(crate) fn dragged_from(&self, id: PhotoId) -> DraggedPhotos {
        DraggedPhotos { ids: if self.is_selected(id) { self.selected_order() } else { std::rc::Rc::from([id]) } }
    }

    // ---------------------------------------------------------------- the panel

    /// The + in the panel's title.
    pub fn render_new_collection_button(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        div().debug_selector(|| "create-collection".into()).child(
            Tooltip::new(
                "Create a collection, a smart collection or a set",
                IconButton::new("Create collection", icon(Icon::Plus, layout::ICON, p.text_muted))
                    .id(ui::id("create-collection"))
                    .variant(IconVariant::Ghost)
                    .size(IconSize::Small)
                    .on_click(cx.listener(|this, e: &ClickEvent, window, cx| this.open_menu(MenuTarget::NewCollection(None), e.position(), window, cx))),
            )
            .id(ui::id("create-collection-tip")),
        )
    }

    /// The collections under `parent` (the top level of `group` for `None`), sets unfolded.
    pub fn render_collection_rows(&mut self, parent: Option<&str>, group: &Option<String>, depth: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ids: Vec<(String, bool)> = self.catalog.collections_in(parent, group).into_iter().map(|c| (c.id.clone(), c.set)).collect();
        let mut rows = Vec::new();
        for (id, set) in ids {
            rows.push(self.collection_row(&id, depth, cx));
            if set && !self.collections_panel.collapsed.contains(&id) {
                rows.extend(self.render_collection_rows(Some(&id), group, depth + 1, cx));
            }
        }
        rows
    }

    fn collection_row(&mut self, id: &str, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let Some(collection) = self.catalog.collection(id).cloned() else { return div().into_any_element() };
        let source = Source::Collection(id.to_string());
        let selected = self.source == source;
        let count = self.source_count(&source);
        let (set, smart, takes) = (collection.set, collection.smart.is_some(), collection.takes_photos());
        let is_target = self.catalog.target.as_deref() == Some(id);
        let open = !self.collections_panel.collapsed.contains(id);
        let id = id.to_string();
        let name = collection.name.clone();
        // A collection you can add to offers that on hover.
        let add_button = takes.then(|| {
            let n = self.selected_count();
            let tip = if n == 1 { "Add the selected photo".to_string() } else { format!("Add the {n} selected photos") };
            let (target, key) = (id.clone(), id.clone());
            div().invisible().group_hover("source-row", |s| s.visible()).child(
                Tooltip::new(
                    tip,
                    div()
                        .id(gpui_pre::ElementId::Name(format!("add-to-{id}").into()))
                        .size(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(t.radii.small))
                        .hover(move |s| s.bg(p.elevated))
                        .child(icon(Icon::Plus, layout::ICON_SMALL, p.text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Don't also switch to the collection.
                            cx.stop_propagation();
                            let ids = this.selected_photos();
                            this.add_photos_to_collection(&target, &ids, cx);
                        })),
                )
                .id(ui::id(&format!("add-to-{key}-tip"))),
            )
        });
        let chevron = set.then(|| {
            let toggled = id.clone();
            div()
                .id(gpui_pre::ElementId::Name(format!("fold-{id}").into()))
                .debug_selector({
                    let id = id.clone();
                    move || format!("collection-fold-{id}")
                })
                .flex_none()
                .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, layout::ICON_SMALL, p.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_set(&toggled, cx);
                }))
        });
        let album = self.catalog.albums.get(&id).is_some();
        let glyph = if set {
            Some(Icon::Folder)
        } else if smart {
            Some(Icon::Sliders)
        } else if album {
            Some(Icon::Gallery)
        } else {
            None
        };
        let tip = collection.smart.as_ref().map(|smart| smart.describe());
        let (click_id, menu_id, drop_id, nest_id) = (id.clone(), id.clone(), id.clone(), id.clone());
        let selector = id.clone();
        let dragged = DraggedCollection { id: id.clone(), name: name.clone() };
        let row = list_row(format!("collection-{id}"), selected, cx)
            .group("source-row")
            .debug_selector(move || format!("collection-{selector}"))
            .pl(px(t.spacing.small + depth as f32 * 14.0))
            .when(selected, |e| e.font_weight(FontWeight::MEDIUM))
            .children(chevron)
            .when_some(glyph, |e, glyph| e.child(icon(glyph, layout::ICON_SMALL, p.text_muted)))
            .child(div().flex_1().min_w(px(0.0)).truncate().child(name))
            // The target collection wears a plus, as in Lightroom.
            .when(is_target, |e| e.child(div().flex_none().text_color(p.text_muted).child("+")))
            .children(add_button)
            .child(numeric(count.to_string(), cx))
            .gap(px(t.spacing.small))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.set_source(Source::Collection(click_id.clone()), cx);
                // A double-click opens what the row is: a smart collection's rules, else its name.
                if e.click_count() >= 2 {
                    if this.catalog.collection(&click_id).is_some_and(|c| c.smart.is_some()) {
                        this.edit_smart_collection(&click_id, cx);
                    } else {
                        this.rename_collection_dialog(&click_id, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| this.open_menu(MenuTarget::Collection(menu_id.clone()), e.position, window, cx)),
            )
            // Rows are dragged into sets.
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| DragLabel(dragged.name.clone())))
            .when(takes, |e| {
                e.drag_over::<DraggedPhotos>(move |style, _, _, _| style.bg(p.elevated)).on_drop(cx.listener(move |this, dragged: &DraggedPhotos, _, cx| {
                    this.add_photos_to_collection(&drop_id, &dragged.ids, cx);
                }))
            })
            .when(set, |e| {
                e.drag_over::<DraggedCollection>(move |style, _, _, _| style.bg(p.elevated)).on_drop(cx.listener(move |this, dragged: &DraggedCollection, _, cx| {
                    this.move_collection(&dragged.id, Some(&nest_id), cx);
                }))
            });
        match tip {
            Some(tip) => Tooltip::new(tip, row).id(ui::id(&format!("collection-{id}-tip"))).into_any_element(),
            None => row.into_any_element(),
        }
    }
}
