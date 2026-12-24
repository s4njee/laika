//! Calendar data is independent of the viewport. Each scale lays out one section at a
//! time and shares its unchanged sections with the previous layout.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use chrono::{Datelike, NaiveDate};

use crate::catalog::{Catalog, PhotoChange, PhotoId};
use crate::library_index::QueryKey;
use crate::stacks::StackTile;

use super::layout::{Frame, Geometry, Item, Layout, Month, Period, Place, month};
use super::scrubber::Archive;
use super::{Level, capture_key, frame, sort_key};

type Day = Option<NaiveDate>;

#[derive(Default)]
struct DayFrames {
    frames: Vec<Frame>,
    count: usize,
}

#[derive(Default)]
pub(super) struct Calendar {
    pub query: Option<QueryKey>,
    pub order: Rc<[PhotoId]>,
    days: BTreeMap<Reverse<Day>, DayFrames>,
    // This includes members represented by a stack cover.
    days_of: HashMap<PhotoId, Day>,
    sections: [HashMap<Period, Rc<Layout>>; 3],
    geometry: Option<Geometry>,
    archive: Option<Rc<Archive>>,
}

fn period(day: Day, level: Level) -> Period {
    match (day, level) {
        (Some(date), Level::Years) => Period::Year(date.year()),
        (Some(date), Level::Months) => Period::Month(month(date)),
        (day, _) => Period::Day(day),
    }
}

impl Calendar {
    pub fn replace(&mut self, query: QueryKey, order: Rc<[PhotoId]>, frames: Vec<Frame>) {
        *self = Self { query: Some(query), order, ..Self::default() };
        self.days_of.reserve(frames.len());
        let mut frames = frames.into_iter().peekable();
        while let Some(first) = frames.next() {
            let day = first.place.day;
            let mut bucket = DayFrames::default();
            for frame in std::iter::once(first).chain(std::iter::from_fn(|| frames.next_if(|frame| frame.place.day == day))) {
                self.days_of.insert(frame.place.photo, day);
                self.days_of.extend(frame.stack_members.iter().flat_map(|ids| ids.iter()).map(|&id| (id, day)));
                bucket.count += frame.counts.total;
                bucket.frames.push(frame);
            }
            self.days.insert(Reverse(day), bucket);
        }
    }

    pub fn refresh_frames(&mut self, query: QueryKey, catalog: &Catalog, tiles: &HashMap<PhotoId, StackTile>, changes: &[PhotoChange]) {
        let mut refreshed = HashSet::new();
        for change in changes {
            let id = tiles.get(&change.id).filter(|tile| !tile.expanded).map_or(change.id, |tile| tile.cover);
            let Some(day) = self.day_of(id) else { continue };
            if !refreshed.insert(id) { continue; }
            let current = self.days.get_mut(&Reverse(day)).unwrap().frames.iter_mut()
                .find(|frame| frame.place.photo == id).expect("visible frame");
            let after = frame(catalog.photo(id), day, current.stack_members.clone(), current.stack, catalog);
            if *current != after {
                *current = after;
                self.invalidate_day(day);
            }
        }
        self.query = Some(query);
    }

    pub fn move_frames(&mut self, catalog: &Catalog, order: &[PhotoId], four: bool, tiles: &HashMap<PhotoId, StackTile>, changes: &[PhotoChange]) {
        let mut seen = HashSet::new();
        let mut removed = HashMap::<_, HashSet<_>>::new();
        let mut added = HashMap::<_, Vec<_>>::new();
        for change in changes.iter().filter(|change| seen.insert(change.id)) {
            let id = change.id;
            let old_day = self.days_of.get(&id).copied();
            let photo = catalog.photo(id);
            let key = sort_key(photo, four);
            let visible = order.binary_search_by_key(&key, |&id| sort_key(catalog.photo(id), four)).is_ok();
            let after = visible.then(|| frame(photo, photo.capture_time.map(|time| time.day(four)), None, None, catalog));
            let old_key = capture_key(id, change.capture_time, change.captured_at, four);
            if old_key == key && let (Some(day), Some(after)) = (old_day, &after)
                && self.days[&Reverse(day)].frames.iter().any(|before| before == after)
            {
                continue;
            }
            if let Some(day) = old_day {
                removed.entry(day).or_default().insert(id);
                self.days_of.remove(&id);
            }
            if let Some(after) = after {
                self.days_of.insert(id, after.place.day);
                added.entry(after.place.day).or_default().push(after);
            }
        }
        // The source and destination may be the same date. Update each bucket once.
        for (day, ids) in &removed {
            let bucket = self.days.get_mut(&Reverse(*day)).expect("previous day");
            bucket.frames.retain(|frame| !ids.contains(&frame.place.photo));
            if bucket.frames.is_empty() {
                self.days.remove(&Reverse(*day));
            } else {
                bucket.count = bucket.frames.iter().map(|frame| frame.counts.total).sum();
            }
        }
        for day in removed.keys().chain(added.keys()) {
            self.invalidate_day(*day);
        }
        if !removed.is_empty() || !added.is_empty() {
            self.archive = None;
        }
        for (day, extra) in added {
            let bucket = self.days.entry(Reverse(day)).or_default();
            bucket.count += extra.iter().map(|frame| frame.counts.total).sum::<usize>();
            bucket.frames.extend(extra);
            bucket.frames.sort_by_cached_key(|frame| {
                let id = frame.place.photo;
                let cover = tiles.get(&id).map_or(id, |tile| tile.cover);
                sort_key(catalog.photo(cover), four)
            });
        }
    }

