use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use chrono::{Datelike, NaiveDate};

use crate::catalog::PhotoId;
use crate::gallery::{GAP, justify};
use crate::stacks::StackTile;

use super::Level;
use super::events::EventIndex;

pub(super) type Month = (i32, u8);

pub(super) fn month(day: NaiveDate) -> Month {
    (day.year(), day.month0() as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Period {
    Year(i32),
    Month(Month),
    Day(Option<NaiveDate>),
    Event { id: PhotoId, key: PhotoId },
    Sparse(NaiveDate, NaiveDate),
}

impl Period {
    pub(super) fn id(self) -> String {
        match self {
            Self::Year(year) => format!("year-{year}"),
            Self::Month((year, month)) => format!("month-{year}-{}", month + 1),
            Self::Day(Some(day)) => format!("day-{day}"),
            Self::Day(None) => "undated".into(),
            Self::Event { id, .. } => format!("event-{id}"),
            Self::Sparse(first, last) => format!("sparse-{first}-{last}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub day: Option<NaiveDate>,
    pub photo: PhotoId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub total: usize,
    pub picked: usize,
    pub rejected: usize,
    pub unrated: usize,
}

impl Counts {
    pub(super) fn add(&mut self, other: Self) {
        self.total += other.total;
        self.picked += other.picked;
        self.rejected += other.rejected;
        self.unrated += other.unrated;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Frame {
    pub place: Place,
    pub counts: Counts,
    pub stack_members: Option<Rc<[PhotoId]>>,
    pub stack: Option<StackTile>,
    pub aspect: f32,
    pub rank: (bool, bool, u8),
}

impl Frame {
    fn in_overview(&self) -> bool {
        self.stack.is_none_or(|stack| stack.cover == self.place.photo)
    }

    fn stack_size(&self) -> Option<usize> {
        self.stack.filter(|stack| stack.cover == self.place.photo).map(|stack| stack.count)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MonthTile {
    pub month: Month,
    pub cover: Place,
    pub count: usize,
    pub stacks: usize,
    pub cover_stack_size: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StripTile {
    pub photo: PhotoId,
    pub width: f32,
    pub stack_size: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Item {
    Header { period: Period, first: Place, counts: Counts, photos: (usize, usize), collapsed: bool },
    Row { ids: Vec<PhotoId> },
    MonthTiles(Vec<MonthTile>),
    Strip { first: Place, count: usize, photos: Vec<StripTile> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Geometry {
    pub width: f32,
    pub columns: usize,
    pub months_per_row: usize,
    pub header: f32,
    pub square: f32,
    pub month_width: f32,
    pub month_image: f32,
    pub month_caption: f32,
    pub strip: f32,
    pub strip_label: f32,
    pub chooser_columns: usize,
    pub chooser_cell: f32,
    pub chooser_height: f32,
}

impl Geometry {
    pub fn new(width: f32, columns: usize, scale: f32) -> Self {
        let width = width.floor().max(100.0);
        let tile_width = |columns: usize| ((width - GAP * (columns - 1) as f32) / columns as f32).floor();
        let months_per_row = ((width / (152.0 * scale)).floor() as usize).clamp(1, 6);
        let month_width = tile_width(months_per_row);
        let chooser_cell = (28.0 * scale).ceil();
        let chooser_columns = (width / chooser_cell).floor().max(1.0) as usize;
        let chooser_height = 31_usize.div_ceil(chooser_columns) as f32 * chooser_cell;
        Self {
            width, columns, months_per_row,
            header: (44.0 * scale).ceil(),
            square: tile_width(columns).max(24.0),
            month_width,
            month_image: (month_width * 0.62).floor(),
            month_caption: (34.0 * scale).ceil(),
            strip: (105.0 * scale).ceil(),
            strip_label: (28.0 * scale).ceil(),
            chooser_columns, chooser_cell, chooser_height,
        }
    }

    pub fn height(self, item: &Item) -> f32 {
        match item {
            Item::Header { .. } => self.header,
            Item::Row { .. } => self.square + GAP,
            Item::MonthTiles(_) => self.month_image + self.month_caption + GAP,
            Item::Strip { .. } => self.strip_label + self.strip + GAP,
        }
    }

    pub fn calendar(self, level: Level) -> f32 {
        if level == Level::Months { self.chooser_height } else { 0.0 }
    }
}

pub(super) struct Layout {
    pub items: Rc<Vec<Item>>,
    pub item_of: HashMap<PhotoId, usize>,
    pub headers: Vec<usize>,
    pub month_days: HashMap<Month, Vec<Place>>,
    pub offsets: Vec<f32>,
    pub photos: Vec<PhotoId>,
    pub sections: HashMap<String, usize>,
    pub(super) days: HashMap<Option<NaiveDate>, usize>,
    months: HashMap<Month, usize>,
    event_days: HashMap<PhotoId, Option<NaiveDate>>,
}

impl Layout {
    pub fn new(
        frames: &[Frame], level: Level, geometry: Geometry, events: Option<&EventIndex>, folded: &BTreeSet<String>,
    ) -> Self {
        let mut items = Vec::new();
        let mut item_of = HashMap::with_capacity(frames.len());
        let mut days = HashMap::new();
        let mut months = HashMap::new();
        let mut month_days = HashMap::new();
        let mut event_days = HashMap::new();
        let mut photos = Vec::new();
        let mut sections = HashMap::new();
        let mut heading = |items: &mut Vec<Item>, period: Period, group: &[Frame]| {
            let first = group[0].place;
            let index = items.len();
            let id = period.id();
            let collapsed = folded.contains(&id);
            sections.insert(id, index);
            let start = photos.len();
            let mut counts = Counts::default();
            for frame in group {
                counts.add(frame.counts);
                photos.push(frame.place.photo);
                photos.extend(frame.stack_members.iter().flat_map(|ids| ids.iter().copied()));
            }
            items.push(Item::Header { period, first, counts, photos: (start, photos.len()), collapsed });
            (index, collapsed)
        };
        match (level, events) {
            (Level::Days, Some(events)) => {
                let mut groups = HashMap::<_, Vec<Frame>>::new();
                for frame in frames {
                    groups.entry(events.index(frame.place.photo)).or_default().push(frame.clone());
                    event_days.insert(frame.place.photo, frame.place.day);
                }
                for section in events.sections.iter().rev() {
                    let group: Vec<_> = section.events.clone().rev()
                        .filter_map(|index| groups.remove(&Some(index))).flatten().collect();
                    let Some(first) = group.first() else { continue };
                    let anchor = first.place.photo;
                    let event_index = events.index(anchor).unwrap();
                    let key = events.event(event_index).key;
                    let period = section.sparse.map_or_else(|| Period::Event {
                        id: events.event(event_index).id(),
                        key: group.iter().find(|frame| frame.place.photo == key || frame.stack_members.as_ref().is_some_and(|members| members.contains(&key)))
                            .unwrap_or_else(|| group.iter().max_by_key(|frame| frame.rank).unwrap()).place.photo,
                    }, |(first, last)| Period::Sparse(first, last));
                    let (ix, collapsed) = heading(&mut items, period, &group);
                    for frame in &group {
                        days.entry(frame.place.day).or_insert(ix);
                    }
                    if collapsed {
                        index_frames(&mut item_of, &group, ix);
                    } else {
                        append_rows(&mut items, &mut item_of, &group, geometry.columns);
                    }
                }
                if let Some(undated) = groups.remove(&None) {
                    let (ix, collapsed) = heading(&mut items, Period::Day(None), &undated);
                    days.insert(None, ix);
                    if collapsed {
                        index_frames(&mut item_of, &undated, ix);
                    } else {
                        append_rows(&mut items, &mut item_of, &undated, geometry.columns);
                    }
                }
            }
            (Level::Days, None) => {
                for group in frames.chunk_by(|a, b| a.place.day == b.place.day) {
                    let day = group[0].place.day;
                    let (index, collapsed) = heading(&mut items, Period::Day(day), group);
                    days.insert(day, index);
                    if let Some(key) = day.map(month) {
                        months.entry(key).or_insert(index);
                    }
                    if collapsed {
                        index_frames(&mut item_of, group, index);
                    } else {
                        append_rows(&mut items, &mut item_of, group, geometry.columns);
                    }
                }
            }
            (Level::Months, _) => {
                for group in frames.chunk_by(|a, b| a.place.day.map(month) == b.place.day.map(month)) {
                    let key = group[0].place.day.map(month);
                    let (index, collapsed) = heading(&mut items, key.map_or(Period::Day(None), Period::Month), group);
                    if let Some(key) = key {
                        months.insert(key, index);
                    }
                    let mut choices = Vec::new();
                    for day in group.chunk_by(|a, b| a.place.day == b.place.day) {
                        let first = day[0].place;
                        choices.push(first);
                        let row = if collapsed { index } else { items.len() };
                        days.insert(first.day, if first.day.is_some() { row } else { index });
                        index_frames(&mut item_of, day, row);
                        if !collapsed {
                            items.push(strip(day, geometry));
                        }
                    }
                    if let Some(key) = key {
                        choices.reverse();
                        month_days.insert(key, choices);
                    }
                }
            }
            (Level::Years, _) => {
                // One archive pass, and only the cover for each month goes in the rows.
                for group in frames.chunk_by(|a, b| a.place.day.map(|d| d.year()) == b.place.day.map(|d| d.year())) {
                    let Some(year) = group[0].place.day.map(|date| date.year()) else {
                        let (index, collapsed) = heading(&mut items, Period::Day(None), group);
                        days.insert(None, index);
                        let row = if collapsed { index } else { items.len() };
                        index_frames(&mut item_of, group, row);
                        if !collapsed {
                            items.push(strip(group, geometry));
                        }
                        continue;
                    };
                    let (index, collapsed) = heading(&mut items, Period::Year(year), group);
                    if collapsed {
                        index_frames(&mut item_of, group, index);
                        months.extend(group.iter().filter_map(|frame| frame.place.day.map(|day| (month(day), index))));
                        continue;
                    }
                    let year_months: Vec<_> = group.chunk_by(|a, b| a.place.day.map(month) == b.place.day.map(month)).collect();
                    for row in year_months.chunks(geometry.months_per_row) {
                        let index = items.len();
                        let tiles = row.iter().map(|group| {
                            let key = month(group[0].place.day.expect("dated year"));
                            let cover = group.iter().rev().filter(|frame| frame.in_overview())
                                .max_by_key(|frame| frame.rank).expect("month has a cover");
                            index_frames(&mut item_of, group, index);
                            months.insert(key, index);
                            MonthTile {
                                month: key, cover: cover.place, count: count(group),
                                stacks: group.iter().filter(|frame| frame.stack_size().is_some()).count(),
                                cover_stack_size: cover.stack_size(),
                            }
                        }).collect::<Vec<_>>();
                        items.push(Item::MonthTiles(tiles));
                    }
                }

            }
        }
        let headers = items.iter().enumerate().filter_map(|(ix, item)| matches!(item, Item::Header { .. }).then_some(ix)).collect();
        let mut offsets = Vec::with_capacity(items.len() + 1);
        offsets.push(0.0);
        for item in &items {
            offsets.push(offsets.last().unwrap() + geometry.height(item));
        }
        Self { items: Rc::new(items), item_of, headers, month_days, offsets, photos, sections, days, months, event_days }
    }

    pub fn header(&self, item: usize) -> usize {
        self.headers[self.headers.partition_point(|&header| header <= item).saturating_sub(1)]
    }

    pub fn position(&self, pixels: f32) -> (usize, f32) {
        let pixels = pixels.max(0.0);
        let index = self.offsets.partition_point(|&top| top <= pixels).saturating_sub(1).min(self.items.len() - 1);
        (index, pixels - self.offsets[index])
    }

    #[cfg(test)]
    pub fn anchor_scroll(&self, row: usize, y: f32, fraction: f32, height: f32) -> f32 {
        let top = self.offsets[row];
        let point = top + (self.offsets[row + 1] - top) * fraction;
        (point - y).clamp(0.0, (self.offsets.last().unwrap() - height).max(0.0))
    }

    pub fn drill_row(&self, place: Place, level: Level) -> Option<usize> {
        if level != Level::Days && let Some(day) = place.day {
            return self.months.get(&month(day)).copied();
        }
        self.days.get(&place.day).copied()
    }

    #[cfg(test)]
    pub fn row(&self, place: Place, level: Level) -> Option<usize> {
        self.item_of.get(&place.photo).copied().or_else(|| self.days.get(&place.day).copied())
            .or_else(|| self.drill_row(place, level))
    }

    pub fn place(&self, item: usize, x: f32, geometry: Geometry) -> Place {
        let Item::Header { first, .. } = self.items[self.header(item)] else { unreachable!() };
        match &self.items[item] {
            Item::Header { first, .. } => *first,
            Item::MonthTiles(tiles) => tiles[((x / (geometry.month_width + GAP)) as usize).min(tiles.len() - 1)].cover,
            Item::Row { ids } => {
                let photo = ids[((x / (geometry.square + GAP)) as usize).min(ids.len() - 1)];
                Place { day: self.event_days.get(&photo).copied().unwrap_or(first.day), photo }
            }
            Item::Strip { first, photos, .. } => {
                let mut edge = 0.0;
                for tile in photos {
                    edge += tile.width + GAP;
                    if x < edge {
                        return Place { photo: tile.photo, ..*first };
                    }
                }
                *first
            }
        }
    }
}

fn count(frames: &[Frame]) -> usize {
    frames.iter().map(|frame| frame.counts.total).sum()
}

fn index_frames(index: &mut HashMap<PhotoId, usize>, frames: &[Frame], item: usize) {
    for frame in frames {
        index.insert(frame.place.photo, item);
        index.extend(frame.stack_members.iter().flat_map(|ids| ids.iter().map(|&id| (id, item))));
    }
}

fn append_rows(items: &mut Vec<Item>, index: &mut HashMap<PhotoId, usize>, group: &[Frame], columns: usize) {
    for row in group.chunks(columns) {
        index_frames(index, row, items.len());
        items.push(Item::Row { ids: row.iter().map(|frame| frame.place.photo).collect() });
    }
}

fn strip(day: &[Frame], geometry: Geometry) -> Item {
    let mut natural = 0.0;
    let mut preview = Vec::new();
    let covers = || day.iter().filter(|frame| frame.in_overview());
    for frame in covers() {
        preview.push((frame.place.photo, frame.aspect));
        natural += (frame.aspect.clamp(0.25, 4.0) * geometry.strip).min(geometry.width);
        if natural + GAP * (preview.len() - 1) as f32 >= geometry.width {
            break;
        }
    }
    let photos = justify(&preview, geometry.width, geometry.strip, GAP).pop().unwrap_or_default()
        .into_iter().zip(covers()).map(|((photo, width), frame)| StripTile { photo, width, stack_size: frame.stack_size() }).collect();
    Item::Strip { first: day[0].place, count: count(day), photos }
}
