//! Timeline navigation over the catalogue's local capture dates.

mod events;
mod book;
mod layout;
mod scrubber;

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use chrono::{Datelike, NaiveDate};
use gpui_pre::{
    AnyElement, AppContext, Bounds, ClickEvent, Context, DispatchPhase, Div, Entity, FontWeight,
    HitboxBehavior, IntoElement, ListOffset, MouseButton, MouseDownEvent, ObjectFit,
    PinchEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, Stateful, Subscription, TouchPhase,
    Window, canvas, div, img, list, prelude::*, px,
};
use mkit::button::{self, Button, Size, Variant};
use mkit::context_menu::MenuItem;
use mkit::empty_state::EmptyState;
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};

use crate::app::Laika;
use crate::assets::Icon;
use crate::capture_time::CaptureTime;
use crate::catalog::{Photo, PhotoId};
use crate::develop::toggler;
use crate::history::{Ask, MenuTarget};
use crate::host;
use crate::library_index::QueryKey;
use crate::stacks::{StackTile, stack_count_badge};
use crate::ui::{self, icon, palette, theme};

use layout::{Counts, Frame, Geometry, Item, Layout, Month, MonthTile, Period, Place, StripTile, month};
use book::{Book, Calendar};
use events::{Edit, EventIndex};
pub(crate) use events::EventSettings;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
use scrubber::{Archive, Scrubber};
pub(crate) use scrubber::Travel;

type VisibleThumbs = Rc<RefCell<Vec<PhotoId>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Level {
    Years,
    Months,
    #[default]
    Days,
}

impl Level {
    const ALL: [Self; 3] = [Self::Years, Self::Months, Self::Days];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Years => "years",
            Self::Months => "months",
            Self::Days => "days",
        }
    }

    pub(crate) fn read(value: Option<&str>) -> Self {
        Self::ALL.into_iter().find(|level| Some(level.id()) == value).unwrap_or_default()
    }

    fn step(self, closer: bool) -> Self {
        match (self, closer) {
            (Self::Years, true) | (Self::Days, false) => Self::Months,
            (Self::Months, true) => Self::Days,
            (Self::Months, false) => Self::Years,
            _ => self,
        }
    }
}

#[derive(Clone, Copy)]
struct Anchor {
    place: Place,
    /// Absolute pointer y and the relative point within its row. A drill opens a heading.
    pixel: Option<(f32, f32)>,
}

pub(crate) struct Navigation {
    pub(crate) level: Level,
    pub(crate) events: bool,
    pub(crate) collapsed: Rc<BTreeSet<String>>,
    header_anchor: Option<(u64, String)>,
    control: Entity<SegmentedControl>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pending: Option<Anchor>,
    previous_zoom: Option<(Option<Point<Pixels>>, Place)>,
    calendar_month: Option<Month>,
    pinch: f32,
    wheel: f32,
    event_cache: RefCell<Option<((u64, u64, bool), Rc<EventIndex>)>>,
    event_frames: Option<(QueryKey, Vec<Frame>, Rc<Archive>)>,
    calendar: Calendar,
    scrubber: Scrubber,
}

impl Navigation {
    pub(crate) fn new(cx: &mut Context<Laika>) -> (Self, Subscription) {
        let control = cx.new(|_| SegmentedControl::controlled(
            "Timeline scale",
            vec![Segment::new("years", "Years"), Segment::new("months", "Months"), Segment::new("days", "Days")],
            Some(Level::Days.id().into()),
        ));
        let subscription = cx.subscribe(&control, |app, _, event: &segmented_control::ValueChanged, cx| {
            app.zoom_timeline_to(Level::read(event.0.as_deref()), None, cx);
        });
        (Self {
            level: Level::Days, events: false, collapsed: Rc::default(), header_anchor: None,
            control, bounds: Rc::default(), pending: None, previous_zoom: None,
            calendar_month: None, pinch: 0.0, wheel: 0.0, event_cache: RefCell::default(), scrubber: Scrubber::new(cx),
            event_frames: None, calendar: Calendar::default(),
        }, subscription)
    }

    pub(crate) fn restore(&mut self, value: Option<&str>, cx: &mut Context<Laika>) {
        self.level = Level::read(value);
        self.pending = None;
        self.bounds.set(None);
        self.event_cache.get_mut().take();
        self.event_frames = None;
        self.calendar = Calendar::default();
        self.clear_scrubber();
        self.header_anchor = None;
        self.scrolled();
        self.sync(cx);
    }

    fn sync(&self, cx: &mut Context<Laika>) {
        self.control.update(cx, |control, cx| control.set_value(Some(self.level.id().into()), cx));
    }

    pub(crate) fn clear_scrubber(&mut self) {
        self.scrubber.reset();
    }

    pub(crate) fn scrolled(&mut self) {
        self.scrubber.scrolled();
        self.previous_zoom = None;
        self.calendar_month = None;
        self.wheel = 0.0;
    }
}

pub struct TimelineModel {
    query: QueryKey,
    geometry: Geometry,
    level: Level,
    collapsed: Rc<BTreeSet<String>>,
    layout: Rc<Book>,
    archive: Rc<Archive>,
}

impl TimelineModel {
    #[cfg(test)]
    pub(crate) fn row_day(&self, row: usize) -> Option<NaiveDate> {
        self.layout.place(row, 0.0).day
    }

    #[cfg(test)]
    pub(crate) fn day_headers(&self) -> Vec<Option<NaiveDate>> {
        self.layout.headers.iter().filter_map(|&row| match self.layout.item(row) {
            Item::Header { period: Period::Day(day), .. } => Some(*day),
            _ => None,
        }).collect()
    }

    #[cfg(test)]
    pub(crate) fn header_counts(&self, id: &str) -> Option<(usize, usize, usize, usize)> {
        let Item::Header { counts, .. } = self.layout.item(*self.layout.sections.get(id)?) else { return None };
        Some((counts.total, counts.picked, counts.rejected, counts.unrated))
    }
}

pub(crate) fn sort_key(photo: &Photo, starts_at_four: bool) -> Reverse<(Option<NaiveDate>, i64, PhotoId)> {
    capture_key(photo.id, photo.capture_time, photo.captured_at, starts_at_four)
}

pub(crate) fn capture_key(id: PhotoId, time: Option<CaptureTime>, at: i64, four: bool) -> Reverse<(Option<NaiveDate>, i64, PhotoId)> {
    Reverse((time.map(|time| time.day(four)), at, id))
}

impl Laika {
    pub(crate) fn timeline_item_for_photo(&self, id: PhotoId) -> Option<usize> {
        self.timeline.as_ref()?.layout.photo_row(id, self.timeline_nav.calendar.day_of(id))
    }

    pub(crate) fn in_timeline_events(&self) -> bool {
        self.module == crate::app::Module::Library && self.library_view == crate::app::LibraryView::Timeline
            && self.timeline_nav.level == Level::Days && self.timeline_nav.events
    }

    pub(crate) fn timeline_event_index(&self) -> Rc<EventIndex> {
        let key = (self.generation, self.catalog.revision(), self.timeline_starts_at_four);
        let mut cache = self.timeline_nav.event_cache.borrow_mut();
        if let Some((previous, index)) = &*cache && *previous == key {
            return index.clone();
        }
        let index = Rc::new(EventIndex::new(&self.catalog, self.timeline_starts_at_four));
        *cache = Some((key, index.clone()));
        index
    }

    pub fn timeline_columns(&self) -> usize {
        self.columns + 2
    }

    pub(crate) fn step_timeline_zoom(&mut self, closer: bool, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.zoom_timeline_to(self.timeline_nav.level.step(closer), at, cx);
    }

