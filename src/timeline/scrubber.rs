//! The Timeline's date index and scrubber use the same days as its visible sections.

use std::{cell::Cell, collections::BTreeMap, rc::Rc};

use chrono::{Datelike, NaiveDate};
use gpui_pre::{
    Anchor, AnchoredPositionMode, AnyElement, Bounds, Context, FocusHandle, FontWeight, Hsla,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    TextAlign, TextRun, Window, anchored, canvas, deferred, div, fill, font, point, prelude::*,
    px, relative, size,
};
use mkit::button::{self, Button, Size, Variant};
use mkit::tooltip::Tooltip;

use crate::app::{Laika, LibraryView, Module};
use crate::dates::DateRange;
use crate::ui::{self, palette, theme};

use super::{Level, photo_count};
use super::layout::{Frame, Month, Place, month};

pub(super) const WIDTH: f32 = 90.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Dated(Month),
    Undated,
}

#[derive(Clone, Copy)]
pub(crate) enum Travel {
    Newest,
    Oldest,
    MonthUp,
    MonthDown,
    YearUp,
    YearDown,
}

#[derive(Clone, Copy)]
struct Day {
    first: Place,
    count: usize,
}

struct Entry {
    stop: Stop,
    first: Place,
    days: BTreeMap<NaiveDate, Day>,
    count: usize,
}

impl Entry {
    fn label(&self) -> String {
        match self.stop {
            Stop::Dated(key) => month_label(key),
            Stop::Undated => "Undated".into(),
        }
    }
}

pub(super) struct Archive {
    entries: Vec<Entry>,
    peak: usize,
}

impl Archive {
    pub(super) fn new(frames: &[Frame]) -> Self {
        Self::from_places(frames.iter().map(|frame| (frame.place, frame.counts.total)))
    }

    pub(super) fn from_places(places: impl IntoIterator<Item = (Place, usize)>) -> Self {
        let mut months = BTreeMap::new();
        for (place, count) in places {
            let key = place.day.map(month);
            let entry = months.entry(key).or_insert_with(|| Entry {
                stop: key.map_or(Stop::Undated, Stop::Dated), first: place,
                days: BTreeMap::new(), count: 0,
            });
            entry.count += count;
            if let Some(date) = place.day {
                if entry.first.day.is_some_and(|first| date > first) {
                    entry.first = place;
                }
                let day = entry.days.entry(date).or_insert(Day { first: place, count: 0 });
                day.count += count;
            }
        }
        let entries: Vec<_> = months.into_values().rev().collect();
        let peak = entries.iter().filter(|entry| entry.stop != Stop::Undated).map(|entry| entry.count).max().unwrap_or(1).max(1);
        Self { entries, peak }
    }

    fn index(&self, target: Stop) -> Option<usize> {
        let key = |stop| match stop { Stop::Dated(month) => Some(month), Stop::Undated => None };
        self.entries.binary_search_by(|entry| key(target).cmp(&key(entry.stop))).ok()
    }

    fn entry_at(&self, fraction: f32) -> &Entry {
        &self.entries[((fraction * self.entries.len() as f32) as usize).min(self.entries.len() - 1)]
    }

    fn date_at(&self, fraction: f32) -> Option<NaiveDate> {
        let entry = self.entry_at(fraction);
        let month_position = fraction * self.entries.len() as f32;
        let within = if fraction >= 1.0 { 1.0 } else { month_position.fract() };
        let last = entry.days.len().checked_sub(1)?;
        let index = ((within * entry.days.len() as f32) as usize).min(last);
        entry.days.keys().rev().nth(index).copied()
    }

    fn range_band(&self, range: DateRange) -> Option<(f32, f32)> {
        let first = month(range.first);
        let last = month(range.last);
        let includes = |entry: &Entry| matches!(entry.stop, Stop::Dated(month) if (first..=last).contains(&month));
        let start = self.entries.iter().position(includes)?;
        let end = self.entries.iter().rposition(includes)? + 1;
        let months = self.entries.len() as f32;
        Some((start as f32 / months, end as f32 / months))
    }

    fn fraction(&self, index: usize) -> f32 {
        (index as f32 + 0.5) / self.entries.len() as f32
    }

