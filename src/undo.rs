//! Session undo for catalog transactions. Develop's ordinary edits keep their photo histories.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_pre::Context;

use crate::app::Laika;
use crate::catalog::{Catalog, Collection, Flag, HistoryEntry, Origin, Photo, PhotoId, Source};
use crate::imaging::Settings;
use crate::selection::Selection;

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));
// Keep a full 500-frame cull and its final stack operation undoable.
const LIMIT: usize = 512;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Domain {
    #[default]
    Develop,
    Catalog,
}

#[derive(Default)]
pub(crate) struct UndoLog {
    past: VecDeque<Transaction>,
    future: Vec<Transaction>,
    last: Domain,
    redo_order: Vec<Domain>,
    grouping: Option<Group>,
    auto_sync_before: Option<(PhotoId, PhotoBefore)>,
    pub(crate) trash_pending: HashSet<PhotoId>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Group {
    LabelName(usize),
    Metadata(crate::photo_metadata::Field, Vec<PhotoId>),
    AlbumText(String, crate::album::inspector::TextFieldKind, Vec<PhotoId>),
    AlbumPageText(String, crate::album::page_editor::Field),
    AlbumStoryText(String, u64),
    AlbumOutput(String, &'static str),
    AlbumTheme(String, &'static str),
    AutoSync(PhotoId, String, Vec<PhotoId>),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    ClipEdit(PhotoId, Option<usize>),
}

impl UndoLog {
    pub(crate) fn develop_touched(&mut self) {
        self.last = Domain::Develop;
        self.future.clear();
        self.redo_order.clear();
        self.grouping = None;
    }

    pub(crate) fn end_text_edit(&mut self) {
        self.grouping = None;
    }

    fn push(&mut self, mut entry: Transaction, group: Option<Group>) {
        if entry.is_empty() || !SUPPORTED {
            return;
        }
        if group.is_some()
            && self.grouping == group
            && let Some(older) = self.past.pop_back()
        {
            entry.merge_group(older);
        }
        let has_change = !entry.is_empty();
        self.grouping = group.filter(|_| has_change);
        self.last = Domain::Catalog;
        self.future.clear();
        self.redo_order.clear();
        if has_change {
            self.past.push_back(entry);
        }
        if self.past.len() > LIMIT {
            self.past.pop_front();
        }
    }

    pub(crate) fn forget_trashed(&mut self, ids: &HashSet<PhotoId>, paths: &HashSet<PathBuf>) {
        for entry in &mut self.past {
            entry.photos.retain(|edit| !ids.contains(&edit.id));
            let safe = |row: &Row| {
                !ids.contains(&row.photo.id)
                    && !matches!(&row.photo.origin, Origin::File { path } if paths.contains(path))
            };
            entry.added.retain(safe);
            entry.removed.retain(safe);
        }
        self.past.retain(|entry| !entry.is_empty());
        self.future.clear();
        self.redo_order.clear();
        self.grouping = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Back,
    Forward,
}

struct Change<T> {
    before: T,
    after: T,
}

impl<T: PartialEq> Change<T> {
    fn between(before: T, after: T) -> Option<Self> {
        (before != after).then_some(Self { before, after })
    }

    fn values(&self, dir: Direction) -> (&T, &T) {
        match dir {
            Direction::Back => (&self.after, &self.before),
            Direction::Forward => (&self.before, &self.after),
        }
    }

    fn apply(&self, slot: &mut T, dir: Direction) -> bool
    where
        T: Clone,
    {
        let (from, to) = self.values(dir);
        if slot != from || from == to {
            return false;
        }
        slot.clone_from(to);
        true
    }
}

// Store only the fields an action changed. A rating on a large selection keeps no Develop
// histories, file paths or metadata blobs.
macro_rules! photo_fields {
    ($($field:ident: $ty:ty),+ $(,)?) => {
        struct Fields {
            $($field: $ty,)+
            details: crate::photo_metadata::Values,
        }

        impl Fields {
            fn capture(photo: &Photo) -> Self {
                Self { $($field: photo.$field.clone(),)+ details: photo.details.clone() }
            }

            fn diff(self, right: Self) -> FieldsEdit {
                let mut details = std::collections::BTreeMap::new();
                if self.details != right.details {
                    for &field in crate::photo_metadata::Field::ALL {
                        if let Some(change) = Change::between(self.details.get(field).map(str::to_owned), right.details.get(field).map(str::to_owned)) {
                            details.insert(field, change);
                        }
                    }
                }
                FieldsEdit { $($field: Change::between(self.$field, right.$field),)+ details }
            }
        }

        #[derive(Default)]
        struct FieldsEdit {
            $($field: Option<Change<$ty>>,)+
            details: std::collections::BTreeMap<crate::photo_metadata::Field, Change<Option<String>>>,
        }

        impl FieldsEdit {
            fn is_empty(&self) -> bool { self.details.is_empty() $(&& self.$field.is_none())+ }

            fn apply(&self, photo: &mut Photo, dir: Direction) -> bool {
                let mut changed = false;
                let capture_before = photo.capture_time;
                let location_before = photo.location_edit;
                $(if let Some(edit) = &self.$field { changed |= edit.apply(&mut photo.$field, dir); })+
                if capture_before != photo.capture_time {
                    photo.set_capture_time(photo.capture_time);
                }
                if location_before != photo.location_edit {
                    photo.set_location(photo.location_edit);
                }
                for (&field, edit) in &self.details {
                    let (from, to) = edit.values(dir);
                    if photo.details.get(field).unwrap_or_default() == from.as_deref().unwrap_or_default() {
                        // An explicit empty value also clears an earlier write of this undoable edit.
                        photo.details.insert(field, to.clone().unwrap_or_default());
                        changed = true;
                    }
                }
                changed
            }

            fn merge_text(&mut self, older: Self) {
                $(if let Some(old) = older.$field {
                    self.$field = match self.$field.take() {
                        Some(new) => Change::between(old.before, new.after),
                        None => Some(old),
                    };
                })+
                for (field, old) in older.details {
                    let change = match self.details.remove(&field) {
                        Some(new) => Change::between(old.before, new.after),
                        None => Some(old),
                    };
                    if let Some(change) = change {
                        self.details.insert(field, change);
                    }
                }
            }
        }
    }
}

photo_fields! {
    rating: u8,
    flag: Flag,
    label: String,
    quick_collection: bool,
    keywords: Vec<String>,
    title: String,
    caption: String,
    plugin_fields: crate::photo_metadata::PluginFields,
    clip_edit: crate::video::Edit,
    copy_of: Option<PhotoId>,
    copy_name: String,
    before_settings: Option<Arc<Settings>>,
    capture_time: Option<crate::capture_time::CaptureTime>,
    location_edit: Option<crate::geo::Location>,
    place_suggestion: Option<Box<crate::places::Suggestion>>,
}

#[derive(PartialEq)]
pub(crate) struct DevelopState {
    settings: Settings,
    history: Vec<HistoryEntry>,
    cursor: usize,
    edited_at: Option<i64>,
}

impl DevelopState {
    pub(crate) fn capture(photo: &Photo) -> Self {
        Self {
            settings: photo.settings,
            history: photo.history.clone(),
            cursor: photo.history_cursor,
            edited_at: photo.edited_at,
        }
    }

    fn matches(&self, photo: &Photo) -> bool {
        self.settings == photo.settings
            && self.history == photo.history
            && self.cursor == photo.history_cursor
            && self.edited_at == photo.edited_at
    }

    fn install(&self, photo: &mut Photo) {
        photo.settings = self.settings;
        photo.history.clone_from(&self.history);
        photo.history_cursor = self.cursor;
        photo.edited_at = self.edited_at;
    }
}

struct PhotoEdit {
    id: PhotoId,
    fields: FieldsEdit,
    develop: Option<Box<Change<DevelopState>>>,
}

impl PhotoEdit {
    fn apply(&self, photo: &mut Photo, dir: Direction, label: &str) -> bool {
        let fields = self.fields.apply(photo, dir);
        let Some(edit) = &self.develop else {
            return fields;
        };
        let (from, to) = edit.values(dir);
        if from.matches(photo) {
            to.install(photo);
            return true;
        }
        // An individual Develop edit can be newer than this catalog batch. Keep that
        // history and leave settings already changed since the batch alone.
        use crate::sync_settings::{Copied, Group, merge};
        let newer = Group::changed(&from.settings, &photo.settings);
        let groups: Vec<_> = Group::changed(&from.settings, &to.settings)
            .into_iter()
            .filter(|group| !newer.contains(group))
            .collect();
        let settings = merge(
            photo,
            &Copied {
                settings: to.settings,
                as_shot: photo.as_shot,
                gps: photo.gps(),
            },
            &groups,
        );
        if photo.settings == settings {
            return fields;
        }
        photo.settings = settings;
        photo.record(format!("catalog-replay-{}", photo.history.len()), label, "");
        true
    }
}

pub(crate) struct PhotoBefore {
    fields: Fields,
    develop: Option<DevelopState>,
}

impl PhotoBefore {
    pub(crate) fn capture(photo: &Photo, develop: bool) -> Self {
        Self {
            fields: Fields::capture(photo),
            develop: develop.then(|| DevelopState::capture(photo)),
        }
    }
}

struct Row {
    photo: Photo,
    missing: bool,
    gone: bool,
}

impl Row {
    fn capture(catalog: &Catalog, id: PhotoId) -> Self {
        Self {
            photo: catalog.photo(id).clone(),
            missing: catalog.missing.contains(&id),
            gone: catalog.gone_from_library.contains(&id),
        }
    }

    fn restore(&self, catalog: &mut Catalog) {
        let id = self.photo.id;
        catalog.add_photos([self.photo.clone()]);
        if self.missing {
            catalog.missing.insert(id);
        }
        if self.gone {
            catalog.gone_from_library.insert(id);
        }
    }
}

pub(crate) struct CatalogBefore {
    collections: Vec<Collection>,
    target: Option<String>,
    labels: [String; 5],
    followed: Option<crate::catalog::Followed>,
    stacks: crate::stacks::Stacks,
    timeline_events: crate::timeline::EventSettings,
    saved_places: Vec<crate::places::SavedPlace>,
    keyword_book: crate::keywords::KeywordBook,
    albums: crate::album::Albums,
}

impl CatalogBefore {
    fn capture(catalog: &Catalog) -> Self {
        Self {
            collections: catalog.collections.clone(),
            target: catalog.target.clone(),
            labels: catalog.label_names.clone(),
            followed: catalog.follows.clone(),
            stacks: catalog.stacks.clone(),
            timeline_events: catalog.timeline_events.clone(),
            saved_places: catalog.saved_places.clone(),
            keyword_book: catalog.keyword_book.clone(),
            albums: catalog.albums.clone(),
        }
    }

    fn delta(self, catalog: &Catalog) -> CatalogEdit {
        let current: HashMap<_, _> = catalog
            .collections
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect();
        let prior: HashSet<_> = self.collections.iter().map(|c| c.id.clone()).collect();
        let mut edits = Vec::new();
        for before in self.collections {
            match current.get(before.id.as_str()) {
                None => edits.push(CollectionEdit::Removed(before)),
                Some(after) if &before != *after => {
                    edits.push(CollectionEdit::update(before, after))
                }
                _ => {}
            }
        }
        edits.extend(
            catalog
                .collections
                .iter()
                .filter(|c| !prior.contains(&c.id))
                .cloned()
                .map(CollectionEdit::Added),
        );
        let excludes = match (&self.followed, &catalog.follows) {
            (Some(a), Some(b)) if a.library == b.library && a.left_out != b.left_out => Some((
                a.library.clone(),
                a.left_out.difference(&b.left_out).cloned().collect(),
                b.left_out.difference(&a.left_out).cloned().collect(),
            )),
            _ => None,
        };
        CatalogEdit {
            collections: edits,
            target: Change::between(self.target, catalog.target.clone()),
            labels: Change::between(self.labels, catalog.label_names.clone()),
            label_override: None,
            stacks: Change::between(self.stacks, catalog.stacks.clone()),
            timeline_events: Change::between(self.timeline_events, catalog.timeline_events.clone()),
            saved_places: Change::between(self.saved_places, catalog.saved_places.clone()),
            keyword_book: Change::between(self.keyword_book, catalog.keyword_book.clone()),
            albums: Change::between(self.albums, catalog.albums.clone()),
            excludes,
        }
    }
}

#[derive(Default)]
struct CatalogEdit {
    collections: Vec<CollectionEdit>,
    target: Option<Change<Option<String>>>,
    labels: Option<Change<[String; 5]>>,
    label_override: Option<Change<Option<[String; 5]>>>,
    stacks: Option<Change<crate::stacks::Stacks>>,
    timeline_events: Option<Change<crate::timeline::EventSettings>>,
    saved_places: Option<Change<Vec<crate::places::SavedPlace>>>,
    keyword_book: Option<Change<crate::keywords::KeywordBook>>,
    albums: Option<Change<crate::album::Albums>>,
    // The followed library and the UUIDs removed from or added to its exclusions.
    excludes: Option<(String, Vec<String>, Vec<String>)>,
}

impl CatalogEdit {
    fn is_empty(&self) -> bool {
        self.collections.is_empty()
            && self.target.is_none()
            && self.labels.is_none()
            && self.label_override.is_none()
            && self.stacks.is_none()
            && self.timeline_events.is_none()
            && self.saved_places.is_none()
            && self.keyword_book.is_none()
            && self.albums.is_none()
            && self.excludes.is_none()
    }

    fn apply(&self, catalog: &mut Catalog, dir: Direction) -> bool {
        let mut changed = false;
        for edit in &self.collections {
            changed |= edit.apply(catalog, dir);
        }
        if let Some(edit) = &self.target {
            changed |= edit.apply(&mut catalog.target, dir);
        }
        if let Some(edit) = &self.labels {
            changed |= edit.apply(&mut catalog.label_names, dir);
        }
        if let Some(edit) = &self.label_override {
            let key = &crate::settings::LABEL_NAMES;
            let mut value = catalog.settings.override_value(key);
            if edit.apply(&mut value, dir) {
                let result = match value {
                    Some(names) => catalog.settings.set(key, names),
                    None => catalog.settings.clear(key.definition.id),
                };
                changed |= result.is_ok();
            }
        }
        if let Some(edit) = &self.keyword_book {
            let (from, to) = edit.values(dir);
            if catalog.keyword_book.apply_undo(from, to) {
                catalog.invalidate_queries();
                changed = true;
            }
        }
        if let Some(edit) = &self.stacks {
            let (from, to) = edit.values(dir);
            let mut from = from.clone();
            from.keep(|id| catalog.contains(id));
            if from == catalog.stacks {
                let mut to = to.clone();
                to.keep(|id| catalog.contains(id));
                if to != catalog.stacks {
                    catalog.stacks = to;
                    catalog.invalidate_queries();
                    changed = true;
                }
            }
        }
        if let Some(edit) = &self.saved_places && edit.apply(&mut catalog.saved_places, dir) {
            catalog.invalidate_queries();
            changed = true;
        }
        if let Some(edit) = &self.timeline_events {
            let (from, to) = edit.values(dir);
            let mut from = from.clone();
            from.keep(|id| catalog.contains(id));
            if from == catalog.timeline_events {
                let mut to = to.clone();
                to.keep(|id| catalog.contains(id));
                if to != catalog.timeline_events {
                    catalog.timeline_events = to;
                    catalog.invalidate_queries();
                    changed = true;
                }
            }
        }
        if let Some(edit) = &self.albums {
            // Album pages are replayed whole, then trimmed to the photos and collections the
            // catalog has now: the collection edits above put those back first.
            let (from, to) = edit.values(dir);
            let mut from = from.clone();
            let mut to = to.clone();
            for albums in [&mut from, &mut to] {
                albums.keep_photos(|id| catalog.contains(id));
            }
            if from == catalog.albums && to != catalog.albums {
                catalog.albums = to;
                catalog.reconcile_albums();
                catalog.invalidate_queries();
                changed = true;
            }
        }
        if let Some((library, removed, added)) = &self.excludes
            && let Some(followed) = &mut catalog.follows
            && &followed.library == library
        {
            let (remove, add) = directed(removed, added, dir);
            for id in remove {
                changed |= followed.left_out.remove(id);
            }
            for id in add {
                changed |= followed.left_out.insert(id.clone());
            }
        }
        changed
    }
}

enum CollectionEdit {
    Added(Collection),
    Removed(Collection),
    Updated {
        id: String,
        descriptions: Option<Box<Change<Collection>>>,
        removed: Vec<PhotoId>,
        added: Vec<PhotoId>,
    },
}

impl CollectionEdit {
    fn update(mut before: Collection, after: &Collection) -> Self {
        let removed = before.members.difference(&after.members).copied().collect();
        let added = after.members.difference(&before.members).copied().collect();
        before.members.clear();
        let mut description = after.clone();
        description.members.clear();
        Self::Updated {
            id: after.id.clone(),
            descriptions: Change::between(before, description).map(Box::new),
            removed,
            added,
        }
    }

    fn apply(&self, catalog: &mut Catalog, dir: Direction) -> bool {
        match (self, dir) {
            (Self::Added(collection), Direction::Forward)
            | (Self::Removed(collection), Direction::Back) => {
                if catalog.collection(&collection.id).is_some() {
                    return false;
                }
                let mut collection = collection.clone();
                collection.members.retain(|id| catalog.contains(*id));
                catalog.invalidate_queries();
                catalog.collections.push(collection);
                true
            }
            (Self::Removed(collection), Direction::Forward)
            | (Self::Added(collection), Direction::Back) => {
                let Some(at) = catalog
                    .collections
                    .iter()
                    .position(|c| c.id == collection.id)
                else {
                    return false;
                };
                catalog.invalidate_queries();
                catalog.collections.remove(at);
                true
            }
            (
                Self::Updated {
                    id,
                    descriptions,
                    removed,
                    added,
                },
                _,
            ) => {
                let (remove, add) = directed(removed, added, dir);
                let add: Vec<_> = add
                    .iter()
                    .copied()
                    .filter(|id| catalog.contains(*id))
                    .collect();
                catalog.invalidate_queries();
                let Some(collection) = catalog.collections.iter_mut().find(|c| &c.id == id) else {
                    return false;
                };
                let mut changed = false;
                if let Some(edit) = descriptions {
                    let (from, to) = edit.values(dir);
                    let mut update = |applied: bool| {
                        changed |= applied;
                    };
                    update(apply_field(&mut collection.name, &from.name, &to.name));
                    update(apply_field(&mut collection.group, &from.group, &to.group));
                    update(apply_field(
                        &mut collection.parent,
                        &from.parent,
                        &to.parent,
                    ));
                    update(apply_field(&mut collection.set, &from.set, &to.set));
                    update(apply_field(&mut collection.smart, &from.smart, &to.smart));
                }
                for id in remove {
                    changed |= collection.members.remove(id);
                }
                for id in add {
                    changed |= collection.members.insert(id);
                }
                changed
            }
        }
    }
}

fn apply_field<T: Clone + PartialEq>(slot: &mut T, from: &T, to: &T) -> bool {
    if slot != from || from == to {
        return false;
    }
    slot.clone_from(to);
    true
}

/// Given removals and additions for redo, invert them for undo.
fn directed<'a, T>(removed: &'a [T], added: &'a [T], dir: Direction) -> (&'a [T], &'a [T]) {
    if dir == Direction::Back {
        (added, removed)
    } else {
        (removed, added)
    }
}

struct Transaction {
    label: &'static str,
    photos: Vec<PhotoEdit>,
    added: Vec<Row>,
    removed: Vec<Row>,
    catalog: CatalogEdit,
    selection: Option<(PhotoId, Selection)>,
}

impl Transaction {
    fn new(label: &'static str) -> Self {
        Self {
            label,
            photos: Vec::new(),
            added: Vec::new(),
            removed: Vec::new(),
            catalog: CatalogEdit::default(),
            selection: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.photos.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.catalog.is_empty()
    }

    fn merge_group(&mut self, mut older: Self) {
        for old in older.photos.drain(..) {
            if let Some(new) = self.photos.iter_mut().find(|new| new.id == old.id) {
                new.fields.merge_text(old.fields);
                if let Some(before) = old.develop {
                    new.develop = match new.develop.take() {
                        Some(after) => Change::between(before.before, after.after).map(Box::new),
                        None => Some(before),
                    };
                }
            } else {
                self.photos.push(old);
            }
        }
        self.photos
            .retain(|p| !p.fields.is_empty() || p.develop.is_some());
        if let Some(before) = older.catalog.labels {
            self.catalog.labels = match self.catalog.labels.take() {
                Some(after) => Change::between(before.before, after.after),
                None => Some(before),
            };
        }
        if let Some(before) = older.catalog.label_override {
            self.catalog.label_override = match self.catalog.label_override.take() {
                Some(after) => Change::between(before.before, after.after),
                None => Some(before),
            };
        }
        if let Some(before) = older.catalog.albums {
            self.catalog.albums = match self.catalog.albums.take() {
                Some(after) => Change::between(before.before, after.after),
                None => Some(before),
            };
        }
    }

    fn record_photo(&mut self, id: PhotoId, before: PhotoBefore, photo: &Photo) {
        let fields = before.fields.diff(Fields::capture(photo));
        let develop = before
            .develop
            .and_then(|before| Change::between(before, DevelopState::capture(photo)))
            .map(Box::new);
        if !fields.is_empty() || develop.is_some() {
            self.photos.push(PhotoEdit {
                id,
                fields,
                develop,
            });
        }
    }
}

pub(crate) struct RemovalBefore {
    rows: Vec<Row>,
    family: Vec<(PhotoId, PhotoBefore)>,
    catalog: CatalogBefore,
    selection: (PhotoId, Selection),
}

impl Laika {
    pub(crate) fn note_develop_edit(&mut self) {
        if SUPPORTED
            && self.auto_sync
            && self.selection.len() > 1
            && self
                .auto_sync_base
                .is_some_and(|(id, _)| id == self.selected)
        {
            if self.undo_log.auto_sync_before.is_none() {
                self.undo_log.auto_sync_before =
                    Some((self.selected, PhotoBefore::capture(self.photo(), true)));
            }
        } else {
            self.undo_log.develop_touched();
        }
    }

    pub(crate) fn take_auto_sync_before(&mut self) -> Option<(PhotoId, PhotoBefore)> {
        self.undo_log.auto_sync_before.take()
    }

    pub(crate) fn catalog_before(&self) -> Option<CatalogBefore> {
        SUPPORTED.then(|| CatalogBefore::capture(&self.catalog))
    }

    pub(crate) fn record_catalog(&mut self, before: Option<CatalogBefore>, label: &'static str) {
        self.record_catalog_and_photos(before, label, [], None);
    }

    pub(crate) fn record_label_names(
        &mut self,
        before: Option<[String; 5]>,
        after: Option<[String; 5]>,
        group: Option<Group>,
    ) {
        // Undo the setting itself. Photo labels and smart rules follow their color slots
        // when the effective names are reapplied, including when the app default changed.
        let mut entry = Transaction::new("label names");
        entry.catalog.label_override = Change::between(before, after);
        self.undo_log.push(entry, group);
    }

    pub(crate) fn record_catalog_and_photos(
        &mut self,
        before: Option<CatalogBefore>,
        label: &'static str,
        photos: impl IntoIterator<Item = (PhotoId, PhotoBefore)>,
        group: Option<Group>,
    ) -> usize {
        if !SUPPORTED {
            return 0;
        }
        let mut entry = Transaction::new(label);
        for (id, before) in photos {
            if self.catalog.contains(id) {
                entry.record_photo(id, before, self.catalog.photo(id));
            }
        }
        let count = entry.photos.len();
        if let Some(before) = before {
            entry.catalog = before.delta(&self.catalog);
        }
        self.undo_log.push(entry, group);
        count
    }

    pub(crate) fn capture_photos(
        &self,
        ids: &[PhotoId],
        develop: bool,
    ) -> Vec<(PhotoId, PhotoBefore)> {
        if !SUPPORTED {
            return Vec::new();
        }
        ids.iter()
            .copied()
            .filter(|&id| self.catalog.contains(id))
            .map(|id| (id, PhotoBefore::capture(self.catalog.photo(id), develop)))
            .collect()
    }

    pub(crate) fn capture_removal(&self, ids: &HashSet<PhotoId>) -> Option<RemovalBefore> {
        let catalog = self.catalog_before()?;
        let rows = ids
            .iter()
            .map(|&id| Row::capture(&self.catalog, id))
            .collect();
        let family = self
            .catalog
            .photos()
            .iter()
            .filter(|p| {
                p.copy_of.is_some_and(|master| ids.contains(&master)) && !ids.contains(&p.id)
            })
            .map(|photo| (photo.id, PhotoBefore::capture(photo, false)))
            .collect();
        Some(RemovalBefore {
            rows,
            family,
            catalog,
            selection: (self.selected, self.selection.clone()),
        })
    }

    pub(crate) fn record_removal(&mut self, before: Option<RemovalBefore>) {
        let Some(before) = before else { return };
        let mut entry = Transaction::new("remove from catalog");
        entry.removed = before.rows;
        entry.catalog = before.catalog.delta(&self.catalog);
        entry.selection = Some(before.selection);
        for (id, before) in before.family {
            entry.record_photo(id, before, self.catalog.photo(id));
        }
        self.undo_log.push(entry, None);
    }

    pub(crate) fn record_added(
        &mut self,
        before: Option<CatalogBefore>,
        ids: &[PhotoId],
        label: &'static str,
    ) {
        let Some(before) = before else { return };
        let mut entry = Transaction::new(label);
        entry.added = ids
            .iter()
            .map(|&id| Row::capture(&self.catalog, id))
            .collect();
        entry.catalog = before.delta(&self.catalog);
        self.undo_log.push(entry, None);
    }

    pub(crate) fn mark_photos(
        &mut self,
        ids: &[PhotoId],
        label: &'static str,
        grouping: Option<Group>,
        cx: &mut Context<Self>,
        edit: impl Fn(&mut Photo),
    ) -> usize {
        let before = self.capture_photos(ids, false);
        for &id in ids {
            if self.catalog.contains(id) {
                edit(self.catalog.photo_mut(id));
                self.dirty.insert(id);
            }
        }
        let count = self.record_catalog_and_photos(None, label, before, grouping);
        self.save_now(cx);
        cx.notify();
        if SUPPORTED { count } else { ids.len() }
    }

    fn undo_domain(&self, dir: Direction) -> Option<Domain> {
        if !self.undo_log.trash_pending.is_empty() {
            return None;
        }
        let library = if dir == Direction::Back {
            !self.undo_log.past.is_empty()
        } else {
            !self.undo_log.future.is_empty()
        };
        let develop = self.has_photos()
            && if dir == Direction::Back {
                self.photo().history_cursor + 1 < self.photo().history.len()
            } else {
                self.photo().history_cursor > 0
            };
        let last = if dir == Direction::Forward {
            self.undo_log
                .redo_order
                .last()
                .copied()
                .unwrap_or(self.undo_log.last)
        } else {
            self.undo_log.last
        };
        match (library, develop, last) {
            (true, true, _) => Some(last),
            (true, false, _) => Some(Domain::Catalog),
            (false, true, _) => Some(Domain::Develop),
            _ => None,
        }
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.undo_domain(Direction::Back).is_some()
    }
    pub(crate) fn can_redo(&self) -> bool {
        self.undo_domain(Direction::Forward).is_some()
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        self.replay(Direction::Back, cx);
    }
    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) {
        self.replay(Direction::Forward, cx);
    }

    fn replay(&mut self, dir: Direction, cx: &mut Context<Self>) {
        if self.undo_log.auto_sync_before.is_some() && self.undo_log.trash_pending.is_empty() {
            self.run_auto_sync(cx);
        }
        self.undo_log.end_text_edit();
        while let Some(domain) = self.undo_domain(dir) {
            match domain {
                Domain::Develop => {
                    let cursor = self.photo().history_cursor;
                    let next = if dir == Direction::Back {
                        cursor + 1
                    } else {
                        cursor - 1
                    };
                    let id = self.selected;
                    let label = self.photo().history
                        [if dir == Direction::Back { cursor } else { next }]
                    .label
                    .clone();
                    self.catalog.photo_mut(id).revert_to(next);
                    self.dirty.insert(id);
                    self.refresh_after_undo(false, cx);
                    self.replayed(domain, dir);
                    let verb = if dir == Direction::Back {
                        "Undid"
                    } else {
                        "Redid"
                    };
                    self.show_notice(format!("{verb}: {label}"), cx);
                    return;
                }
                Domain::Catalog => {
                    let entry = match dir {
                        Direction::Back => self.undo_log.past.pop_back(),
                        Direction::Forward => self.undo_log.future.pop(),
                    }
                    .expect("domain had an entry");
                    if self.replay_catalog(&entry, dir, cx) {
                        match dir {
                            Direction::Back => self.undo_log.future.push(entry),
                            Direction::Forward => self.undo_log.past.push_back(entry),
                        }
                        self.replayed(domain, dir);
                        return;
                    }
                }
            }
        }
        cx.notify();
    }

    fn replayed(&mut self, domain: Domain, dir: Direction) {
        self.undo_log.last = domain;
        if dir == Direction::Back {
            self.undo_log.redo_order.push(domain);
        } else if let Some(index) = self.undo_log.redo_order.iter().rposition(|&d| d == domain) {
            self.undo_log.redo_order.remove(index);
        }
    }

    fn replay_catalog(
        &mut self,
        entry: &Transaction,
        dir: Direction,
        cx: &mut Context<Self>,
    ) -> bool {
        let (remove, restore) = directed(&entry.removed, &entry.added, dir);
        let gone: HashSet<_> = remove
            .iter()
            .map(|row| row.photo.id)
            .filter(|&id| self.catalog.contains(id))
            .collect();
        let mut changed = gone.len();
        if !gone.is_empty() {
            self.catalog.forget_undo_rows(&gone);
            self.queue_removed_rows(&gone, cx);
        }
        for row in restore {
            if !self.catalog.contains(row.photo.id) {
                row.restore(&mut self.catalog);
                self.deleted.remove(&row.photo.id);
                self.dirty.insert(row.photo.id);
                changed += 1;
            }
        }
        let verb = if dir == Direction::Back {
            "Undid"
        } else {
            "Redid"
        };
        let description = format!("{verb}: {}", entry.label);
        let mut images = Vec::new();
        let write_policy = crate::metadata_policy::WritePolicy::for_app(self);
        for edit in &entry.photos {
            if self.catalog.contains(edit.id) {
                let photo = self.catalog.photo_mut(edit.id);
                let capture_before = photo.capture_time;
                if edit.apply(photo, dir, &description) {
                    if matches!(entry.label, crate::capture_editor::EDIT_LABEL | "match GPX track") && photo.capture_time != capture_before {
                        photo.queue_capture_time_sync();
                    }
                    if entry.label == "read file metadata" {
                        // Undo of a read is a catalog edit. Keep the packet we just read on disk,
                        // including with automatic XMP writing enabled.
                        photo.xmp.file_changed = photo.xmp.catalog_digest()
                            != Some(crate::metadata::Managed::of(photo).for_policy(write_policy).digest().as_str());
                    }
                    if edit.develop.is_some() {
                        images.push(edit.id);
                    }
                    self.dirty.insert(edit.id);
                    changed += 1;
                }
            }
        }
        for id in images {
            self.ensure_found(id, cx);
        }
        let meta_changed = entry.catalog.apply(&mut self.catalog, dir);
        if entry.catalog.label_override.is_some() {
            self.update_effective_labels();
        }
        self.catalog_dirty |= meta_changed || !gone.is_empty() || !restore.is_empty();
        if changed == 0 && !meta_changed {
            return false;
        }
        if dir == Direction::Back
            && let Some((selected, selection)) = &entry.selection
            && self.catalog.contains(*selected)
        {
            self.selection = selection.clone();
            self.selected = *selected;
        }
        self.refresh_after_undo(true, cx);
        // A removal can also change the role of some surviving copies. Report the number
        // removed or restored rather than counting those copies again.
        let rows = entry.added.len() + entry.removed.len();
        let count = if rows != 0 { rows } else { changed };
        let note = if count > 0 {
            format!(
                "{description} on {count} photo{}",
                if count == 1 { "" } else { "s" }
            )
        } else {
            description
        };
        self.show_notice(note, cx);
        true
    }

    pub(crate) fn refresh_after_undo(&mut self, catalog_edit: bool, cx: &mut Context<Self>) {
        if catalog_edit {
            // A manual batch already describes each affected photo, even with Auto Sync on.
            self.auto_sync_base = self
                .catalog
                .contains(self.selected)
                .then(|| (self.selected, self.photo().settings));
            self.gallery = None;
            if matches!(&self.source, Source::Collection(id) if self.catalog.collection(id).is_none())
            {
                self.set_source(Source::All, cx);
            }
            let visible = if self.module == crate::app::Module::Album { self.album_tray_order().to_vec() } else { self.visible_photos() };
            if let Some(first) = visible.first().copied() {
                let mut selected = self.selected;
                self.selection.retain_visible(&mut selected, &visible);
                if !visible.contains(&selected) {
                    selected = first;
                    self.selection = Selection::single(first);
                }
                if selected != self.selected {
                    self.activate(selected, cx);
                }
            } else if !self.catalog.contains(self.selected)
                && let Some(first) = self.catalog.photos().first().map(|p| p.id)
            {
                self.select(first, cx);
            }
        }
        if self.has_photos() {
            self.sync_controls(cx);
            self.sync_metadata(cx);
            self.request_develop(cx);
        }
        self.save_ui_state();
        self.save_now(cx);
        cx.notify();
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::imaging::Param;

    #[test]
    fn a_rating_on_three_hundred_photos_is_one_step() {
        let sample = Catalog::sample().photo(0).clone();
        let mut catalog = Catalog::new(
            "Batch",
            (0..300)
                .map(|id| {
                    let mut photo = sample.clone();
                    photo.id = id;
                    photo.rating = (id % 6) as u8;
                    photo
                })
                .collect(),
            Vec::new(),
            1,
        );
        let mut entry = Transaction::new("rating");
        for id in 0..300 {
            let photo = catalog.photo_mut(id);
            let before = PhotoBefore::capture(photo, false);
            photo.rating = 3;
            entry.record_photo(id, before, photo);
        }
        let mut log = UndoLog::default();
        log.push(entry, None);
        assert_eq!(log.past.len(), 1);
        let entry = log.past.pop_back().unwrap();
        assert_eq!(
            entry.photos.len(),
            250,
            "photos already rated three are a no-op"
        );
        assert!(entry.photos.iter().all(|photo| photo.develop.is_none()));
        for change in &entry.photos {
            change.apply(catalog.photo_mut(change.id), Direction::Back, "");
        }
        assert!(
            catalog
                .photos()
                .iter()
                .all(|photo| photo.rating == (photo.id % 6) as u8)
        );
        for change in &entry.photos {
            change.apply(catalog.photo_mut(change.id), Direction::Forward, "");
        }
        assert!(catalog.photos().iter().all(|photo| photo.rating == 3));
    }

    #[test]
    fn flag_label_keyword_title_caption_and_quick_collection_are_independent() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        let cases: [(&str, fn(&mut Photo)); 6] = [
            ("flag", |photo| photo.flag = Flag::Rejected),
            ("label", |photo| photo.label = "Client".into()),
            ("keywords", |photo| photo.keywords.push("favorite".into())),
            ("title", |photo| photo.title = "Title".into()),
            ("caption", |photo| photo.caption = "Caption".into()),
            ("quick collection", |photo| {
                photo.quick_collection = !photo.quick_collection
            }),
        ];
        for (name, apply) in cases {
            let baseline = photo.clone();
            let before = PhotoBefore::capture(photo, false);
            apply(photo);
            let after = photo.clone();
            let mut entry = Transaction::new(name);
            entry.record_photo(0, before, photo);
            photo.set_param(Param::Exposure, 0.75);
            assert!(entry.photos[0].apply(photo, Direction::Back, name));
            assert!(
                Fields::capture(&baseline)
                    .diff(Fields::capture(photo))
                    .is_empty(),
                "{name}"
            );
            assert_eq!(photo.settings.get(Param::Exposure), 0.75);
            assert!(entry.photos[0].apply(photo, Direction::Forward, name));
            assert!(
                Fields::capture(&after)
                    .diff(Fields::capture(photo))
                    .is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn continuous_title_edits_coalesce_and_new_actions_end_the_redo_branch() {
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(0);
        let original = photo.title.clone();
        let mut log = UndoLog::default();
        for value in ["T", "Ti", "Title"] {
            let before = PhotoBefore::capture(photo, false);
            photo.title = value.into();
            let mut entry = Transaction::new("title");
            entry.record_photo(0, before, photo);
            log.push(entry, Some(Group::Metadata(crate::photo_metadata::Field::Title, vec![0])));
        }
        assert_eq!(log.past.len(), 1);
        let entry = log.past.pop_back().unwrap();
        entry.photos[0].apply(photo, Direction::Back, "");
        assert_eq!(photo.title, original);
        log.future.push(entry);
        let before = PhotoBefore::capture(photo, false);
        photo.flag = Flag::Rejected;
        let mut entry = Transaction::new("flag");
        entry.record_photo(0, before, photo);
        log.push(entry, None);
        assert!(log.future.is_empty());
    }

    #[test]
    fn collection_crud_membership_and_label_names_replay_without_replacing_unrelated_data() {
        let mut catalog = Catalog::sample();
        let before = CatalogBefore::capture(&catalog);
        let set = catalog.create_collection("Set", None, true, None);
        let id = catalog.create_collection("Album", Some(&set), false, None);
        let creation = before.delta(&catalog);
        assert!(creation.apply(&mut catalog, Direction::Back));
        assert!(catalog.collection(&set).is_none() && catalog.collection(&id).is_none());
        assert!(creation.apply(&mut catalog, Direction::Forward));
        assert_eq!(
            catalog.collection(&id).unwrap().parent.as_deref(),
            Some(set.as_str())
        );

        let before = CatalogBefore::capture(&catalog);
        catalog.add_to_collection(&id, &[0, 1]);
        let membership = before.delta(&catalog);
        catalog.add_to_collection(&id, &[2]);
        membership.apply(&mut catalog, Direction::Back);
        assert_eq!(catalog.collection(&id).unwrap().members, HashSet::from([2]));
        membership.apply(&mut catalog, Direction::Forward);
        assert_eq!(
            catalog.collection(&id).unwrap().members,
            HashSet::from([0, 1, 2])
        );

        let before = CatalogBefore::capture(&catalog);
        catalog.move_collection(&id, None);
        catalog.rename_collection(&id, "Edits");
        catalog.target = Some(id.clone());
        let names = catalog.label_names.clone();
        catalog.rename_label(0, "Client");
        let edit = before.delta(&catalog);
        edit.apply(&mut catalog, Direction::Back);
        assert_eq!(catalog.collection(&id).unwrap().name, "Album");
        assert_eq!(
            catalog.collection(&id).unwrap().parent.as_deref(),
            Some(set.as_str())
        );
        assert_eq!(catalog.label_names, names);
        edit.apply(&mut catalog, Direction::Forward);
        assert_eq!(catalog.collection(&id).unwrap().name, "Edits");
        assert_eq!(catalog.target.as_ref(), Some(&id));

        let before = CatalogBefore::capture(&catalog);
        catalog.delete_collection(&id);
        let deletion = before.delta(&catalog);
        deletion.apply(&mut catalog, Direction::Back);
        assert_eq!(
            catalog.collection(&id).unwrap().members,
            HashSet::from([0, 1, 2])
        );
        assert_eq!(catalog.target.as_ref(), Some(&id));
        deletion.apply(&mut catalog, Direction::Forward);
        assert!(catalog.collection(&id).is_none());
    }

    #[test]
    fn batch_develop_replays_each_photos_settings_and_keeps_later_edits() {
        let mut catalog = Catalog::sample();
        let mut entry = Transaction::new("sync settings");
        for (id, exposure) in [(0, 0.5), (1, 1.0)] {
            let photo = catalog.photo_mut(id);
            photo.set_param(Param::Exposure, exposure);
            let before = PhotoBefore::capture(photo, true);
            photo.set_param(Param::Exposure, 2.0);
            photo.record("sync", "Sync settings", "");
            entry.record_photo(id, before, photo);
        }
        catalog.photo_mut(1).set_param(Param::Vibrance, 12.0);
        for edit in &entry.photos {
            edit.apply(catalog.photo_mut(edit.id), Direction::Back, "Undid sync");
        }
        assert_eq!(catalog.photo(0).settings.get(Param::Exposure), 0.5);
        assert_eq!(catalog.photo(1).settings.get(Param::Exposure), 1.0);
        assert_eq!(catalog.photo(1).settings.get(Param::Vibrance), 12.0);
        for edit in &entry.photos {
            edit.apply(catalog.photo_mut(edit.id), Direction::Forward, "Redid sync");
        }
        assert_eq!(catalog.photo(0).settings.get(Param::Exposure), 2.0);
        assert_eq!(catalog.photo(1).settings.get(Param::Exposure), 2.0);
        assert_eq!(catalog.photo(1).settings.get(Param::Vibrance), 12.0);
    }

    #[test]
    fn removed_ids_are_reserved_and_trashed_originals_leave_no_restorable_rows() {
        let mut catalog = Catalog::sample();
        let id = catalog.photos().last().unwrap().id;
        let path = PathBuf::from("/photos/original.nef");
        catalog.photo_mut(id).origin = Origin::File { path: path.clone() };
        let row = Row::capture(&catalog, id);
        catalog.forget_undo_rows(&HashSet::from([id]));
        assert!(catalog.next_id() > id);
        let mut log = UndoLog::default();
        let mut removal = Transaction::new("remove from catalog");
        removal.removed.push(row);
        log.push(removal, None);
        log.forget_trashed(&HashSet::new(), &HashSet::from([path]));
        assert!(log.past.is_empty());
    }
}