    fn zoom_timeline_to(&mut self, level: Level, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.timeline_nav.level == level {
            return;
        }
        let at = at.filter(|at| self.timeline_nav.bounds.get().is_some_and(|bounds| bounds.contains(at)));
        let mut anchor = self.timeline_anchor(at);
        if let Some(anchor) = &mut anchor {
            if let Some((previous, place)) = self.timeline_nav.previous_zoom
                && at.is_none_or(|at| previous.is_some_and(|previous| {
                    (previous.x - at.x).as_f32().abs() < 12.0 && (previous.y - at.y).as_f32().abs() < 12.0
                }))
            {
                anchor.place = place;
            }
            self.timeline_nav.previous_zoom = Some((at, anchor.place));
        } else {
            self.timeline_nav.previous_zoom = None;
        }
        self.show_timeline_level(level, anchor, cx);
    }

    fn drill_timeline(&mut self, level: Level, place: Place, cx: &mut Context<Self>) {
        self.timeline_nav.previous_zoom = None;
        if level == Level::Days {
            self.timeline_nav.events = false;
        }
        self.select(place.photo, cx);
        self.show_timeline_level(level, Some(Anchor { place, pixel: None }), cx);
    }

    fn show_timeline_level(&mut self, level: Level, anchor: Option<Anchor>, cx: &mut Context<Self>) {
        self.timeline_nav.level = level;
        self.timeline_nav.scrubber.scrolled();
        self.timeline_nav.pending = anchor;
        self.timeline_nav.calendar_month = if level == Level::Months { anchor.and_then(|anchor| anchor.place.day.map(month)) } else { None };
        self.timeline_nav.sync(cx);
        self.save_ui_state();
        cx.notify();
    }

    fn timeline_anchor(&self, at: Option<Point<Pixels>>) -> Option<Anchor> {
        let model = self.timeline.as_ref()?;
        let bounds = self.timeline_nav.bounds.get()?;
        let offset = self.timeline_list.logical_scroll_top();
        let top = model.layout.top(offset.item_ix.min(model.layout.len())) + offset.offset_in_item.as_f32();
        let (x, y) = at.map_or((0.0, 0.0), |at| ((at.x - bounds.left()).as_f32(), (at.y - bounds.top()).as_f32()));
        let (index, offset) = model.layout.position(top + y);
        let place = model.layout.place(index, x);
        let fraction = (offset / model.geometry.height(model.layout.item(index))).clamp(0.0, 1.0);
        Some(Anchor { place, pixel: Some((bounds.top().as_f32() + y, fraction)) })
    }

    #[cfg(test)]
    pub(crate) fn timeline_date_at(&self, point: Point<Pixels>) -> Option<NaiveDate> {
        self.timeline_anchor(Some(point))?.place.day
    }

    fn timeline_model(&mut self, visible: Rc<[PhotoId]>, geometry: Geometry) -> &TimelineModel {
        let level = self.timeline_nav.level;
        let starts_at_four = self.timeline_starts_at_four;
        let in_events = self.in_timeline_events();
        let query = self.library_query();
        let collapsed = self.timeline_nav.collapsed.clone();
        let model_matches = self.timeline.as_ref().is_some_and(|model| {
            model.query == query && model.geometry == geometry && model.level == level && Rc::ptr_eq(&model.collapsed, &collapsed)
        });
        if !model_matches {
            let previous = self.timeline.as_ref().map(|model| model.geometry.calendar(model.level)).unwrap_or_default();
            let old_bounds = self.timeline_nav.bounds.get();
            let pending = self.timeline_nav.pending.take();
            let fallback = (!self.reveal_pending).then(|| self.timeline_anchor(None)).flatten();
            let (layout, archive) = if in_events {
                if self.timeline_nav.event_frames.as_ref().is_none_or(|(key, _, _)| *key != query) {
                    let frames = self.timeline_frames(&visible, true);
                    let archive = Rc::new(Archive::new(&frames));
                    self.timeline_nav.event_frames = Some((query.clone(), frames, archive));
                }
                let (_, frames, archive) = self.timeline_nav.event_frames.as_ref().unwrap();
                let events = self.timeline_event_index();
                (Book::events(geometry, Layout::new(frames, level, geometry, Some(&events), &collapsed)), archive.clone())
            } else {
                if self.timeline_nav.calendar.query.as_ref() != Some(&query) {
                    if let Some(previous) = &self.timeline_nav.calendar.query
                        && previous.same_view(&query)
                        && let Some(changes) = self.catalog.photo_changes_since(previous.revision())
                    {
                        let changes: Vec<_> = changes.collect();
                        if Rc::ptr_eq(&self.timeline_nav.calendar.order, &visible) {
                            let index = self.library_index.borrow();
                            self.timeline_nav.calendar.refresh_frames(query.clone(), &self.catalog, &index.stack_tiles, &changes);
                        } else if changes.iter().all(|change| self.catalog.stacks.containing(change.id).is_none()) {
                            let order = self.selectable_order();
                            let index = self.library_index.borrow();
                            let calendar = &mut self.timeline_nav.calendar;
                            calendar.move_frames(&self.catalog, &order, starts_at_four, &index.stack_tiles, &changes);
                            calendar.order = visible;
                            calendar.query = Some(query.clone());
                        } else {
                            let frames = self.timeline_frames(&visible, false);
                            self.timeline_nav.calendar.replace(query.clone(), visible, frames);
                        }
                    } else {
                        let frames = self.timeline_frames(&visible, false);
                        self.timeline_nav.calendar.replace(query.clone(), visible, frames);
                    }
                }
                (self.timeline_nav.calendar.layout(level, geometry, &collapsed), self.timeline_nav.calendar.archive())
            };
            let changed = if let Some(model) = &self.timeline && model.geometry == geometry && model.level == level {
                layout.changed_rows(&model.layout).is_some_and(|(rows, count)| {
                    self.timeline_list.splice(rows, count);
                    true
                })
            } else {
                self.timeline_list.reset(layout.len());
                true
            };
            if let Some(anchor) = pending.or(fallback.filter(|_| changed)) {
                let calendar_shift = geometry.calendar(level) - previous;
                self.position_timeline(&layout, anchor, old_bounds, calendar_shift);
                if pending.is_some() {
                    self.reveal_pending = false;
                }
            }
            self.timeline = Some(TimelineModel {
                query, geometry, level, collapsed, layout: Rc::new(layout), archive,
            });
        } else if let Some(anchor) = self.timeline_nav.pending.take() {
            let model = self.timeline.as_ref().unwrap();
            self.position_timeline(&model.layout, anchor, self.timeline_nav.bounds.get(), 0.0);
            self.reveal_pending = false;
        }
        self.timeline.as_ref().expect("Timeline layout built")
    }

    fn timeline_frames(&self, visible: &[PhotoId], events: bool) -> Vec<Frame> {
        let selectable = self.selectable_order();
        let index = self.library_index.borrow();
        let mut hidden = HashMap::<_, Vec<_>>::new();
        if !index.stack_tiles.is_empty() {
            for &id in selectable.iter() {
                if let Some(tile) = index.stack_tiles.get(&id) && !tile.expanded && id != tile.cover {
                    hidden.entry(tile.cover).or_default().push(id);
                }
            }
        }
        visible.iter().map(|&id| {
            let stack = index.stack_tiles.get(&id).copied();
            let cover = stack.filter(|_| !events).map_or(id, |tile| tile.cover);
            let day = self.catalog.photo(cover).capture_time.map(|time| time.day(self.timeline_starts_at_four));
            frame(self.catalog.photo(id), day, hidden.remove(&id).map(Rc::from), stack, &self.catalog)
        }).collect()
    }