    fn travel(&self, from: usize, travel: Travel) -> Stop {
        let last = self.entries.len() - 1;
        let year = |index: usize| match self.entries[index].stop { Stop::Dated((year, _)) => Some(year), Stop::Undated => None };
        let target = match travel {
            Travel::Newest => 0,
            Travel::Oldest => last,
            Travel::MonthUp => from.saturating_sub(1),
            Travel::MonthDown => (from + 1).min(last),
            Travel::YearUp => {
                let first_in_year = |year| self.entries.partition_point(|entry| {
                    matches!(entry.stop, Stop::Dated((other, _)) if other > year)
                });
                (0..from).rev().find(|&ix| year(ix).is_some() && year(ix) != year(from))
                    .and_then(year).map_or(from, first_in_year)
            }
            Travel::YearDown => (from + 1..=last).find(|&ix| year(ix).is_some() && year(ix) != year(from)).unwrap_or(from),
        };
        self.entries[target].stop
    }
}

pub(super) struct Scrubber {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    hover: Option<f32>,
    cursor: Option<Stop>,
    dragging: bool,
    range_archive: Option<Rc<Archive>>,
    range_drag: Option<RangeDrag>,
    calendar: Option<Month>,
    focus: FocusHandle,
}

struct RangeDrag {
    archive: Rc<Archive>,
    start: NaiveDate,
    end: NaiveDate,
    at_four: bool,
}

impl RangeDrag {
    fn range(&self) -> DateRange {
        DateRange::new(self.start, self.end, self.at_four)
    }
}

