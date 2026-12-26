//! Camera-local capture dates shared by the Library filter and the Dates source tree.

use std::collections::BTreeMap;

use chrono::{Datelike, Months, NaiveDate};
use gpui_pre::{AppContext, Context, Entity, Subscription};
use mkit::tree::{self, Tree, TreeNode};
use serde_json::{Value, json};

use crate::app::Laika;
use crate::catalog::{Photo, Source};
use crate::region::DateOrder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateRange {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub starts_at_four: bool,
}

impl DateRange {
    pub fn new(a: NaiveDate, b: NaiveDate, starts_at_four: bool) -> Self {
        Self { first: a.min(b), last: a.max(b), starts_at_four }
    }

    pub(crate) fn matches(self, photo: &Photo) -> bool {
        photo.capture_time.is_some_and(|time| {
            (self.first..=self.last).contains(&time.day(self.starts_at_four))
        })
    }

    pub(crate) fn label(self, order: DateOrder) -> String {
        order.range(self.first, self.last)
    }

    pub(crate) fn to_json(self) -> Value {
        json!({ "first": self.first.to_string(), "last": self.last.to_string(), "starts_at_four": self.starts_at_four })
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let first = value["first"].as_str()?.parse::<NaiveDate>().ok()?;
        let last = value["last"].as_str()?.parse::<NaiveDate>().ok()?;
        Some(Self::new(first, last, value["starts_at_four"].as_bool().unwrap_or(false)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DatePeriod {
    Year(i32),
    Month(NaiveDate),
    Day(NaiveDate),
}

impl DatePeriod {
    pub(crate) fn id(self) -> String {
        match self {
            Self::Year(year) => format!("year:{year}"),
            Self::Month(date) => format!("month:{date}"),
            Self::Day(date) => format!("day:{date}"),
        }
    }

    pub(crate) fn read(id: &str) -> Option<Self> {
        let (kind, text) = id.split_once(':')?;
        match kind {
            "year" => {
                let year = text.parse().ok()?;
                NaiveDate::from_ymd_opt(year, 1, 1)?;
                Some(Self::Year(year))
            }
            "month" => Some(Self::Month(text.parse::<NaiveDate>().ok()?.with_day(1)?)),
            "day" => Some(Self::Day(text.parse().ok()?)),
            _ => None,
        }
    }

    pub(crate) fn range(self, at_four: bool) -> Option<DateRange> {
        let (first, last) = match self {
            Self::Year(year) => (NaiveDate::from_ymd_opt(year, 1, 1)?, NaiveDate::from_ymd_opt(year, 12, 31)?),
            Self::Month(date) => {
                let first = date.with_day(1)?;
                let last = first.checked_add_months(Months::new(1)).and_then(|next| next.pred_opt()).unwrap_or(NaiveDate::MAX);
                (first, last)
            }
            Self::Day(date) => (date, date),
        };
        Some(DateRange::new(first, last, at_four))
    }

    pub(crate) fn title(self) -> String {
        match self {
            Self::Year(year) => year.to_string(),
            Self::Month(date) => date.format("%B %Y").to_string(),
            Self::Day(date) => date.format("%b %-d, %Y").to_string(),
        }
    }
}

pub struct DatesPanel {
    tree: Entity<Tree>,
    key: Option<(u64, u64, bool, DateOrder)>,
    _subscription: Subscription,
}

impl DatesPanel {
    pub(crate) fn new(cx: &mut Context<Laika>) -> Self {
        let tree = cx.new(|_| Tree::new("Dates", Vec::new()));
        let subscription = cx.subscribe(&tree, |app, _, event: &tree::ActiveChanged, cx| {
            if let Some(period) = event.0.as_deref().and_then(DatePeriod::read) {
                app.set_source(Source::Dates(period, app.timeline_starts_at_four), cx);
            }
        });
        Self { tree, key: None, _subscription: subscription }
    }
}

impl Laika {
    pub(crate) fn source_title(&self, source: &Source) -> String {
        match source {
            Source::Dates(DatePeriod::Day(date), _) => self.prefs.region().order.date(*date),
            _ => self.catalog.source_name(source),
        }
    }

    pub(crate) fn dates_tree(&mut self, cx: &mut Context<Self>) -> Entity<Tree> {
        let at_four = self.timeline_starts_at_four;
        let order = self.prefs.region().order;
        let key = (self.generation, self.catalog.revision(), at_four, order);
        let date_source = match self.source { Source::Dates(period, _) => Some(period), _ => None };
        let tree = self.dates_panel.tree.clone();
        if self.dates_panel.key != Some(key) {
            self.dates_panel.key = Some(key);
            let roots = date_nodes(self.catalog.photos(), at_four, order);
            tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        }
        let id = date_source.map(DatePeriod::id);
        if tree.read(cx).active() != id.as_deref() {
            tree.update(cx, |tree, cx| {
                tree.set_active(id.as_deref(), cx);
                if let Some(DatePeriod::Day(date) | DatePeriod::Month(date)) = date_source {
                    let mut expanded = tree.expanded().clone();
                    expanded.insert(DatePeriod::Year(date.year()).id());
                    if matches!(date_source, Some(DatePeriod::Day(_))) {
                        expanded.insert(DatePeriod::Month(date.with_day(1).unwrap()).id());
                    }
                    if tree.expanded() != &expanded {
                        tree.set_expanded(expanded, cx);
                    }
                }
            });
        }
        tree
    }
}

fn date_nodes(photos: &[Photo], at_four: bool, order: DateOrder) -> Vec<TreeNode> {
    let mut years = BTreeMap::<i32, BTreeMap<NaiveDate, BTreeMap<NaiveDate, usize>>>::new();
    for time in photos.iter().filter_map(|photo| photo.capture_time) {
        let day = time.day(at_four);
        let month = day.with_day(1).unwrap();
        *years.entry(day.year()).or_default().entry(month).or_default().entry(day).or_default() += 1;
    }
    years.into_iter().rev().map(|(year, months)| {
        let mut year_count = 0;
        let months = months.into_iter().rev().map(|(month, days)| {
            let count: usize = days.values().sum();
            year_count += count;
            let days = days.into_iter().rev().map(|(day, count)| {
                TreeNode::leaf(DatePeriod::Day(day).id(), order.weekday(day)).detail(count.to_string())
            }).collect();
            TreeNode::branch(DatePeriod::Month(month).id(), month.format("%B").to_string(), days).detail(count.to_string())
        }).collect();
        TreeNode::branch(DatePeriod::Year(year).id(), year.to_string(), months).detail(year_count.to_string())
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture_time::CaptureTime;
    use crate::catalog::Catalog;
    use crate::filter::{LibraryFilter, TextField};

    #[test]
    fn a_typed_range_uses_camera_local_time_and_round_trips_with_other_criteria() {
        let sample = Catalog::sample();
        let photo = |time: Option<&str>| {
            let mut photo = sample.photo(0).clone();
            photo.name = "Trip photo".into();
            photo.set_capture_time(time.and_then(CaptureTime::parse_metadata));
            photo
        };
        let day = NaiveDate::from_ymd_opt(2026, 4, 16).unwrap();
        let filter = LibraryFilter {
            date_range: Some(DateRange::new(day, day, true)),
            field: TextField::Filename, text_on: true, text: "Trip".into(),
            ..Default::default()
        };
        let loaded = LibraryFilter::from_json(&filter.to_json());
        assert_eq!(loaded, filter);
        let matches = filter.matcher(&sample.label_names);
        assert!(matches(&photo(Some("2026-04-17T03:59:59+14:00"))));
        assert!(matches(&photo(Some("2026-04-16T23:00:00-10:00"))));
        assert!(!matches(&photo(Some("2026-04-17T04:00:00+14:00"))));
        assert!(!matches(&photo(None)));
        let mut other = photo(Some("2026-04-16T10:00:00"));
        other.name = "Other".into();
        assert!(!matches(&other));
        assert!(filter.switched_off().is_off());
    }

    #[test]
    fn date_sources_count_calendar_days_and_on_this_day_uses_earlier_years() {
        let mut catalog = Catalog::sample();
        let ids: Vec<_> = catalog.photos().iter().map(|photo| photo.id).collect();
        for id in ids {
            catalog.photo_mut(id).set_capture_time(None);
        }
        for (id, stamp) in [
            (0, "2024-02-29T23:30:00-08:00"),
            (1, "2024-03-01T02:00:00+14:00"),
            (2, "2028-02-29T12:00:00"),
        ] {
            catalog.photo_mut(id).set_capture_time(CaptureTime::parse_metadata(stamp));
        }
        let day = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let feb = DatePeriod::Month(day.with_day(1).unwrap());
        assert_eq!(feb.range(true).unwrap().last, day);
        assert_eq!(catalog.count(&Source::Dates(feb, true)), 2);
        assert_eq!(catalog.count(&Source::Dates(feb, false)), 1);
        let roots = date_nodes(catalog.photos(), true, DateOrder::DayMonthYear);
        let nodes = roots[1].children.as_ref().unwrap();
        assert_eq!(roots[1].detail.as_deref(), Some("2"));
        assert_eq!(nodes[0].detail.as_deref(), Some("2"));
        assert_eq!(nodes[0].children.as_ref().unwrap()[0].id, DatePeriod::Day(day).id());
        let today = NaiveDate::from_ymd_opt(2028, 2, 29).unwrap();
        assert!(crate::smart::on_this_day(catalog.photo(0), today));
        assert!(!crate::smart::on_this_day(catalog.photo(1), today));
        assert!(!crate::smart::on_this_day(catalog.photo(2), today));
    }
}