    fn invalidate_day(&mut self, day: Day) {
        for level in Level::ALL {
            self.sections[level as usize].remove(&period(day, level));
        }
    }

    pub fn day_of(&self, id: PhotoId) -> Option<Day> {
        self.days_of.get(&id).copied()
    }

    pub fn archive(&mut self) -> Rc<Archive> {
        self.archive.get_or_insert_with(|| Rc::new(Archive::from_places(self.days.values().map(|day| {
            (day.frames[0].place, day.count)
        })))).clone()
    }

    pub fn layout(&mut self, level: Level, geometry: Geometry, folded: &BTreeSet<String>) -> Book {
        if self.geometry != Some(geometry) {
            self.sections.iter_mut().for_each(HashMap::clear);
            self.geometry = Some(geometry);
        }
        let cache = &mut self.sections[level as usize];
        let mut parts = Vec::with_capacity(cache.len());
        let mut days = self.days.iter().peekable();
        while let Some((&Reverse(day), first)) = days.next() {
            let key = period(day, level);
            let collapse = folded.contains(&key.id());
            let hit = cache.get(&key).filter(|layout| {
                matches!(layout.items[0], Item::Header { collapsed, .. } if collapsed == collapse)
            }).cloned();
            let layout = if let Some(layout) = hit {
                while days.next_if(|(next, _)| period(next.0, level) == key).is_some() {}
                layout
            } else {
                let remaining = std::iter::from_fn(|| days.next_if(|(next, _)| period(next.0, level) == key));
                let mut remaining = remaining.peekable();
                let layout = if remaining.peek().is_some() {
                    let frames: Vec<_> = first.frames.iter().chain(remaining.flat_map(|(_, day)| &day.frames)).cloned().collect();
                    Layout::new(&frames, level, geometry, None, folded)
                } else {
                    Layout::new(&first.frames, level, geometry, None, folded)
                };
                let layout = Rc::new(layout);
                cache.insert(key, layout.clone());
                layout
            };
            parts.push((Some(key), layout));
        }
        Book::new(level, geometry, parts)
    }
}

struct Part {
    row: usize,
    top: f32,
    layout: Rc<Layout>,
}

pub(super) struct Book {
    parts: Vec<Part>,
    level: Level,
    geometry: Geometry,
    pub headers: Vec<usize>,
    pub sections: HashMap<String, usize>,
    periods: HashMap<Period, usize>,
    months: HashMap<Month, usize>,
    rows: usize,
    height: f32,
}

impl Book {
    pub fn events(geometry: Geometry, layout: Layout) -> Self {
        Self::new(Level::Days, geometry, [(None, Rc::new(layout))])
    }

    fn new(level: Level, geometry: Geometry, parts: impl IntoIterator<Item = (Option<Period>, Rc<Layout>)>) -> Self {
        let mut book = Self {
            parts: Vec::new(), level, geometry, headers: Vec::new(), sections: HashMap::new(),
            periods: HashMap::new(), months: HashMap::new(), rows: 0, height: 0.0,
        };
        for (period, layout) in parts {
            let row = book.rows;
            let top = book.height;
            if let Some(period) = period {
                book.periods.insert(period, book.parts.len());
            }
            if let Some(Period::Day(Some(day))) = period {
                book.months.entry(month(day)).or_insert(row);
            }
            book.sections.extend(layout.sections.iter().map(|(id, ix)| (id.clone(), row + ix)));
            book.headers.extend(layout.headers.iter().map(|ix| row + ix));
            book.rows += layout.items.len();
            book.height += layout.offsets.last().unwrap();
            book.parts.push(Part { row, top, layout });
        }
        book
    }