impl Scrubber {
    pub(super) fn new(cx: &Context<Laika>) -> Self {
        Self {
            bounds: Rc::default(), trigger: Rc::default(), hover: None, cursor: None, dragging: false,
            range_archive: None, range_drag: None, calendar: None, focus: cx.focus_handle(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.scrolled();
        self.hide();
    }

    pub(super) fn hide(&mut self) {
        self.bounds.set(None);
        self.trigger.set(None);
        self.hover = None;
        self.dragging = false;
        self.range_archive = None;
        self.range_drag = None;
        self.calendar = None;
    }

    pub(super) fn scrolled(&mut self) {
        self.cursor = None;
    }

    fn fraction(&self, at: Point<Pixels>) -> Option<f32> {
        let bounds = self.bounds.get()?;
        let height = bounds.size.height.as_f32();
        (height > 0.0).then(|| ((at.y - bounds.top()).as_f32() / height).clamp(0.0, 1.0))
    }
}

impl Laika {
    fn toggle_scrub_range(&mut self, cx: &mut Context<Self>) {
        if self.cancel_scrub_range(cx) {
            return;
        }
        let at_four = self.timeline_starts_at_four;
        let without_range = crate::filter::LibraryFilter { date_range: None, ..self.filter.clone() };
        let in_source = self.catalog.matcher(&self.source);
        let matches = without_range.matcher(&self.catalog.label_names);
        let archive = Archive::from_places(self.catalog.photos().iter().filter_map(|photo| {
            let time = photo.capture_time?;
            (in_source(photo) && matches(photo)).then(|| (Place { day: Some(time.day(at_four)), photo: photo.id }, 1))
        }));
        if !archive.entries.is_empty() {
            self.timeline_nav.scrubber.range_archive = Some(Rc::new(archive));
            self.timeline_nav.scrubber.calendar = None;
            cx.notify();
        }
    }

    pub(crate) fn cancel_scrub_range(&mut self, cx: &mut Context<Self>) -> bool {
        let state = &mut self.timeline_nav.scrubber;
        let armed = state.range_archive.take().is_some();
        let dragging = state.range_drag.take().is_some();
        if armed || dragging {
            state.dragging = false;
            cx.notify();
            return true;
        }
        false
    }

    fn start_scrub(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let state = &mut self.timeline_nav.scrubber;
        if event.modifiers.shift || state.range_archive.is_some() {
            let Some(archive) = state.range_archive.clone().or_else(|| self.timeline.as_ref().map(|model| model.archive.clone())) else { return };
            if let Some(date) = state.fraction(event.position).and_then(|fraction| archive.date_at(fraction)) {
                state.range_drag = Some(RangeDrag { archive, start: date, end: date, at_four: self.timeline_starts_at_four });
                state.dragging = true;
                cx.notify();
            }
        } else {
            state.dragging = true;
            self.scrub_at(event.position, cx);
        }
        cx.stop_propagation();
    }

    #[cfg(test)]
    pub(crate) fn timeline_scrub_readout(&self, hover: bool) -> Option<(String, usize)> {
        let archive = &self.timeline.as_ref()?.archive;
        let entry = if hover {
            archive.entry_at(self.timeline_nav.scrubber.hover?)
        } else {
            &archive.entries[self.scrubber_index()?]
        };
        Some((entry.label(), entry.count))
    }

    fn scrubber_index(&self) -> Option<usize> {
        let model = self.timeline.as_ref()?;
        let archive = &model.archive;
        if let Some(index) = self.timeline_nav.scrubber.cursor.and_then(|cursor| archive.index(cursor)) {
            return Some(index);
        }
        let top = self.timeline_list.logical_scroll_top().item_ix.min(model.layout.len() - 1);
        let date = model.layout.place(top, 0.0).day;
        archive.index(date.map_or(Stop::Undated, |day| Stop::Dated(month(day))))
    }

    pub(crate) fn travel_timeline(&mut self, travel: Travel, cx: &mut Context<Self>) {
        if self.module != Module::Library || self.library_view != LibraryView::Timeline || self.visible_order().is_empty() {
            return;
        }
        let Some(model) = &self.timeline else { return };
        let target = model.archive.travel(self.scrubber_index().unwrap_or(0), travel);
        self.scrub_to(target, cx);
    }

    fn scrub_to(&mut self, target: Stop, cx: &mut Context<Self>) {
        let Some(model) = &self.timeline else { return };
        let Some(index) = model.archive.index(target) else { return };
        let place = model.archive.entries[index].first;
        let Some(row) = model.layout.row(place, self.timeline_nav.calendar.day_of(place.photo)) else { return };
        let row = if model.level == Level::Years { row } else { model.layout.header(row) };
        self.timeline_nav.scrolled();
        self.timeline_nav.scrubber.cursor = Some(target);
        if model.level == Level::Months {
            self.timeline_nav.calendar_month = place.day.map(month);
        }
        self.timeline_list.scroll_to(gpui_pre::ListOffset { item_ix: row, offset_in_item: px(0.0) });
        cx.notify();
    }

    fn scrub_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(fraction) = self.timeline_nav.scrubber.fraction(at) else { return };
        self.timeline_nav.scrubber.hover = Some(fraction);
        if let Some(model) = self.timeline.as_ref() {
            let stop = model.archive.entry_at(fraction).stop;
            if self.timeline_nav.scrubber.cursor != Some(stop) {
                self.scrub_to(stop, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn drag_timeline_scrubber(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.timeline_nav.scrubber.dragging {
            if event.pressed_button == Some(MouseButton::Left) {
                if self.timeline_nav.scrubber.range_drag.is_some() {
                    self.update_scrub_range(event.position, cx);
                } else {
                    self.scrub_at(event.position, cx);
                }
            } else {
                self.timeline_nav.scrubber.dragging = false;
                self.timeline_nav.scrubber.range_drag = None;
                cx.notify();
            }
        }
    }

    fn update_scrub_range(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let state = &mut self.timeline_nav.scrubber;
        let fraction = state.fraction(position);
        if let Some(drag) = &mut state.range_drag
            && let Some(day) = fraction.and_then(|fraction| drag.archive.date_at(fraction).or_else(|| {
                drag.archive.entries.iter().rev().find_map(|entry| entry.days.keys().next().copied())
            }))
            && drag.end != day
        {
            drag.end = day;
            cx.notify();
        }
    }

    pub(crate) fn finish_timeline_scrub(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.timeline_nav.scrubber.range_drag.is_some() {
            self.update_scrub_range(event.position, cx);
            let drag = self.timeline_nav.scrubber.range_drag.take().unwrap();
            self.timeline_nav.scrubber.range_archive = None;
            self.timeline_nav.scrubber.dragging = false;
            self.timeline_nav.scrubber.hover = None;
            self.set_date_range(Some(drag.range()), cx);
            cx.notify();
            return;
        }
        let state = &mut self.timeline_nav.scrubber;
        if std::mem::take(&mut state.dragging) {
            if !state.bounds.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                state.hover = None;
            }
            cx.notify();
        }
    }

    fn toggle_timeline_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_timeline_calendar(window, cx) {
            return;
        }
        self.cancel_scrub_range(cx);
        let Some(model) = &self.timeline else { return };
        let current = self.scrubber_index().unwrap_or(0);
        // From Undated, open the oldest photographed month.
        self.timeline_nav.scrubber.calendar = model.archive.entries[..=current].iter().rev().find_map(|entry| {
            if let Stop::Dated(month) = entry.stop { Some(month) } else { None }
        });
        if self.timeline_nav.scrubber.calendar.is_some() {
            window.focus(&self.timeline_nav.scrubber.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn dismiss_timeline_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.timeline_nav.scrubber.calendar.take().is_none() {
            return false;
        }
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    fn calendar_jump(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_timeline_calendar(window, cx);
        let day = place.day.expect("a calendar selection has a date");
        Rc::make_mut(&mut self.timeline_nav.collapsed).remove(&super::layout::Period::Day(Some(day)).id());
        self.drill_timeline(Level::Days, place, cx);
        self.timeline_nav.scrubber.cursor = Some(Stop::Dated(month(day)));
    }

    pub(super) fn render_scrubber(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let t = theme(cx);
        let state = &self.timeline_nav.scrubber;
        let shown = &self.timeline.as_ref().unwrap().archive;
        let archive = state.range_drag.as_ref().map(|drag| &drag.archive)
            .or(state.range_archive.as_ref()).unwrap_or(shown).clone();
        let active = self.scrubber_index().and_then(|index| archive.index(shown.entries[index].stop));
        let hover = state.hover.map(|f| (f, archive.entry_at(f)));
        let tooltip = hover.map(|(f, entry)| {
            let text = if state.range_archive.is_some() {
                archive.date_at(f).map_or_else(|| entry.label(), |day| self.prefs.region().order.date(day))
            } else {
                format!("{} · {}", entry.label(), photo_count(entry.count))
            };
            let lift = state.bounds.get().map_or(0.0, |bounds| {
                let height = bounds.size.height.as_f32();
                (height * (1.0 - f) - t.controls.small).min(0.0)
            });
            (f, text, lift)
        }).filter(|_| state.range_drag.is_none());
        let range = state.range_drag.as_ref().map(RangeDrag::range)
            .or_else(|| state.range_archive.as_ref().and(self.filter.date_range));
        let range_band = range.and_then(|range| archive.range_band(range));
        let focus = state.bounds.clone();
        let trigger = state.trigger.clone();
        let current = active.map(|index| archive.entries[index].label());
        let calendar = self.render_timeline_calendar(shown, cx);
        let has_dates = archive.entries.iter().any(|entry| entry.stop != Stop::Undated);
        let range_armed = state.range_archive.is_some();
        let width = ui::scaled(WIDTH, cx);
        let ink = RailInk { accent: t.colors.accent.into(), text: p.text.into(), muted: p.text_muted.into(), border: p.border.into() };
        let caption = px(t.typography.caption);
        let scale = ui::scaled(1.0, cx).as_f32();
        let hover_stop = hover.map(|(_, entry)| entry.stop);
        div().w(width).flex_none().min_h_0().flex().flex_col().gap(px(t.spacing.small)).pr(px(t.spacing.small)).pb(px(t.spacing.medium))
            .when(has_dates, |e| e.child(
                div().relative().debug_selector(|| "timeline-calendar-toggle".into())
                    .child(canvas(move |bounds, _, _| trigger.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
                    .child(Button::new("Calendar").id(ui::id("timeline-calendar")).size(Size::Small).variant(Variant::Secondary)
                        .aria_label("Open Timeline calendar").on_activate({
                            let app = cx.entity().downgrade();
                            move |window, cx| { app.update(cx, |app, cx| app.toggle_timeline_calendar(window, cx)).ok(); }
                        })),
            ))
            .child(div().id("timeline-scrubber").debug_selector(|| "timeline-scrubber".into()).relative()
                .flex_1().min_h_0().cursor_pointer()
                .aria_label(format!("Timeline scrubber. {}", current.unwrap_or_default()))
                .child(canvas(move |bounds, _, _| focus.set(Some(bounds)), move |bounds, _, window, cx| {
                    if let Some((first, last)) = range_band {
                        let start = bounds.top() + bounds.size.height * first;
                        let fill_bounds = Bounds::new(point(bounds.left(), start), size(bounds.size.width, bounds.size.height * (last - first)));
                        window.paint_quad(fill(fill_bounds, ink.accent.opacity(0.22)));
                    }
                    paint_rail(&archive, active, hover_stop, ink, caption, scale, bounds, window, cx);
                }).absolute().inset_0())
                .when_some(state.range_drag.as_ref().map(RangeDrag::range), |e, range| e.child(
                    div().absolute().top_0().right(px(width.as_f32() + t.spacing.xsmall))
                        .debug_selector(|| "timeline-range-preview".into())
                        .h(px(t.controls.small)).px(px(t.spacing.small)).flex().items_center().whitespace_nowrap()
                        .rounded(px(t.radii.small)).bg(p.elevated).border_1().border_color(p.border)
                        .text_color(p.text).text_size(caption).child(range.label(self.prefs.region().order)),
                ))
                .when_some(tooltip, |e, (y, text, lift)| e.child(
                    div().absolute().top(relative(y)).mt(px(lift)).right(px(width.as_f32() + t.spacing.xsmall))
                        .debug_selector(|| "timeline-scrub-tooltip".into())
                        .h(px(t.controls.small)).px(px(t.spacing.small)).flex().items_center().whitespace_nowrap()
                        .rounded(px(t.radii.small)).bg(p.elevated).border_1().border_color(p.border)
                        .text_color(p.text).text_size(caption).child(text),
                ))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::start_scrub))
                .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                    if !app.timeline_nav.scrubber.dragging {
                        app.timeline_nav.scrubber.hover = app.timeline_nav.scrubber.fraction(event.position);
                        cx.notify();
                    }
                }))
                .on_hover(cx.listener(|app, hovered: &bool, _, cx| {
                    if !hovered && !app.timeline_nav.scrubber.dragging && app.timeline_nav.scrubber.hover.take().is_some() {
                        cx.notify();
                    }
                })))
            .when(has_dates, |e| e.child(
                div().debug_selector(|| "timeline-range-mode".into()).child(
                    Button::new("Range").id(ui::id("timeline-range")).size(Size::Small)
                        .variant(if range_armed { Variant::Default } else { Variant::Secondary })
                        .aria_label(if range_armed { "Cancel date range selection" } else { "Choose a date range on the Timeline scrubber" })
                        .on_activate(super::toggler(cx, Self::toggle_scrub_range)),
                ),
            ))
            .children(calendar)
    }

    fn render_timeline_calendar(&self, archive: &Archive, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.timeline_nav.scrubber;
        let key = state.calendar?;
        let bounds = state.trigger.get()?;
        let index = archive.index(Stop::Dated(key)).or_else(|| archive.index(archive.entries.first()?.stop))?;
        let entry = &archive.entries[index];
        let Stop::Dated((year, month)) = entry.stop else { return None };
        let first = NaiveDate::from_ymd_opt(year, u32::from(month) + 1, 1)?;
        let count = entry.days.values().map(|day| day.count).max().unwrap_or(1);
        let prev = index.checked_sub(1).map(|i| archive.entries[i].stop);
        let next = archive.entries.get(index + 1).map(|entry| entry.stop);
        let p = palette(cx);
        let t = theme(cx);
        let cell = ui::scaled(32.0, cx);
        let gap = px(t.spacing.xsmall);
        let trigger = state.trigger.clone();
        let step = |stop, text, id: &'static str, label, cx: &Context<Laika>| {
            let target = match stop { Some(Stop::Dated(key)) => Some(key), _ => None };
            div().debug_selector(move || id.into()).child(Button::new(text).id(ui::id(id)).size(Size::Small).variant(Variant::Ghost)
                .aria_label(label).disabled(target.is_none()).on_activate(super::toggler(cx, move |app, cx| {
                    if let Some(target) = target {
                        app.timeline_nav.scrubber.calendar = Some(target);
                        cx.notify();
                    }
                })))
        };
        let region = self.prefs.region();
        let start = region.week.offset();
        let weekday = (first.weekday().num_days_from_monday() as usize + 7 - start) % 7;
        let mut weekdays = ["M", "T", "W", "T", "F", "S", "S"];
        weekdays.rotate_left(start);
        let panel = div().id("timeline-calendar-popover").debug_selector(|| "timeline-calendar-popover".into())
            .role(gpui_pre::accesskit::Role::Dialog).aria_label("Timeline calendar")
            .key_context("TimelineCalendar").track_focus(&state.focus)
            .occlude().flex().flex_col().gap(gap).p(px(t.spacing.medium)).rounded(px(t.radii.medium))
            .bg(p.elevated).border_1().border_color(p.border)
            .on_mouse_down_out(cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                if !trigger.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                    app.dismiss_timeline_calendar(window, cx);
                }
            }))
            .child(div().flex().items_center().justify_between().gap(gap)
                .child(step(next, "‹", "timeline-calendar-older", "Older photographed month", cx))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(entry.label()))
                .child(step(prev, "›", "timeline-calendar-newer", "Newer photographed month", cx)))
            .child(div().flex().gap(gap).children(weekdays.map(|day| {
                div().w(cell).text_center().text_size(px(t.typography.caption)).text_color(p.text_muted).child(day)
            })))
            .children((0..6).map(|week| {
                div().flex().gap(gap).children((0..7).map(|column| {
                    let day = (week * 7 + column + 1) as i32 - weekday as i32;
                    let date = u32::try_from(day).ok().and_then(|day| first.with_day(day));
                    if let Some((date, day)) = date.and_then(|date| entry.days.get(&date).map(|day| (date, *day))) {
                        let label = format!("{} · {}", region.order.weekday(date), photo_count(day.count));
                        let heat = 0.15 + 0.55 * density(day.count, count);
                        let app = cx.entity().downgrade();
                        let jump = Rc::new(move |window: &mut Window, cx: &mut gpui_pre::App| {
                            app.update(cx, |app, cx| app.calendar_jump(day.first, window, cx)).ok();
                        });
                        let click = jump.clone();
                        let id = format!("timeline-calendar-date-{date}");
                        let button = div().id(gpui_pre::SharedString::from(id.clone())).debug_selector(move || id.clone())
                            .role(gpui_pre::accesskit::Role::Button).aria_label(label.clone())
                            .key_context(button::KEY_CONTEXT).tab_index(0).cursor_pointer()
                            .size(cell).flex().items_center().justify_center().rounded(px(t.radii.small))
                            .bg(Hsla::from(t.colors.accent).opacity(heat))
                            .border_1().border_color(p.border)
                            .hover(move |e| e.border_color(p.text))
                            .focus_visible(move |e| e.border_color(t.colors.focus))
                            .child(date.day().to_string())
                            .on_click(move |_, window, cx| click(window, cx))
                            .on_action(move |_: &button::Activate, window, cx| jump(window, cx));
                        Tooltip::attach(button, label).into_any_element()
                    } else {
                        div().size(cell).flex().items_center().justify_center().text_color(p.text_muted)
                            .children(date.map(|date| date.day().to_string())).into_any_element()
                    }
                }))
            }));
        Some(deferred(anchored().anchor(Anchor::TopRight).position_mode(AnchoredPositionMode::Window)
            .position(point(bounds.right(), bounds.bottom() + gap)).snap_to_window_with_margin(px(t.spacing.medium))
            .child(panel)).with_priority(mkit::core::overlay::layer::POPOVER).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::layout::Counts;

    #[test]
    fn density_counts_months_and_shooting_days_independently_of_row_geometry() {
        let frame = |id, date: Option<(i32, u32, u32)>, total| Frame {
            place: Place { photo: id, day: date.and_then(|(y, m, d)| NaiveDate::from_ymd_opt(y, m, d)) },
            counts: Counts { total, ..Default::default() }, stack_members: None, stack: None,
            aspect: 1.0, rank: (true, false, 0),
        };
        let archive = Archive::new(&[
            frame(0, Some((2028, 10, 19)), 3),
            frame(1, Some((2027, 4, 11)), 3_000),
            frame(2, Some((2027, 4, 20)), 1),
            frame(3, Some((2028, 7, 2)), 40),
            frame(4, None, 5_000),
        ]);
        assert_eq!(archive.peak, 3001, "undated photos do not lower the contrast of dated months");
        let stops: Vec<_> = archive.entries.iter().map(|entry| (entry.stop, entry.count)).collect();
        assert_eq!(stops, [(Stop::Dated((2028, 9)), 3), (Stop::Dated((2028, 6)), 40), (Stop::Dated((2027, 3)), 3001), (Stop::Undated, 5000)]);
        let busy = archive.entry_at(archive.fraction(2));
        assert_eq!(busy.days[&NaiveDate::from_ymd_opt(2027, 4, 11).unwrap()].count, 3_000);
        assert_eq!(busy.first.photo, 2);
        assert_eq!(density(busy.count, archive.peak), 1.0);
        assert!(density(40, archive.peak) < 0.2 && density(3, archive.peak) < density(40, archive.peak));
        assert_eq!(archive.travel(0, Travel::MonthDown), stops[1].0);
        assert_eq!(archive.travel(0, Travel::YearDown), stops[2].0);
        assert_eq!(archive.travel(2, Travel::YearUp), stops[0].0);
        assert_eq!(archive.travel(0, Travel::Oldest), Stop::Undated);
    }
}