    fn position_timeline(&self, layout: &Book, anchor: Anchor, bounds: Option<Bounds<Pixels>>, shift: f32) {
        let row = if anchor.pixel.is_none() { layout.drill_row(anchor.place) }
            else { layout.row(anchor.place, self.timeline_nav.calendar.day_of(anchor.place.photo)) };
        let Some(row) = row else { return };
        let scroll = if let (Some((y, fraction)), Some(bounds)) = (anchor.pixel, bounds) {
            let position_in_view = (y - bounds.top().as_f32() - shift).max(0.0);
            let height = bounds.size.height.as_f32() - shift;
            layout.anchor_scroll(row, position_in_view, fraction, height)
        } else { layout.top(row) };
        let (item_ix, offset) = layout.position(scroll);
        self.timeline_list.scroll_to(ListOffset { item_ix, offset_in_item: px(offset) });
    }

    #[cfg(test)]
    pub(crate) fn measure_timeline(&mut self, level: Level, window: &Window, cx: &mut Context<Self>) -> std::time::Duration {
        self.zoom_timeline_to(level, None, cx);
        let left = self.workspace_widths(window).0;
        let geometry = self.timeline_geometry(window, left, cx);
        let began = std::time::Instant::now();
        let visible = self.visible_order();
        self.timeline_model(visible, geometry);
        began.elapsed()
    }

    #[cfg(test)]
    pub(crate) fn measure_timeline_edit(&mut self, id: PhotoId, edit: impl FnOnce(&mut Photo)) -> (std::time::Duration, usize) {
        let previous = self.timeline.as_ref().unwrap();
        let geometry = previous.geometry;
        let previous = previous.layout.clone();
        let began = std::time::Instant::now();
        edit(self.catalog.photo_mut(id));
        let visible = self.visible_order();
        let layout = self.timeline_model(visible, geometry).layout.clone();
        (began.elapsed(), layout.rebuilt_sections(&previous))
    }

    #[cfg(test)]
    pub(crate) fn visible_timeline_thumbnails(&self) -> HashSet<PhotoId> {
        let model = self.timeline.as_ref().unwrap();
        let bounds = self.timeline_list.viewport_bounds();
        let first = self.timeline_list.logical_scroll_top().item_ix;
        (first..model.layout.len()).take_while(|&row| {
            self.timeline_list.bounds_for_item(row).is_some_and(|item| item.intersects(&bounds))
        }).flat_map(|row| match model.layout.item(row) {
            Item::Row { ids } => ids.clone(),
            Item::MonthTiles(tiles) => tiles.iter().map(|tile| tile.cover.photo).collect(),
            Item::Strip { photos, .. } => photos.iter().map(|tile| tile.photo).collect(),
            Item::Header { period: Period::Event { key, .. }, .. } => vec![*key],
            Item::Header { .. } => Vec::new(),
        }).collect()
    }

    fn toggle_timeline_events(&mut self, cx: &mut Context<Self>) {
        self.timeline_nav.events = !self.in_timeline_events();
        if self.timeline_nav.level != Level::Days {
            self.zoom_timeline_to(Level::Days, None, cx);
        } else {
            self.timeline_nav.scrolled();
            self.save_ui_state();
            cx.notify();
        }
    }

    fn select_timeline_header(&mut self, id: &str, extend: bool, cx: &mut Context<Self>) -> bool {
        let Some(model) = &self.timeline else { return false };
        let layout = &model.layout;
        let Some(&target) = layout.sections.get(id) else { return false };
        let Item::Header { first, .. } = *layout.item(target) else { return false };
        let anchor = extend.then(|| {
            self.timeline_nav.header_anchor.as_ref()
                .filter(|(revision, _)| *revision == self.selection.revision())
                .and_then(|(_, id)| layout.sections.get(id).copied())
                .or_else(|| self.timeline_item_for_photo(self.selected).map(|ix| layout.header(ix)))
        }).flatten().unwrap_or(target);
        let Item::Header { period: origin, .. } = *layout.item(anchor) else { return false };
        if !self.catalog.contains(first.photo) {
            return false;
        }
        self.selection = crate::selection::Selection::from_photos(
            layout.photos_between(anchor.min(target), anchor.max(target)).filter(|&id| self.catalog.contains(id)),
        );
        self.timeline_nav.header_anchor = Some((self.selection.revision(), origin.id()));
        self.activate(first.photo, cx);
        true
    }

    fn timeline_header_details(&self, id: &str) -> Option<(Period, &[PhotoId], bool)> {
        if self.module != crate::app::Module::Library || self.library_view != crate::app::LibraryView::Timeline {
            return None;
        }
        let layout = &self.timeline.as_ref()?.layout;
        let row = *layout.sections.get(id)?;
        let Item::Header { period, collapsed, .. } = *layout.item(row) else { return None };
        Some((period, layout.photos(row), collapsed))
    }

    pub(crate) fn timeline_header_menu(&self, id: &str, at: PhotoId) -> Vec<MenuItem> {
        let Some((period, photos, collapsed)) = self.timeline_header_details(id) else { return Vec::new() };
        let mut items = vec![
            MenuItem::new("header-select", "Select"),
            MenuItem::new("header-collapse", if collapsed { "Expand" } else { "Collapse" }),
            MenuItem::new("header-collection", "New Collection from…"),
            MenuItem::new("header-export", "Export…").disabled(!crate::export::OFFERED),
            MenuItem::new("header-develop", "Develop first").disabled(
                !photos.iter().any(|&id| self.catalog.contains(id) && self.catalog.photo(id).exif.video.is_none()),
            ),
        ];
        if let Period::Event { id, .. } = period {
            items.extend(self.timeline_event_menu(id, at));
            if crate::map::SUPPORTED { items.push(MenuItem::new("header-suggest-places", "Suggest Locations for Event…")); }
        }
        if crate::stacks::SUPPORTED && period != Period::Day(None) {
            items.push(MenuItem::new("header-auto-stack", "Auto-Stack by Capture Time…").disabled(photos.len() < 2));
        }
        items
    }