    pub fn len(&self) -> usize { self.rows }

    fn at_row(&self, row: usize) -> &Part {
        &self.parts[self.parts.partition_point(|part| part.row <= row) - 1]
    }

    fn at_day(&self, day: Day) -> Option<&Part> {
        if self.periods.is_empty() { return self.parts.first(); }
        Some(&self.parts[*self.periods.get(&period(day, self.level))?])
    }

    pub fn item(&self, row: usize) -> &Item {
        let part = self.at_row(row);
        &part.layout.items[row - part.row]
    }

    pub fn photos(&self, header: usize) -> &[PhotoId] {
        let Item::Header { photos: (start, end), .. } = *self.item(header) else { unreachable!() };
        &self.at_row(header).layout.photos[start..end]
    }

    pub fn photos_between(&self, first: usize, last: usize) -> impl Iterator<Item = PhotoId> + '_ {
        let start = self.headers.partition_point(|&ix| ix < first);
        let end = self.headers.partition_point(|&ix| ix <= last);
        self.headers[start..end].iter().flat_map(|&ix| self.photos(ix).iter().copied())
    }

    pub fn month_days(&self, key: Month) -> Option<&[Place]> {
        let part = &self.parts[*self.periods.get(&Period::Month(key))?];
        part.layout.month_days.get(&key).map(Vec::as_slice)
    }

    pub fn photo_row(&self, id: PhotoId, day: Option<Day>) -> Option<usize> {
        let part = if let Some(day) = day { self.at_day(day)? }
            else if self.periods.is_empty() { self.parts.first()? }
            else { return None };
        Some(part.row + part.layout.item_of.get(&id)?)
    }

    pub fn drill_row(&self, place: Place) -> Option<usize> {
        let part = self.at_day(place.day)?;
        Some(part.row + part.layout.drill_row(place, self.level)?)
    }

    pub fn row(&self, place: Place, day: Option<Day>) -> Option<usize> {
        self.photo_row(place.photo, day).or_else(|| {
            let part = self.at_day(place.day)?;
            part.layout.days.get(&place.day).map(|ix| part.row + ix)
        }).or_else(|| self.drill_row(place)).or_else(|| self.months.get(&month(place.day?)).copied())
    }

    pub fn header(&self, row: usize) -> usize {
        self.headers[self.headers.partition_point(|&header| header <= row).saturating_sub(1)]
    }

    pub fn top(&self, row: usize) -> f32 {
        let part = self.at_row(row);
        part.top + part.layout.offsets[row - part.row]
    }

    pub fn position(&self, y: f32) -> (usize, f32) {
        let y = y.max(0.0);
        let part = &self.parts[self.parts.partition_point(|part| part.top <= y) - 1];
        let (row, offset) = part.layout.position(y - part.top);
        (part.row + row, offset)
    }

    pub fn place(&self, row: usize, x: f32) -> Place {
        let part = self.at_row(row);
        part.layout.place(row - part.row, x, self.geometry)
    }

    pub fn anchor_scroll(&self, row: usize, y: f32, fraction: f32, height: f32) -> f32 {
        let point = self.top(row) + self.geometry.height(self.item(row)) * fraction;
        (point - y).clamp(0.0, (self.height - height).max(0.0))
    }

    /// Retain measured GPUI rows on both sides of the changed section(s). A change to
    /// contents alone (for example a header's rating count) needs no list splice.
    pub fn changed_rows(&self, previous: &Self) -> Option<(Range<usize>, usize)> {
        let same_height = |(a, b): (&Part, &Part)| {
            Rc::ptr_eq(&a.layout, &b.layout) || a.layout.offsets == b.layout.offsets
        };
        let front = previous.parts.iter().zip(&self.parts).take_while(|&parts| same_height(parts)).count();
        let back = previous.parts[front..].iter().rev().zip(self.parts[front..].iter().rev())
            .take_while(|&parts| same_height(parts)).count();
        if front == self.parts.len() && front == previous.parts.len() {
            return None;
        }
        let at = |book: &Self, part: usize| book.parts.get(part).map_or(book.rows, |part| part.row);
        let start = at(previous, front);
        Some((start..at(previous, previous.parts.len() - back), at(self, self.parts.len() - back) - start))
    }

    #[cfg(test)]
    pub fn rebuilt_sections(&self, previous: &Self) -> usize {
        self.periods.iter().filter(|(key, index)| {
            previous.periods.get(key).is_none_or(|&old| !Rc::ptr_eq(&self.parts[**index].layout, &previous.parts[old].layout))
        }).count()
    }
}
