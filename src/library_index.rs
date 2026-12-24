//! Shared catalog queries for the grid, strip, and source panels.

use std::{collections::HashMap, rc::Rc};

use crate::app::{Laika, LibraryView, Module, Sort};
use crate::catalog::{PhotoId, Source};
use crate::filter::LibraryFilter;

#[derive(Clone, PartialEq)]
pub(crate) struct CatalogKey {
    generation: u64,
    revision: u64,
    batch: usize,
    subfolders: bool,
    labels: [String; 5],
    // A relative-date rule can change the result without a catalog edit.
    clock: Option<i64>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct QueryKey {
    catalog: CatalogKey,
    source: Source,
    filter: LibraryFilter,
    sort: Sort,
    timeline_day_start: Option<bool>,
    timeline_events: bool,
    stacked: bool,
    similar_revision: u64,
}

impl QueryKey {
    pub(crate) fn revision(&self) -> u64 {
        self.catalog.revision
    }

    pub(crate) fn same_view(&self, other: &Self) -> bool {
        let mut previous = self.clone();
        previous.catalog.revision = other.catalog.revision;
        previous == *other
    }
}

#[derive(Default)]
pub(crate) struct LibraryIndex {
    order: Option<(QueryKey, Rc<[PhotoId]>)>,
    timeline_order: Option<Rc<[PhotoId]>>,
    pub(crate) stack_tiles: HashMap<PhotoId, crate::stacks::StackTile>,
    counts: Option<(CatalogKey, HashMap<Source, (Option<i64>, usize)>)>,
    rejected: Option<(CatalogKey, Source, bool)>,
    named_folders: Option<(CatalogKey, Rc<[(String, usize)]>)>,
    selection: Option<Selected>,
}

struct Selected {
    visible: Rc<[PhotoId]>,
    revision: u64,
    active: PhotoId,
    ids: Rc<[PhotoId]>,
}

impl Laika {
    fn catalog_query_key(&self, clock: Option<i64>) -> CatalogKey {
        CatalogKey {
            generation: self.generation,
            revision: self.catalog.revision(),
            batch: self.catalog.next_batch,
            subfolders: self.catalog.subfolders,
            labels: self.catalog.label_names.clone(),
            clock,
        }
    }

    pub(crate) fn library_query(&self) -> QueryKey {
        QueryKey {
            catalog: self.catalog_query_key(self.catalog.source_clock(&self.source)),
            source: self.source.clone(),
            filter: self.filter.clone(),
            sort: self.sort,
            timeline_day_start: (self.module == Module::Library && self.library_view == LibraryView::Timeline)
                .then_some(self.timeline_starts_at_four),
            timeline_events: self.in_timeline_events(),
            stacked: self.stack_view(),
            similar_revision: if self.source == Source::Similar { self.catalog.similar_revision } else { 0 },
        }
    }

    /// A shared snapshot of the filtered order. A scroll frame does not scan or sort the catalog.
    pub(crate) fn visible_order(&self) -> Rc<[PhotoId]> {
        let key = self.library_query();
        let mut index = self.library_index.borrow_mut();
        if let Some((previous, order)) = &index.order
            && previous == &key
        {
            return order.clone();
        }
        if let Some((previous, order)) = &index.order
            && let Some(starts_at_four) = key.timeline_day_start
            && !key.timeline_events
            && previous.same_view(&key)
            && let Some(updated) = self.update_timeline_order(index.timeline_order.as_ref().unwrap_or(order), previous.revision(), starts_at_four)
        {
            let updated = if Rc::ptr_eq(index.timeline_order.as_ref().unwrap_or(order), &updated) {
                order.clone()
            } else if index.timeline_order.is_some() {
                let (projected, tiles) = self.catalog.stacks.project_within(updated.to_vec(), |_| None);
                index.timeline_order = Some(updated);
                index.stack_tiles = tiles;
                projected.into()
            } else {
                updated
            };
            index.order = Some((key, updated.clone()));
            return updated;
        }
        let ids = self.order_before_stacks(&key);
        index.timeline_order = (key.stacked && key.timeline_day_start.is_some() && !self.catalog.stacks.is_empty())
            .then(|| Rc::from(ids.as_slice()));
        let (ids, tiles) = if key.stacked {
            let events = key.timeline_events.then(|| self.timeline_event_index());
            self.catalog.stacks.project_within(ids, |id| events.as_ref().and_then(|events| events.index(id)))
        } else { (ids, HashMap::new()) };
        let order: Rc<[_]> = ids.into();
        index.stack_tiles = tiles;
        index.order = Some((key, order.clone()));
        order
    }

    /// The current Library query before collapsed stacks hide their members.
    pub(crate) fn order_before_stacks(&self, key: &QueryKey) -> Vec<PhotoId> {
        let matches = self.filter.matcher(&self.catalog.label_names);
        if key.source == Source::Similar && key.timeline_day_start.is_none() {
            return self.catalog.similar.iter().copied()
                .filter(|&id| self.catalog.contains(id) && matches(self.catalog.photo(id)))
                .collect();
        }
        let in_source = self.catalog.matcher(&self.source);
        let mut photos: Vec<_> = self
            .catalog
            .photos()
            .iter()
            .filter(|photo| in_source(photo) && matches(photo))
            .collect();
        let events = key.timeline_events.then(|| self.timeline_event_index());
        if let Some(events) = &events {
            photos.sort_unstable_by_key(|photo| std::cmp::Reverse((
                events.index(photo.id), photo.capture_time.map(crate::capture_time::CaptureTime::order_seconds), photo.id,
            )));
        } else if let Some(starts_at_four) = key.timeline_day_start {
            photos.sort_by_cached_key(|photo| crate::timeline::sort_key(photo, starts_at_four));
        } else if key.sort == Sort::Rating {
            photos.sort_unstable_by_key(|p| (std::cmp::Reverse(p.rating), p.id));
        } else {
            // Versions stay together, master first, at the position of their first version.
            let families = self.catalog.families();
            let family = |p: &crate::catalog::Photo| {
                (
                    families.get(&p.master_id()).copied().unwrap_or(p.id),
                    p.is_virtual_copy(),
                    p.id,
                )
            };
            match key.sort {
                Sort::CaptureTime => photos.sort_unstable_by_key(|p| (p.capture_time.is_none(), p.captured_at, family(p))),
                Sort::FileName => photos.sort_unstable_by(|a, b| {
                    a.name.cmp(&b.name).then_with(|| family(a).cmp(&family(b)))
                }),
                Sort::Rating => unreachable!("rating was sorted above"),
            }
        }
        photos.into_iter().map(|p| p.id).collect()
    }

