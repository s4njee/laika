//! Group the full catalog by capture time, then let the Timeline project the visible photos.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use chrono::NaiveDate;
use serde_json::{Value, json};

use crate::catalog::{Catalog, Photo, PhotoId};

pub(super) const DEFAULT_GAP: u32 = 120;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EventSettings {
    gap: Option<u32>,
    /// Keep the membership of edited events when the gap changes or the catalog is reopened.
    edited: Vec<EventRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EventRecord {
    members: Vec<PhotoId>,
    title: Option<String>,
    key: Option<PhotoId>,
}

impl EventSettings {
    pub(crate) fn from_json(value: &Value) -> Self {
        let id = |value: &Value| value.as_u64().and_then(|id| PhotoId::try_from(id).ok());
        let gap = value["gap"].as_u64().and_then(|gap| u32::try_from(gap).ok()).filter(|&gap| gap > 0);
        let mut seen = HashSet::new();
        let edited = value["edited"].as_array().into_iter().flatten().filter_map(|row| {
            let members: Vec<_> = row["members"].as_array()?.iter().filter_map(id).filter(|&id| seen.insert(id)).collect();
            let key = id(&row["key"]).filter(|id| members.contains(id));
            let title = row["title"].as_str().map(str::trim).filter(|name| !name.is_empty()).map(String::from);
            (!members.is_empty()).then_some(EventRecord { members, title, key })
        }).collect();
        Self { gap, edited }
    }

    pub(crate) fn to_json(&self) -> Value {
        let edited: Vec<_> = self.edited.iter().map(|event| json!({
            "members": event.members, "key": event.key, "title": event.title,
        })).collect();
        json!({ "gap": self.gap, "edited": edited })
    }

    pub(super) fn gap(&self) -> u32 {
        self.gap.filter(|&gap| gap > 0).unwrap_or(DEFAULT_GAP)
    }

    pub(super) fn set_gap(&mut self, gap: u32) {
        self.gap = (gap != DEFAULT_GAP).then_some(gap);
    }

    pub(crate) fn keep(&mut self, exists: impl Fn(PhotoId) -> bool) {
        self.edited.retain_mut(|event| {
            if !event.members.iter().copied().all(&exists) {
                event.members = event.members.iter().copied().filter(|&id| exists(id)).collect();
            }
            event.key = event.key.filter(|id| event.members.contains(id));
            !event.members.is_empty()
        });
    }

    pub(super) fn edit(&mut self, index: &EventIndex, id: PhotoId, change: Edit) -> bool {
        let Some(&at) = index.by_photo.get(&id) else { return false };
        let event = &index.events[at];
        let (mut record, mut replaced) = (event.record.clone(), vec![at]);
        let extra = match change {
            Edit::Rename(title) => {
                if title == event.title() {
                    return false;
                }
                record.title = Some(title);
                None
            }
            Edit::Key => {
                if record.key == Some(id) {
                    return false;
                }
                record.key = Some(id);
                None
            }
            Edit::Split => {
                let offset = record.members.iter().position(|&member| member == id).unwrap();
                if offset == 0 {
                    return false;
                }
                let (older, newer) = record.members.split_at(offset);
                let mut part = EventRecord { members: newer.to_vec(), title: None, key: None };
                if record.key.is_some_and(|key| newer.contains(&key)) {
                    part.key = record.key.take();
                }
                record.members = older.to_vec();
                Some(part)
            }
            Edit::Merge { newer } => {
                let neighbor = if newer { at.checked_add(1) } else { at.checked_sub(1) };
                let Some(neighbor) = neighbor.filter(|&neighbor| neighbor < index.events.len()) else { return false };
                let other = &index.events[neighbor].record;
                record.members = record.members.iter().chain(other.members.iter()).copied().collect();
                record.title = record.title.or_else(|| other.title.clone());
                record.key = record.key.or(other.key);
                replaced.push(neighbor);
                None
            }
        };
        self.edited.retain(|stored| {
            !stored.members.iter().any(|id| index.by_photo.get(id).is_some_and(|at| replaced.contains(at)))
        });
        self.edited.push(record);
        self.edited.extend(extra);
        true
    }
}

pub(super) enum Edit {
    Rename(String),
    Key,
    Split,
    Merge { newer: bool },
}

pub(crate) struct EventIndex {
    events: Vec<Event>,
    by_photo: HashMap<PhotoId, usize>,
    pub(super) sections: Vec<Section>,
}

pub(super) struct Event {
    record: EventRecord,
    first_day: NaiveDate,
    last_day: NaiveDate,
    place: Option<String>,
    pub key: PhotoId,
    manual: bool,
}

pub(super) struct Section {
    pub events: Range<usize>,
    pub sparse: Option<(NaiveDate, NaiveDate)>,
}

impl EventIndex {
    pub fn new(catalog: &Catalog, starts_at_four: bool) -> Self {
        let settings = &catalog.timeline_events;
        let mut dated: Vec<_> = catalog.photos().iter().filter_map(|photo| {
            let time = photo.capture_time?;
            Some((time.order_seconds(), photo))
        }).collect();
        dated.sort_unstable_by_key(|&(at, photo)| (at, photo.id));
        let mut edits = HashMap::new();
        for (index, stored) in settings.edited.iter().enumerate() {
            for &id in stored.members.iter() {
                edits.entry(id).or_insert(index);
            }
        }
        let mut groups = Vec::<Vec<&Photo>>::new();
        let mut manual = vec![Vec::new(); settings.edited.len()];
        let mut last = None;
        let mut last_location: Option<crate::geo::Gps> = None;
        let gap = i64::from(settings.gap()) * 60;
        for (at, photo) in dated {
            if let Some(&edit) = edits.get(&photo.id) {
                manual[edit].push(photo);
                last = None;
                last_location = None;
            } else {
                let location = photo.gps();
                let moved = last_location.zip(location).is_some_and(|(before, after)| before.distance(after) > 50.0);
                if moved || last.is_none_or(|previous| at - previous > gap) {
                    groups.push(Vec::new());
                    last_location = None;
                }
                last_location = location.or(last_location);
                groups.last_mut().unwrap().push(photo);
                last = Some(at);
            }
        }
        let mut events = groups.into_iter().map(|photos| (photos, None))
            .chain(manual.into_iter().zip(&settings.edited).filter(|(photos, _)| !photos.is_empty())
                .map(|(photos, stored)| (photos, Some(stored))))
            .map(|(photos, stored)| {
                let first = photos[0];
                ((first.capture_time.unwrap().order_seconds(), first.id), Event::new(&photos, stored, starts_at_four))
            }).collect::<Vec<_>>();
        events.sort_unstable_by_key(|(first, _)| *first);
        let events: Vec<_> = events.into_iter().map(|(_, event)| event).collect();
        let by_photo = events.iter().enumerate().flat_map(|(index, event)| {
            event.record.members.iter().map(move |&id| (id, index))
        }).collect();
        let sections = sparse_sections(&events);
        Self { events, by_photo, sections }
    }

    pub(crate) fn members_of(&self, id: PhotoId) -> Option<Vec<PhotoId>> {
        Some(self.for_photo(id)?.1.record.members.clone())
    }

    pub(crate) fn index(&self, id: PhotoId) -> Option<usize> {
        self.by_photo.get(&id).copied()
    }

    pub(super) fn event(&self, index: usize) -> &Event {
        &self.events[index]
    }

    pub(super) fn for_photo(&self, id: PhotoId) -> Option<(usize, &Event)> {
        let index = self.index(id)?;
        Some((index, self.event(index)))
    }

    pub(super) fn len(&self) -> usize {
        self.events.len()
    }
}

impl Event {
    pub(super) fn id(&self) -> PhotoId {
        self.record.members[0]
    }

    fn new(photos: &[&Photo], stored: Option<&EventRecord>, starts_at_four: bool) -> Self {
        let days = photos.iter().map(|photo| photo.capture_time.unwrap().day(starts_at_four));
        let first_day = days.clone().min().unwrap();
        let last_day = days.max().unwrap();
        let members: Vec<_> = photos.iter().map(|photo| photo.id).collect();
        let key = stored.and_then(|event| event.key).filter(|id| members.contains(id));
        let preferred = || photos.iter().max_by_key(|photo| cover_rank(photo)).unwrap().id;
        let place = photos.iter().find_map(|photo| {
            crate::places::names_of(photo).last().cloned()
        });
        Self {
            place, first_day, last_day, key: key.unwrap_or_else(preferred), manual: stored.is_some(),
            record: EventRecord { members, title: stored.and_then(|event| event.title.clone()), key },
        }
    }

    pub(super) fn title(&self) -> String {
        self.title_in(crate::region::DateOrder::MonthDayYear)
    }

    pub(super) fn title_in(&self, order: crate::region::DateOrder) -> String {
        self.record.title.clone().unwrap_or_else(|| {
            let date = date_range_in(self.first_day, self.last_day, order);
            self.place.as_ref().map_or(date.clone(), |place| format!("{place} · {date}"))
        })
    }

    pub(super) fn can_split(&self, at: PhotoId) -> bool {
        self.record.members.first().is_some_and(|&first| first != at) && self.record.members.contains(&at)
    }

    pub(super) fn has_key(&self, id: PhotoId) -> bool {
        self.record.key == Some(id)
    }
}

fn cover_rank(photo: &Photo) -> (bool, bool, u8) {
    (!photo.rejected(), photo.picked(), photo.rating)
}

pub(super) fn date_range_in(first: NaiveDate, last: NaiveDate, order: crate::region::DateOrder) -> String {
    if order == crate::region::DateOrder::MonthDayYear { date_range(first, last) } else { order.range(first, last) }
}

fn date_range(first: NaiveDate, last: NaiveDate) -> String {
    use chrono::Datelike;
    if first == last {
        first.format("%b %-d, %Y").to_string()
    } else if first.year() != last.year() {
        format!("{}–{}", first.format("%b %-d, %Y"), last.format("%b %-d, %Y"))
    } else if first.month() != last.month() {
        format!("{}–{}", first.format("%b %-d"), last.format("%b %-d, %Y"))
    } else {
        format!("{}–{}", first.format("%b %-d"), last.format("%-d, %Y"))
    }
}

fn sparse_sections(events: &[Event]) -> Vec<Section> {
    // A sparse day has at most two photos across its events. A cross-midnight
    // event or an edited event keeps its own heading and breaks a sparse run.
    let mut counts = HashMap::<_, usize>::new();
    let mut occupied = HashSet::new();
    for event in events {
        if event.first_day == event.last_day {
            *counts.entry(event.first_day).or_default() += event.record.members.len();
        }
        if event.manual || event.first_day != event.last_day {
            occupied.extend([event.first_day, event.last_day]);
        }
    }
    let sparse = |event: &Event| {
        event.first_day == event.last_day && !occupied.contains(&event.first_day)
            && counts.get(&event.first_day).is_some_and(|&count| count <= 2)
    };
    let mut sections = Vec::new();
    let mut start = 0;
    while start < events.len() {
        let mut end = start + 1;
        let first = events[start].first_day;
        let mut last = first;
        if sparse(&events[start]) {
            while let Some(next) = events.get(end).filter(|next| sparse(next)) {
                let day = next.first_day;
                if day < last || (day - last).num_days() > 2 || (day - first).num_days() >= 7 {
                    break;
                }
                last = day;
                end += 1;
            }
        }
        if first == last {
            end = start + 1;
        }
        sections.push(Section { events: start..end, sparse: (first != last).then_some((first, last)) });
        start = end;
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Flag;

    fn catalog_at(stamps: &[Option<&str>]) -> Catalog {
        let sample = Catalog::sample();
        let photos = stamps.iter().enumerate().map(|(id, stamp)| {
            let mut photo = sample.photo(0).clone();
            photo.id = id;
            photo.set_capture_time(stamp.and_then(CaptureTime::parse_metadata));
            photo.rating = 0;
            photo.flag = Flag::Unflagged;
            photo
        }).collect();
        Catalog::new("Events", photos, Vec::new(), 1)
    }

    #[test]
    fn groups_elapsed_time_across_midnight_and_time_zones() {
        let mut catalog = catalog_at(&[
            Some("2026-03-12T23:30:00-07:00"),
            Some("2026-03-13T01:30:00-07:00"),
            Some("2026-03-13T03:30:00-05:00"),
            Some("2026-03-13T05:31:00-05:00"),
            None,
        ]);
        catalog.photo_mut(1).rating = 5;
        catalog.photo_mut(2).flag = Flag::Picked;
        assert_eq!(catalog.timeline_events.gap(), DEFAULT_GAP);
        let index = EventIndex::new(&catalog, false);
        assert_eq!(index.len(), 2);
        assert_eq!(index.index(4), None);
        assert_eq!(index.event(0).record.members, [0, 1, 2]);
        assert_eq!(index.event(0).key, 2);
        assert_eq!(index.event(0).title(), "Mar 12–13, 2026");
        assert_eq!(EventIndex::new(&catalog, true).event(0).title(), "Mar 12, 2026");
        catalog.timeline_events.set_gap(121);
        assert_eq!(EventIndex::new(&catalog, false).len(), 1);
    }

    #[test]
    fn folds_sparse_days_between_events_on_a_two_week_trip() {
        let mut stamps = Vec::new();
        for day in 12..=25 {
            let hours: &[u32] = if (day - 12) % 4 == 0 { &[10, 11, 12] } else { &[14] };
            for hour in hours {
                stamps.push(format!("2026-03-{day}T{hour:02}:00:00"));
            }
        }
        let catalog = catalog_at(&stamps.iter().map(|stamp| Some(stamp.as_str())).collect::<Vec<_>>());
        let index = EventIndex::new(&catalog, false);
        assert_eq!(index.len(), 14);
        assert_eq!(index.sections.len(), 8);
        let folded: Vec<_> = index.sections.iter().filter_map(|section| section.sparse)
            .map(|(first, last)| date_range(first, last)).collect();
        assert_eq!(folded, ["Mar 13–15, 2026", "Mar 17–19, 2026", "Mar 21–23, 2026"]);
        assert_eq!(index.event(13).title(), "Mar 25, 2026");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn split_title_cover_and_gap_survive_reopening_the_catalog() {
        use crate::db::Db;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.sqlite");
        let mut catalog = catalog_at(&[
            Some("2026-04-12T23:30:00"),
            Some("2026-04-13T00:00:00"),
            Some("2026-04-13T00:30:00"),
            Some("2026-04-13T01:00:00"),
            Some("2026-04-13T06:00:00"),
        ]);
        let index = EventIndex::new(&catalog, false);
        assert!(!catalog.timeline_events.edit(&index, 0, Edit::Split));
        assert!(catalog.timeline_events.edit(&index, 2, Edit::Split));
        let split = EventIndex::new(&catalog, false);
        assert_eq!(split.len(), 3);
        assert!(catalog.timeline_events.edit(&split, 1, Edit::Rename("Reception".into())));
        let named = EventIndex::new(&catalog, false);
        assert!(catalog.timeline_events.edit(&named, 0, Edit::Key));
        catalog.timeline_events.set_gap(360);
        let (mut db, _) = Db::create(&path, "Events").unwrap();
        db.save_all(&catalog).unwrap();
        drop(db);

        let mut db = Db::open(&path).unwrap();
        let mut loaded = db.load().unwrap().unwrap();
        let index = EventIndex::new(&loaded, false);
        assert_eq!(loaded.timeline_events.gap(), 360);
        assert_eq!(index.len(), 3);
        assert_eq!(index.event(0).title(), "Reception");
        assert_eq!(index.event(0).key, 0);
        assert_eq!(index.event(0).record.members, [0, 1]);
        assert_eq!(index.event(1).record.members, [2, 3]);
        assert!(loaded.timeline_events.edit(&index, 1, Edit::Merge { newer: true }));
        db.save(&loaded, &[], true).unwrap();
        drop(db);

        let db = Db::open(&path).unwrap();
        let mut loaded = db.load().unwrap().unwrap();
        let index = EventIndex::new(&loaded, false);
        assert_eq!(index.len(), 2);
        assert_eq!(index.event(0).record.members, [0, 1, 2, 3]);
        assert_eq!(index.event(0).title(), "Reception");
        loaded.remove_photos(&HashSet::from([0]));
        let index = EventIndex::new(&loaded, false);
        assert!(!index.event(0).has_key(0));
        assert_eq!(index.event(0).record.members, [1, 2, 3]);
    }
}