fn month_label((year, month): Month) -> String {
    format!("{} {year}", super::MONTHS[month as usize])
}

fn density(count: usize, peak: usize) -> f32 {
    (count as f32 / peak.max(1) as f32).min(1.0).sqrt()
}

#[derive(Clone, Copy)]
struct RailInk {
    accent: Hsla,
    text: Hsla,
    muted: Hsla,
    border: Hsla,
}

fn paint_rail(
    archive: &Archive, active: Option<usize>, hover: Option<Stop>, ink: RailInk, caption: Pixels,
    scale: f32, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui_pre::App,
) {
    let height = bounds.size.height;
    let rail = bounds.right() - px(5.0 * scale);
    window.paint_quad(fill(Bounds::new(point(rail, bounds.top()), size(px(1.0), height)), ink.border));
    let bar_height = (height / archive.entries.len() as f32 * 0.65).clamp(px(1.0), px(4.0 * scale));
    let max_width = 32.0 * scale;
    // Paint the busiest mark last so it remains visible when dense months share a pixel.
    let mut peak = None;
    let mut year = None;
    let mut label_bottom = bounds.top();
    for (index, entry) in archive.entries.iter().enumerate() {
        let y = bounds.top() + height * archive.fraction(index);
        let length = if entry.stop == Stop::Undated { 3.0 * scale }
            else { 3.0 * scale + (max_width - 3.0 * scale) * density(entry.count, archive.peak) };
        let mark = Bounds::new(point(rail - px(length), y - bar_height * 0.5), size(px(length), bar_height));
        let loud = entry.stop != Stop::Undated && entry.count == archive.peak;
        let color = if hover == Some(entry.stop) { ink.text }
            else if loud { ink.accent } else { ink.muted.opacity(0.8) };
        if loud {
            peak = Some((mark, color));
        }
        window.paint_quad(fill(mark, color));
        if let Stop::Dated((this_year, _)) = entry.stop
            && year != Some(this_year)
        {
            year = Some(this_year);
            let top = (y - caption * 0.5).max(bounds.top());
            if top >= label_bottom && top + caption <= bounds.bottom() {
                let label = this_year.to_string();
                let run = TextRun { len: label.len(), font: font(ui::SANS), color: ink.muted,
                    background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(label.into(), caption, &[run], None);
                let _ = line.paint(point(bounds.left(), top), caption, TextAlign::Left, None, window, cx);
                label_bottom = top + caption + px(8.0 * scale);
            }
        }
    }
    if let Some((mark, color)) = peak {
        window.paint_quad(fill(mark, color));
    }
    if let Some(index) = active {
        let y = bounds.top() + height * archive.fraction(index);
        window.paint_quad(fill(Bounds::new(point(rail + px(2.0 * scale), y - px(3.0)), size(px(3.0 * scale), px(6.0))), ink.text));
    }
}