    fn update_timeline_order(&self, order: &Rc<[PhotoId]>, revision: u64, four: bool) -> Option<Rc<[PhotoId]>> {
        use crate::timeline::{capture_key, sort_key};

        let mut old = HashMap::new();
        for change in self.catalog.photo_changes_since(revision)? {
            old.entry(change.id).or_insert_with(|| capture_key(change.id, change.capture_time, change.captured_at, four));
        }
        let previous = |id| old.get(&id).copied().unwrap_or_else(|| sort_key(self.catalog.photo(id), four));
        let source = self.catalog.matcher(&self.source);
        let filter = self.filter.matcher(&self.catalog.label_names);
        let mut remove = Vec::new();
        let mut insert = Vec::new();
        for (&id, &old_key) in &old {
            let photo = self.catalog.photo(id);
            let before = order.binary_search_by_key(&old_key, |&id| previous(id)).ok();
            let after = (source(photo) && filter(photo)).then_some(sort_key(photo, four));
            if before.is_some() && after == Some(old_key) {
                continue;
            }
            remove.extend(before);
            insert.extend(after.map(|key| (id, key)));
        }
        if remove.is_empty() && insert.is_empty() {
            return Some(order.clone());
        }
        let mut ids = order.to_vec();
        remove.sort_unstable();
        for index in remove.into_iter().rev() {
            ids.remove(index);
        }
        for (id, key) in insert {
            let index = ids.partition_point(|&other| sort_key(self.catalog.photo(other), four) < key);
            ids.insert(index, id);
        }
        Some(ids.into())
    }

    /// Header actions can select matching photos represented by a collapsed stack cover.
    pub(crate) fn selectable_order(&self) -> Rc<[PhotoId]> {
        if self.module == Module::Album {
            return self.album_tray_order();
        }
        let order = self.visible_order();
        self.library_index.borrow().timeline_order.clone().unwrap_or(order)
    }

    pub(crate) fn stack_tile(&self, id: PhotoId) -> Option<crate::stacks::StackTile> {
        self.visible_order();
        self.library_index.borrow().stack_tiles.get(&id).copied()
    }

    pub(crate) fn source_count(&self, source: &Source) -> usize {
        if *source == Source::Similar {
            return self.catalog.count(source);
        }
        let key = self.catalog_query_key(self.catalog.source_clock(source));
        let mut index = self.library_index.borrow_mut();
        // Smart counts expire with the rules' clock without discarding the other sources' counts.
        let (previous, counts) = index
            .counts
            .get_or_insert_with(|| (self.catalog_query_key(None), HashMap::new()));
        let mut stable = key;
        let clock = stable.clock.take();
        if *previous != stable {
            *previous = stable;
            counts.clear();
        }
        if let Some(&(at, count)) = counts.get(source)
            && at == clock
        {
            return count;
        }
        let count = self.catalog.count(source);
        counts.insert(source.clone(), (clock, count));
        count
    }

    pub(crate) fn named_folders(&self) -> Rc<[(String, usize)]> {
        let key = self.catalog_query_key(None);
        let mut index = self.library_index.borrow_mut();
        if let Some((previous, folders)) = &index.named_folders
            && previous == &key
        {
            return folders.clone();
        }
        let folders: Rc<[_]> = self.catalog.named_folders().into();
        index.named_folders = Some((key, folders.clone()));
        folders
    }

    pub(crate) fn has_rejected_in_source(&self) -> bool {
        let key = self.catalog_query_key(self.catalog.source_clock(&self.source));
        let mut index = self.library_index.borrow_mut();
        if let Some((previous, source, rejected)) = &index.rejected
            && *previous == key
            && *source == self.source
        {
            return *rejected;
        }
        let rejected = self.rejected_ids_in_source().next().is_some();
        index.rejected = Some((key, self.source.clone(), rejected));
        rejected
    }

    /// Every visible cell can share the drag payload, even after Select All.
    pub(crate) fn selected_order(&self) -> Rc<[PhotoId]> {
        if self.selection.len() < 2 {
            return Rc::from([self.selected]);
        }
        let visible = self.selectable_order();
        let revision = self.selection.revision();
        let active = self.selected;
        let mut index = self.library_index.borrow_mut();
        if let Some(selection) = &index.selection
            && Rc::ptr_eq(&selection.visible, &visible)
            && selection.revision == revision
            && selection.active == active
        {
            return selection.ids.clone();
        }
        let mut ids = self.selection.ordered(&visible);
        if !ids.contains(&active) {
            ids.push(active);
        }
        let ids: Rc<[_]> = ids.into();
        index.selection = Some(Selected {
            visible,
            revision,
            active,
            ids: ids.clone(),
        });
        ids
    }

    pub(crate) fn selected_count(&self) -> usize {
        if self.selection.len() < 2 {
            1
        } else {
            self.selected_order().len()
        }
    }
}