    pub(crate) fn timeline_header_action(&mut self, id: &str, at: PhotoId, item: &str, cx: &mut Context<Self>) {
        let Some((period, photos, collapsed)) = self.timeline_header_details(id) else { return };
        match item {
            "header-select" => { self.select_timeline_header(id, false, cx); }
            "header-collapse" => {
                let state = Rc::make_mut(&mut self.timeline_nav.collapsed);
                if collapsed { state.remove(id); } else { state.insert(id.to_string()); }
                self.save_ui_state();
                cx.notify();
            }
            "header-collection" => self.new_collection_from_photos(self.timeline_heading_label(period), photos.to_vec(), cx),
            "header-export" => {
                if self.select_timeline_header(id, false, cx) {
                    self.export(cx);
                }
            }
            "header-develop" => {
                if let Some(first) = photos.iter().copied().find(|&id| self.catalog.contains(id) && self.catalog.photo(id).exif.video.is_none()) {
                    self.select(first, cx);
                    self.set_module(crate::app::Module::Develop, cx);
                }
            }
            "header-auto-stack" if crate::stacks::SUPPORTED => {
                self.ask_stack_section(self.timeline_heading_label(period), photos.to_vec(), cx);
            }
            "header-suggest-places" if crate::map::SUPPORTED => self.suggest_locations_for(&photos.to_vec(), cx),
            item if item.starts_with("event-") => {
                if let Period::Event { id, .. } = period {
                    self.timeline_event_action(id, at, item, cx);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn timeline_event_menu(&self, id: PhotoId, at: PhotoId) -> Vec<MenuItem> {
        let index = self.timeline_event_index();
        let Some((position, event)) = index.for_photo(id) else { return Vec::new() };
        let same_event = index.index(at) == Some(position);
        let mut items = vec![
            MenuItem::new("event-rename", "Rename event…"),
            MenuItem::new("event-key", "Set photo as event cover").disabled(!same_event || event.has_key(at)),
            MenuItem::new("event-split", "Split event before this photo").disabled(!same_event || !event.can_split(at)),
        ];
        if position > 0 {
            items.push(MenuItem::new("event-merge-older", format!("Merge with older event · {}", index.event(position - 1).title_in(self.prefs.region().order))));
        }
        if position + 1 < index.len() {
            items.push(MenuItem::new("event-merge-newer", format!("Merge with newer event · {}", index.event(position + 1).title_in(self.prefs.region().order))));
        }
        items
    }

    pub(crate) fn timeline_event_action(&mut self, id: PhotoId, at: PhotoId, item: &str, cx: &mut Context<Self>) {
        let index = self.timeline_event_index();
        let Some((position, event)) = index.for_photo(id) else { return };
        match item {
            "event-rename" => self.open_history_dialog(Ask::RenameEvent(id), event.title_in(self.prefs.region().order), cx),
            "event-key" if index.index(at) == Some(position) => self.edit_timeline_event(at, Edit::Key, "set event cover", cx),
            "event-split" if index.index(at) == Some(position) => self.edit_timeline_event(at, Edit::Split, "split event", cx),
            "event-merge-older" => self.edit_timeline_event(id, Edit::Merge { newer: false }, "merge events", cx),
            "event-merge-newer" => self.edit_timeline_event(id, Edit::Merge { newer: true }, "merge events", cx),
            _ => {}
        }
    }

    pub(crate) fn rename_timeline_event(&mut self, id: PhotoId, title: String, cx: &mut Context<Self>) {
        if self.timeline_event_index().for_photo(id)
            .is_some_and(|(_, event)| event.title_in(self.prefs.region().order) == title)
        {
            return;
        }
        self.edit_timeline_event(id, Edit::Rename(title), "rename event", cx);
    }

    pub(crate) fn set_timeline_event_gap(&mut self, minutes: u32, cx: &mut Context<Self>) {
        if minutes > 0 && minutes != self.catalog.timeline_events.gap() {
            let before = self.catalog_before();
            self.catalog.timeline_events.set_gap(minutes);
            self.save_timeline_edit(before, "change event gap", cx);
        }
    }

    fn edit_timeline_event(&mut self, id: PhotoId, edit: Edit, label: &'static str, cx: &mut Context<Self>) {
        let index = self.timeline_event_index();
        let before = self.catalog_before();
        if self.catalog.timeline_events.edit(&index, id, edit) {
            self.save_timeline_edit(before, label, cx);
        }
    }

    fn save_timeline_edit(&mut self, before: Option<crate::undo::CatalogBefore>, label: &'static str, cx: &mut Context<Self>) {
        self.catalog.invalidate_queries();
        self.record_catalog(before, label);
        self.catalog_dirty = true;
        self.save_now(cx);
        cx.notify();
    }

    fn timeline_geometry(&self, window: &Window, left_width: f32, cx: &Context<Self>) -> Geometry {
        let left_divider = crate::workspace::SUPPORTED && left_width > 0.0;
        let show_scrubber = self.workspace.shown(self.module, crate::workspace::Edge::Right);
        let width = f32::from(window.viewport_size().width) - left_width
            - if left_divider { crate::workspace::DIVIDER } else { 0.0 }
            - if show_scrubber { ui::scaled(scrubber::WIDTH, cx).as_f32() } else { 0.0 }
            - 2.0 * theme(cx).spacing.large;
        Geometry::new(width, self.timeline_columns(), ui::scaled(1.0, cx).as_f32())
    }

    pub fn render_timeline_body(&mut self, window: &mut Window, left_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let t = theme(cx);
        let visible = self.visible_order();
        if visible.is_empty() {
            self.timeline_nav.clear_scrubber();
            return div().flex_1().p(px(t.spacing.large)).child(
                EmptyState::new("No photos match").id(ui::id("timeline-empty")).icon(icon(Icon::Search, 24.0, p.text_muted))
                    .description(if host::FILES { "Try another filter, search or source, or import photos." }
                        else { "Try another filter, search or source." }),
            ).into_any_element();
        }
        let show_scrubber = self.workspace.shown(self.module, crate::workspace::Edge::Right);
        if !show_scrubber {
            self.timeline_nav.scrubber.hide();
        }
        let geometry = self.timeline_geometry(window, left_width, cx);
        self.timeline_model(visible, geometry);
        if std::mem::take(&mut self.reveal_pending) {
            self.timeline_nav.scrolled();
            if let Some(ix) = self.timeline_item_for_photo(self.selected) {
                let header = self.timeline.as_ref().unwrap().layout.header(ix);
                self.timeline_list.scroll_to(ListOffset { item_ix: header, offset_in_item: px(0.0) });
            }
        }
        let model = self.timeline.as_ref().unwrap();
        let layout = model.layout.clone();
        let level = model.level;
        let top = self.timeline_list.logical_scroll_top();
        let active = layout.header(top.item_ix);
        let sticky = (top.item_ix != active || top.offset_in_item > px(0.0)).then_some(active);
        let sticky_y = layout.headers.get(layout.headers.partition_point(|&header| header <= active))
            .map_or(0.0, |&next| {
                let scroll = layout.top(top.item_ix.min(layout.len())) + top.offset_in_item.as_f32();
                (layout.top(next) - scroll - geometry.header).min(0.0)
            });
        let dates = if level == Level::Months {
            let current = match layout.item(active) { Item::Header { period: Period::Month(key), .. } => Some(*key), _ => None };
            self.timeline_nav.calendar_month.or(current).and_then(|key| layout.month_days(key)).map(<[Place]>::to_vec)
        } else { None };
        let visible_thumbs = VisibleThumbs::default();
        let overlay = sticky.map(|ix| {
            div().absolute().top(px(sticky_y)).left_0().right_0().block_mouse_except_scroll().bg(p.surface)
                .border_b_1().border_color(p.border).debug_selector(|| "timeline-sticky-header".into())
                .child(self.timeline_header(layout.item(ix), ix, geometry, true, cx))
                .children(event_cover(layout.item(ix)).map(|id| mark_visible_thumbs(vec![id], &visible_thumbs)))
        });
        let row_thumbs = visible_thumbs.clone();
        let rows = list(self.timeline_list.clone(), cx.processor(move |app, ix, _window, cx| {
            match layout.item(ix) {
                item @ Item::Header { .. } => app.timeline_header(item, ix, geometry, false, cx).relative()
                    .children(event_cover(item).map(|id| mark_visible_thumbs(vec![id], &row_thumbs))).into_any_element(),
                Item::Row { ids } => div().relative().h(px(geometry.square + crate::gallery::GAP)).flex().gap(px(crate::gallery::GAP))
                    .child(mark_visible_thumbs(ids.clone(), &row_thumbs))
                    .children(ids.iter().map(|&id| app.photo_tile_with_image(id, app.thumb_image(id), cx).size(px(geometry.square))
                        .debug_selector(move || format!("timeline-photo-{id}")).flex_none()))
                    .into_any_element(),
                Item::MonthTiles(tiles) => div().h(px(geometry.month_image + geometry.month_caption + crate::gallery::GAP))
                    .relative().flex().gap(px(crate::gallery::GAP))
                    .child(mark_visible_thumbs(tiles.iter().map(|tile| tile.cover.photo).collect(), &row_thumbs))
                    .children(tiles.iter().map(|tile| app.timeline_month_tile(*tile, geometry, cx))).into_any_element(),
                Item::Strip { first, count, photos } => app.timeline_day_strip(*first, *count, photos, level, geometry, cx)
                    .relative().child(mark_visible_thumbs(photos.iter().map(|tile| tile.photo).collect(), &row_thumbs)).into_any_element(),
            }
        })).size_full();
        let start = if self.timeline_starts_at_four { "Day starts at 04:00" } else { "Day starts at midnight" };
        let gap = self.catalog.timeline_events.gap();
        let gap_label = if gap % 60 == 0 { format!("{} h gap", gap / 60) } else { format!("{gap} min gap") };
        let event_variant = if self.in_timeline_events() { Variant::Default } else { Variant::Secondary };
        let toolbar = div().flex().flex_wrap().justify_between().items_center().gap(px(t.spacing.small)).pb(px(t.spacing.small))
            .child(div().debug_selector(|| "timeline-scale".into()).child(self.timeline_nav.control.clone()))
            .child(div().flex().gap(px(t.spacing.small))
                .child(div().debug_selector(|| "timeline-events".into()).child(
                    Button::new("Events").id(ui::id("timeline-events")).variant(event_variant).size(Size::Small)
                        .aria_label(if self.in_timeline_events() { "Events on. Show calendar days" } else { "Show events" })
                        .on_activate(toggler(cx, Self::toggle_timeline_events)),
                ))
                .child(div().debug_selector(|| "timeline-event-gap".into()).child(
                    Button::new(gap_label).id(ui::id("timeline-event-gap")).variant(Variant::Secondary).size(Size::Small)
                        .aria_label(format!("Change event gap. Currently {gap} minutes"))
                        .on_activate(toggler(cx, move |app, cx| app.open_history_dialog(Ask::EventGap, gap.to_string(), cx))),
                )))
            .child(div().flex_none().debug_selector(|| "timeline-day-start".into()).child(
                Button::new(start).id(ui::id("timeline-day-start")).variant(Variant::Secondary).size(Size::Small)
                    .aria_label(format!("{start}. Change Timeline day boundary."))
                    .on_activate(toggler(cx, |app, cx| {
                        use crate::{library_behavior::DayBoundary, settings::TIMELINE_DAY_BOUNDARY};
                        let boundary = if app.timeline_starts_at_four { DayBoundary::Midnight } else { DayBoundary::Four };
                        app.change_catalog_preferences(cx, |prefs| prefs.set(&TIMELINE_DAY_BOUNDARY, boundary));
                    })),
            ));
        let calendar = (level == Level::Months).then(|| self.timeline_calendar(dates.unwrap_or_default(), geometry, cx));
        let input = self.timeline_input(cx);
        div().flex_1().min_h(px(0.0)).flex()
            .child(div().flex_1().min_w(px(0.0)).flex().flex_col().px(px(t.spacing.large))
                .child(toolbar).children(calendar)
                .child(div().flex_1().min_h(px(0.0)).relative().overflow_hidden()
                    .debug_selector(|| "timeline-viewport".into()).child(rows).children(overlay).child(input)
                    .child(self.flush_timeline_thumbs(visible_thumbs, cx))))
            .children(show_scrubber.then(|| self.render_scrubber(cx)))
            .into_any_element()
    }

    fn flush_timeline_thumbs(&self, visible: VisibleThumbs, cx: &Context<Self>) -> impl IntoElement + use<> {
        let app = cx.weak_entity();
        let generation = self.generation;
        let frame = self.frame;
        canvas(|_, _, _| (), move |_, (), _, cx| {
            let ids = std::mem::take(&mut *visible.borrow_mut());
            if !ids.is_empty() {
                cx.defer(move |cx| {
                    app.update(cx, |app, cx| {
                        if app.generation == generation && app.frame == frame {
                            app.request_visible_thumbs(&ids, cx);
                        }
                    }).ok();
                });
            }
        }).absolute().inset_0()
    }

    fn timeline_input(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let saved = self.timeline_nav.bounds.clone();
        let app = cx.weak_entity();
        canvas(
            move |bounds, window, _| {
                saved.set(Some(bounds));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |_, hitbox, window, _| {
                let wheel = app.clone();
                let scroll_hitbox = hitbox.clone();
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && (event.modifiers.control || event.modifiers.platform)
                        && scroll_hitbox.should_handle_scroll(window)
                    {
                        wheel.update(cx, |app, cx| app.timeline_wheel(event, cx)).ok();
                        cx.stop_propagation();
                    }
                });
                let pinch = app.clone();
                window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hitbox.is_hovered_at(event.position, window) {
                        pinch.update(cx, |app, cx| {
                            match event.phase {
                                TouchPhase::Started => app.timeline_nav.pinch = 0.0,
                                TouchPhase::Ended | TouchPhase::Cancelled => {
                                    app.timeline_nav.pinch = 0.0;
                                    return;
                                }
                                TouchPhase::Moved => {}
                            }
                            app.timeline_nav.pinch += event.delta;
                            if app.timeline_nav.pinch.abs() >= 0.15 {
                                let closer = app.timeline_nav.pinch > 0.0;
                                app.timeline_nav.pinch = 0.0;
                                app.step_timeline_zoom(closer, Some(event.position), cx);
                            }
                        }).ok();
                        cx.stop_propagation();
                    }
                });
            },
        ).absolute().inset_0()
    }

    fn timeline_wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y * 48.0,
            ScrollDelta::Pixels(delta) => delta.y.as_f32(),
        };
        if matches!(event.touch_phase, TouchPhase::Started | TouchPhase::Ended | TouchPhase::Cancelled) {
            self.timeline_nav.wheel = 0.0;
        }
        if event.touch_phase == TouchPhase::Cancelled {
            return;
        }
        self.timeline_nav.wheel += delta;
        if self.timeline_nav.wheel.abs() >= 48.0 {
            let closer = self.timeline_nav.wheel > 0.0;
            self.timeline_nav.wheel = 0.0;
            self.step_timeline_zoom(closer, Some(event.position), cx);
        }
    }

    fn timeline_heading_label(&self, period: Period) -> String {
        let order = self.prefs.region().order;
        match period {
            Period::Year(year) => year.to_string(),
            Period::Month((year, month)) => format!("{} {year}", MONTHS[month as usize]),
            Period::Day(Some(day)) => order.date(day),
            Period::Day(None) => "Undated".into(),
            Period::Event { id, .. } => self.timeline_event_index().for_photo(id).map_or_else(String::new, |(_, event)| event.title_in(order)),
            Period::Sparse(first, last) => events::date_range_in(first, last, order),
        }
    }

    fn timeline_header(&mut self, item: &Item, ix: usize, geometry: Geometry, sticky: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let Item::Header { period, first, counts, collapsed, .. } = *item else { unreachable!() };
        let p = palette(cx);
        let t = theme(cx);
        let label = self.timeline_heading_label(period);
        let id = period.id();
        let (click_id, keys_id, right_id, menu_id, menu_keys_id) =
            (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let selector = format!("timeline-heading-{id}");
        let menu_selector = if matches!(period, Period::Event { .. }) {
            format!("timeline-event-options-{}", first.photo)
        } else {
            format!("timeline-heading-menu-{id}")
        };
        let all_selected = self.selection.len() >= counts.total && self.timeline.as_ref().is_some_and(|model| {
            model.layout.photos(ix).iter().all(|id| self.selection.contains(*id))
        });
        let open_menu = |app: &mut Laika, id, position, window: &mut Window, cx: &mut Context<Laika>| {
            cx.stop_propagation();
            let at = app.selected;
            app.open_menu(MenuTarget::TimelineHeader { id, at }, position, window, cx);
        };
        let cover = if let Period::Event { key, .. } = period {
            let image = self.thumb_image(key);
            let size = geometry.header * 0.75;
            Some(timeline_button(format!("timeline-event-cover-{key}"), "Select event cover".into(), cx, move |app, cx| app.select(key, cx))
                .relative().size(px(size)).flex_none().overflow_hidden().bg(ui::PHOTO_SURROUND)
                .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Cover)))
                .children(self.stack_tile(key).filter(|tile| tile.cover == key).map(|tile| stack_count_badge(tile.count, cx))))
        } else { None };
        let stats = [(Icon::FlagFilled, counts.picked), (Icon::FlagRejected, counts.rejected), (Icon::Star, counts.unrated)];
        let select_label = format!(
            "{label}. Select {}. {} picked, {} rejected, {} unrated. {}",
            photo_count(counts.total), counts.picked, counts.rejected, counts.unrated, if collapsed { "Collapsed" } else { "Expanded" },
        );
        div().id((if sticky { "timeline-stuck" } else { "timeline-heading" }, ix)).group("timeline-header")
            .h(px(geometry.header)).flex().items_center().gap(px(t.spacing.small))
            .when(period == Period::Day(None) && !sticky, |header| header.debug_selector(|| "timeline-undated".into()))
            .when(matches!(period, Period::Sparse(..)), |header| header.debug_selector(|| "timeline-sparse-days".into()))
            .on_mouse_down(MouseButton::Right, cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                open_menu(app, right_id.clone(), event.position, window, cx);
            }))
            .children(cover)
            .child(div().id("timeline-heading-select").debug_selector(move || selector.clone())
                .flex_1().min_w_0().h_full().flex().items_center().gap(px(t.spacing.small))
                .rounded(px(t.radii.small)).cursor_pointer().key_context(button::KEY_CONTEXT).tab_index(0)
                .role(gpui_pre::accesskit::Role::Button).aria_label(select_label).aria_toggled(all_selected.into())
                .when(all_selected, |row| row.bg(p.elevated))
                .hover(move |row| row.bg(p.muted))
                .focus_visible(move |row| row.bg(p.muted).text_color(t.colors.focus))
                .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    window.focus(&app.focus, cx);
                    app.select_timeline_header(&click_id, event.modifiers().shift, cx);
                }))
                .on_action(cx.listener(move |app, _: &button::Activate, _, cx| {
                    app.select_timeline_header(&keys_id, false, cx);
                }))
                .child(icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, 12.0, p.text_muted))
                .child(div().debug_selector({
                    let label = label.clone();
                    move || format!("timeline-heading-label-{label}")
                }).min_w_0().truncate().text_size(px(t.typography.heading_small)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().flex_none().text_size(px(t.typography.caption)).text_color(p.text_muted).child(photo_count(counts.total)))
                .children(stats.map(|(symbol, n)| div().flex_none().flex().items_center().gap(px(t.spacing.xsmall))
                    .text_size(px(t.typography.caption)).text_color(p.text_muted)
                    .child(icon(symbol, 12.0, p.text_muted)).child(n.to_string()))))
            .when(period == Period::Day(None) && host::FILES, |header| header.child(
                div().debug_selector(|| "timeline-use-file-dates".into()).child(
                    Button::new("Use File Dates").id(ui::id("timeline-use-file-dates")).size(Size::Small)
                        .variant(Variant::Secondary).loading(self.timeline_file_dates.is_some())
                        .on_activate(toggler(cx, Self::use_timeline_file_dates)),
                ),
            ))
            .child(div().id("timeline-heading-menu").debug_selector(move || menu_selector.clone())
                .flex_none().size(ui::scaled(28.0, cx)).flex().items_center().justify_center().rounded(px(t.radii.small))
                .cursor_pointer().role(gpui_pre::accesskit::Role::Button).aria_label("Timeline header actions")
                .key_context(button::KEY_CONTEXT).tab_index(0).opacity(0.0)
                .group_hover("timeline-header", |style| style.opacity(1.0))
                .hover(move |style| style.bg(p.elevated))
                .focus_visible(move |style| style.opacity(1.0).bg(p.muted).text_color(t.colors.focus))
                .child("⋯")
                .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    open_menu(app, menu_id.clone(), event.position(), window, cx);
                }))
                .on_action(cx.listener(move |app, _: &button::Activate, window, cx| {
                    open_menu(app, menu_keys_id.clone(), window.mouse_position(), window, cx);
                })))
    }

    fn timeline_month_tile(&mut self, tile: MonthTile, geometry: Geometry, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let t = theme(cx);
        let (year, month_index) = tile.month;
        let label = format!("{} {year}", MONTHS[month_index as usize]);
        let id = format!("timeline-month-{year}-{}", month_index + 1);
        let cover = tile.cover;
        let image = self.thumb_image(cover.photo);
        let stacks = (tile.stacks > 0).then(|| if tile.stacks == 1 { "1 stack".into() } else { format!("{} stacks", tile.stacks) });
        let mut accessible = format!("{label}, {}", photo_count(tile.count));
        if let Some(stacks) = &stacks {
            accessible.push_str(&format!(", {stacks}"));
        }
        if let Some(count) = tile.cover_stack_size {
            accessible.push_str(&format!(", cover stack of {count} photos"));
        }
        timeline_button(id, accessible, cx, move |app, cx| {
            app.drill_timeline(Level::Months, cover, cx);
        }).w(px(geometry.month_width)).h(px(geometry.month_image + geometry.month_caption)).flex_none()
            .flex().flex_col().rounded(px(t.radii.small)).overflow_hidden().bg(p.elevated)
            .child(div().relative().h(px(geometry.month_image)).w_full().bg(ui::PHOTO_SURROUND)
                .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Cover)))
                .children(tile.cover_stack_size.map(|count| stack_count_badge(count, cx)
                    .debug_selector(move || format!("timeline-year-stack-{}", cover.photo))))
                .children(stacks.filter(|_| tile.stacks > 1 || tile.cover_stack_size.is_none()).map(|stacks| {
                    div().absolute().bottom(px(5.0)).left(px(5.0)).px(px(6.0)).rounded(px(t.radii.small))
                        .bg(p.background).text_color(p.text).text_size(px(t.typography.caption)).child(stacks)
                })))
            .child(div().h(px(geometry.month_caption)).px(px(t.spacing.small)).flex().items_center().justify_between()
                .child(div().truncate().child(MONTHS[month_index as usize]))
                .child(div().flex_none().text_size(px(t.typography.caption)).text_color(p.text_muted).child(photo_count(tile.count))))
    }

    fn timeline_day_strip(&mut self, first: Place, count: usize, photos: &[StripTile], level: Level, geometry: Geometry, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = palette(cx);
        let date = first.day.map_or_else(|| "Undated".into(), |day| self.prefs.region().order.weekday(day));
        let id = day_id("timeline-strip", first.day);
        let next = if level == Level::Years { Level::Months } else { Level::Days };
        let mut label = format!("{date}, {}", photo_count(count));
        for size in photos.iter().filter_map(|tile| tile.stack_size) {
            label.push_str(&format!(", stack of {size} photos"));
        }
        timeline_button(id, label, cx, move |app, cx| app.drill_timeline(next, first, cx))
            .h(px(geometry.strip_label + geometry.strip + crate::gallery::GAP)).w_full().flex().flex_col()
            .child(div().h(px(geometry.strip_label)).flex().items_center().gap(px(theme(cx).spacing.small))
                .child(if first.day.is_some() { date } else { "Open undated photos".into() })
                .when(first.day.is_some(), |row| row.child(div().text_color(p.text_muted).child(photo_count(count)))))
            .child(div().h(px(geometry.strip)).flex().gap(px(crate::gallery::GAP)).children(photos.iter().map(|&tile| {
                div().relative().w(px(tile.width)).h_full().flex_none().overflow_hidden().bg(ui::PHOTO_SURROUND)
                    .debug_selector(move || format!("timeline-strip-photo-{}", tile.photo))
                    .children(self.thumb_image(tile.photo).map(|image| img(image).size_full().object_fit(ObjectFit::Cover)))
                    .children(tile.stack_size.map(|size| stack_count_badge(size, cx)
                        .debug_selector(move || format!("timeline-strip-stack-{}", tile.photo))))
            })))
    }

    fn timeline_calendar(&self, dates: Vec<Place>, geometry: Geometry, cx: &Context<Self>) -> Div {
        div().h(px(geometry.chooser_height)).flex_none().flex().flex_col()
            .children(dates.chunks(geometry.chooser_columns).map(|chunk| {
                div().flex().children(chunk.iter().copied().filter_map(|place| {
                    let day = place.day?;
                    Some(timeline_button(day_id("timeline-day", Some(day)), self.prefs.region().order.date(day), cx, move |app, cx| {
                        app.drill_timeline(Level::Days, place, cx);
                    }).size(px(geometry.chooser_cell)).flex_none().flex().items_center().justify_center()
                        .text_size(px(theme(cx).typography.caption)).child(day.day().to_string()))
                }))
            }))
    }

    pub(crate) fn apply_timeline_boundary(&mut self, cx: &mut Context<Self>) {
        let four = self.catalog_setting(&crate::settings::TIMELINE_DAY_BOUNDARY).at_four();
        if self.timeline_starts_at_four == four {
            return;
        }
        self.timeline_starts_at_four = four;
        self.cancel_scrub_range(cx);
        if let crate::catalog::Source::Dates(period, _) = self.source {
            self.source = crate::catalog::Source::Dates(period, four);
            self.reconcile_date_selection(cx);
        }
        self.timeline_nav.scrolled();
        self.reveal_pending = true;
        self.save_ui_state();
        cx.notify();
    }

    fn use_timeline_file_dates(&mut self, cx: &mut Context<Self>) {
        if self.timeline_file_dates.is_some() {
            return;
        }
        let visible = self.visible_order();
        let mut undated: HashSet<_> = visible.iter().copied()
            .filter(|&id| self.catalog.photo(id).capture_time.is_none()).collect();
        // A collapsed stack may stand for several eligible undated files.
        {
            let index = self.library_index.borrow();
            undated.extend(index.stack_tiles.iter().filter_map(|(&id, tile)| {
                (self.catalog.photo(tile.cover).capture_time.is_none() && self.catalog.photo(id).capture_time.is_none()).then_some(id)
            }));
        }
        let count = undated.len();
        let candidates: Vec<_> = undated.into_iter().filter_map(|id| {
            Some((id, self.catalog.photo(id).origin.path()?.to_path_buf()))
        }).collect();
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move {
            candidates.into_iter().filter_map(|(id, path)| {
                let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
                Some((id, path, CaptureTime::from_file_time(modified)?))
            }).collect::<Vec<_>>()
        });
        self.timeline_file_dates = Some(cx.spawn(async move |app, cx| {
            let found = job.await;
            app.update(cx, |app, cx| {
                if app.generation != generation {
                    return;
                }
                app.timeline_file_dates = None;
                let dates: HashMap<_, _> = found.into_iter().filter_map(|(id, path, date)| {
                    if !app.catalog.contains(id) {
                        return None;
                    }
                    let photo = app.catalog.photo(id);
                    (photo.capture_time.is_none() && photo.origin.path() == Some(path.as_path())).then_some((id, date))
                }).collect();
                let n = dates.len();
                if n == 0 {
                    app.show_notice("No file dates available. Reconnect any missing originals and try again.", cx);
                    return;
                }
                let ids: Vec<_> = dates.keys().copied().collect();
                app.mark_photos(&ids, "use file dates", None, cx, |photo| photo.set_capture_time(Some(dates[&photo.id])));
                app.reveal_pending = true;
                let mut notice = if n == 1 { "Used the file date for 1 photo".into() } else { format!("Used file dates for {n} photos") };
                if n < count {
                    notice.push_str(&format!(" · {} still undated", count - n));
                }
                app.show_notice(notice, cx);
            }).ok();
        }));
        cx.notify();
    }

}

fn event_cover(item: &Item) -> Option<PhotoId> {
    match item {
        Item::Header { period: Period::Event { key, .. }, .. } => Some(*key),
        _ => None,
    }
}

fn mark_visible_thumbs(ids: Vec<PhotoId>, visible: &VisibleThumbs) -> impl IntoElement + use<> {
    let visible = visible.clone();
    canvas(|_, _, _| (), move |bounds, (), window, _| {
        if bounds.intersects(&window.content_mask().bounds) {
            visible.borrow_mut().extend(ids);
        }
    }).absolute().inset_0()
}

fn photo_count(count: usize) -> String {
    if count == 1 { "1 photo".into() } else { format!("{count} photos") }
}

fn photo_counts(photo: &Photo) -> Counts {
    Counts {
        total: 1,
        picked: usize::from(photo.picked()),
        rejected: usize::from(photo.rejected()),
        unrated: usize::from(photo.rating == 0),
    }
}

fn frame(photo: &Photo, day: Option<NaiveDate>, stack_members: Option<Rc<[PhotoId]>>, stack: Option<StackTile>, catalog: &crate::catalog::Catalog) -> Frame {
    let mut counts = photo_counts(photo);
    for &member in stack_members.iter().flat_map(|ids| ids.iter()) {
        counts.add(photo_counts(catalog.photo(member)));
    }
    Frame {
        place: Place { day, photo: photo.id }, counts, stack_members, stack,
        aspect: photo.display_aspect(), rank: (!photo.rejected(), photo.picked(), photo.rating),
    }
}

fn day_id(prefix: &str, day: Option<NaiveDate>) -> String {
    day.map_or_else(|| format!("{prefix}-undated"), |day| format!("{prefix}-{day}"))
}

fn timeline_button(
    id: String, label: String, cx: &Context<Laika>, activate: impl Fn(&mut Laika, &mut Context<Laika>) + 'static,
) -> Stateful<Div> {
    let p = palette(cx);
    let t = theme(cx);
    let activate = Rc::new(toggler(cx, activate));
    let click = activate.clone();
    div().id(gpui_pre::SharedString::from(id.clone())).debug_selector(move || id.clone())
        .key_context(button::KEY_CONTEXT).tab_index(0).role(gpui_pre::accesskit::Role::Button).aria_label(label)
        .cursor_pointer().rounded(px(t.radii.small))
        .hover(move |style| style.bg(p.muted))
        .focus_visible(move |style| style.bg(p.muted).text_color(t.colors.focus))
        .on_click(move |_, window, cx| click(window, cx))
        .on_action(move |_: &button::Activate, window, cx| activate(window, cx))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn frame(photo: PhotoId, day: Option<NaiveDate>) -> Frame {
        Frame { place: Place { day, photo }, counts: Counts { total: 1, unrated: 1, ..Default::default() }, stack_members: None, stack: None, aspect: 1.5, rank: (true, false, 0) }
    }

    #[test]
    fn groups_by_day_into_headers_and_rows() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        let frames = [
            frame(1, date(2026, 9, 28)), frame(2, date(2026, 9, 28)), frame(3, date(2026, 9, 28)),
            frame(4, date(2026, 8, 2)), frame(5, date(2025, 12, 31)),
        ];
        let layout = Layout::new(&frames, Level::Days, Geometry::new(800.0, 2, 1.0), None, &BTreeSet::new());
        assert_eq!(*layout.items, [
            Item::Header { period: Period::Day(date(2026, 9, 28)), first: frames[0].place, counts: Counts { total: 3, unrated: 3, ..Default::default() }, photos: (0, 3), collapsed: false },
            Item::Row { ids: vec![1, 2] }, Item::Row { ids: vec![3] },
            Item::Header { period: Period::Day(date(2026, 8, 2)), first: frames[3].place, counts: frames[3].counts, photos: (3, 4), collapsed: false },
            Item::Row { ids: vec![4] },
            Item::Header { period: Period::Day(date(2025, 12, 31)), first: frames[4].place, counts: frames[4].counts, photos: (4, 5), collapsed: false },
            Item::Row { ids: vec![5] },
        ]);
    }

    #[test]
    fn local_days_set_the_order_across_time_zones_and_undated_items_follow() {
        use crate::catalog::Catalog;
        let mut catalog = Catalog::sample();
        let entries = [
            Some("2026-04-17T01:00:00+14:00"),
            Some("2026-04-16T23:00:00-10:00"),
            None,
            Some("2026-04-16T22:30:00"),
        ];
        for (id, stamp) in entries.into_iter().enumerate() {
            let photo = catalog.photo_mut(id);
            photo.set_capture_time(stamp.and_then(CaptureTime::parse_metadata));
            photo.captured = "17 avril · texte d’affichage".into();
        }
        assert!(catalog.photo(0).captured_at < catalog.photo(1).captured_at);
        let mut ordered = [0, 1, 2, 3];
        ordered.sort_by_key(|&id| sort_key(catalog.photo(id), false));
        assert_eq!(ordered, [0, 1, 3, 2]);
        let groups = |four| {
            let frames = ordered.map(|id| frame(id, catalog.photo(id).capture_time.map(|time| time.day(four))));
            let layout = Layout::new(&frames, Level::Days, Geometry::new(800.0, 4, 1.0), None, &BTreeSet::new());
            layout.items.iter().filter_map(|item| match *item {
                Item::Header { period: Period::Day(day), counts, .. } => Some((day, counts.total)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert_eq!(groups(false).iter().map(|(_, n)| *n).collect::<Vec<_>>(), [1, 2, 1]);
        assert_eq!(groups(true), [(NaiveDate::from_ymd_opt(2026, 4, 16), 3), (None, 1)]);
        let midnight = CaptureTime::parse_metadata("2027-01-01T03:59:59").unwrap();
        let cutoff = CaptureTime::parse_metadata("2027-01-01T04:00:00").unwrap();
        assert_eq!(midnight.day(true), NaiveDate::from_ymd_opt(2026, 12, 31).unwrap());
        assert_eq!(cutoff.day(true), NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
    }

    #[test]
    fn every_day_in_a_fifty_thousand_photo_archive_is_reachable_from_its_month_tile() {
        let newest = NaiveDate::from_ymd_opt(2026, 10, 24).unwrap();
        let mut frames: Vec<_> = (0..50_000).map(|id| {
            frame(id, newest.checked_sub_days(chrono::Days::new((id / 20) as u64)))
        }).collect();
        frames[0].rank = (true, false, 5);
        frames[1].rank = (true, true, 2);
        frames[2].rank = (true, true, 4);
        frames[3].rank = (false, false, 5);
        let geometry = Geometry::new(880.0, 6, 1.0);
        let years = Layout::new(&frames, Level::Years, geometry, None, &BTreeSet::new());
        let months = Layout::new(&frames, Level::Months, geometry, None, &BTreeSet::new());
        let days = Layout::new(&frames, Level::Days, geometry, None, &BTreeSet::new());
        assert!(years.items.len() < 150);
        let mut reached = 0;
        for row in years.items.iter() {
            let Item::MonthTiles(tiles) = row else { continue };
            for tile in tiles {
                if tile.month == month(newest) {
                    assert_eq!(tile.cover.photo, 2, "prefer a pick, then the highest rating");
                }
                let ix = months.drill_row(tile.cover, Level::Months).unwrap();
                assert!(matches!(months.items[ix], Item::Header { period: Period::Month(key), .. } if key == tile.month));
                for &day in &months.month_days[&tile.month] {
                    let ix = days.drill_row(day, Level::Days).unwrap();
                    assert!(matches!(days.items[ix], Item::Header { period: Period::Day(date), .. } if date == day.day));
                    reached += 1;
                }
            }
        }
        assert_eq!(reached, 2500);

        // A pointer over a photo retains its date and its vertical position at each level.
        let place = frames[25_463].place;
        for (level, layout) in [(Level::Years, &years), (Level::Months, &months), (Level::Days, &days)] {
            let row = layout.row(place, level).unwrap();
            let scroll = layout.anchor_scroll(row, 184.0, 0.52, 510.0);
            let (at_pointer, offset) = layout.position(scroll + 184.0);
            assert_eq!(at_pointer, row);
            assert!((offset / geometry.height(&layout.items[row]) - 0.52).abs() < 0.001);
            assert_eq!(layout.row(place, level), layout.item_of.get(&place.photo).copied());
        }
    }

    #[test]
    fn overview_counts_stack_members_and_keeps_an_undated_entry() {
        let day = NaiveDate::from_ymd_opt(2026, 2, 3);
        let frames = [Frame { counts: Counts { total: 7, ..Default::default() }, ..frame(2, day) }, frame(3, day), frame(4, None)];
        let geometry = Geometry::new(800.0, 6, 1.0);
        for level in Level::ALL {
            let layout = Layout::new(&frames, level, geometry, None, &BTreeSet::new());
            assert!(matches!(layout.items[0], Item::Header { counts: Counts { total: 8, .. }, .. }));
            let undated = layout.drill_row(frames[2].place, level).unwrap();
            assert!(matches!(layout.items[undated], Item::Header { period: Period::Day(None), counts: Counts { total: 1, .. }, .. }));
            assert!(undated > layout.row(frames[0].place, level).unwrap());
        }
    }

    #[test]
    fn overviews_use_one_counted_cover_for_an_expanded_stack() {
        let day = NaiveDate::from_ymd_opt(2028, 10, 5);
        let stack = Some(StackTile { cover: 1, count: 2, expanded: true });
        let frames = [
            Frame { rank: (true, false, 2), stack, ..frame(1, day) },
            Frame { rank: (true, true, 5), stack, ..frame(2, day) },
            frame(3, day),
        ];
        let geometry = Geometry::new(800.0, 6, 1.0);
        let months = Layout::new(&frames, Level::Months, geometry, None, &BTreeSet::new());
        let Item::Strip { count, photos, .. } = &months.items[1] else { panic!("expected a day strip") };
        assert_eq!(*count, 3);
        assert_eq!(photos.iter().map(|tile| (tile.photo, tile.stack_size)).collect::<Vec<_>>(), [(1, Some(2)), (3, None)]);
        assert_eq!(months.item_of[&1], months.item_of[&2]);

        let years = Layout::new(&frames, Level::Years, geometry, None, &BTreeSet::new());
        let Item::MonthTiles(tiles) = &years.items[1] else { panic!("expected a month tile") };
        assert_eq!((tiles[0].cover.photo, tiles[0].count, tiles[0].stacks, tiles[0].cover_stack_size), (1, 3, 1, Some(2)));
        assert_eq!(years.item_of[&1], years.item_of[&2]);
    }
}
