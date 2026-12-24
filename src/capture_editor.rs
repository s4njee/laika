//! Batch capture-clock corrections and a preview of their camera-local Timeline dates.

use std::collections::{BTreeMap, HashMap};

use chrono::{FixedOffset, LocalResult, NaiveDate, Offset, TimeZone};
use gpui_pre::{AppContext, Context, Entity, IntoElement, Subscription, WeakEntity, Window, div, prelude::*, px};
use mkit::button::{Button, Size, Variant};
use mkit::combobox::{self, Combobox};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::segmented_control::{self, Item, SegmentedControl};
use mkit::text_field::{self, TextField};

use crate::app::Laika;
use crate::capture_time::{CaptureTime, exif_offset};
use crate::catalog::{Catalog, PhotoId};
use crate::metadata;

pub(crate) const EDIT_LABEL: &str = "edit capture time";

#[derive(Clone, Copy)]
struct Shot {
    id: PhotoId,
    time: Option<CaptureTime>,
}

#[derive(Clone, Copy)]
enum Zone {
    Fixed(FixedOffset),
    Named(chrono_tz::Tz),
}

impl Zone {
    fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("UTC") || text == "Z" {
            return Ok(Self::Fixed(FixedOffset::east_opt(0).unwrap()));
        }
        if let Some(offset) = exif_offset(text).and_then(FixedOffset::east_opt) {
            return Ok(Self::Fixed(offset));
        }
        text.parse().map(Self::Named).map_err(|_| "Enter a time zone such as America/Los_Angeles or a UTC offset such as +05:30.".into())
    }

    fn assign(self, time: CaptureTime) -> Result<CaptureTime, String> {
        let offset = match self {
            Self::Fixed(offset) => offset.local_minus_utc(),
            Self::Named(zone) => match zone.from_local_datetime(&time.local_clock()) {
                LocalResult::Single(zoned) => zoned.offset().fix().local_minus_utc(),
                LocalResult::Ambiguous(..) => return Err(format!(
                    "{} occurs twice in that zone. Enter the intended UTC offset.",
                    time.local_clock().format("%Y-%m-%d %H:%M:%S"),
                )),
                LocalResult::None => return Err(format!(
                    "{} does not occur in that zone. Shift the clock first or enter a UTC offset.",
                    time.local_clock().format("%Y-%m-%d %H:%M:%S"),
                )),
            },
        };
        if offset % 60 != 0 {
            return Err("That historical time-zone offset includes seconds. Enter a UTC offset in whole minutes for XMP.".into());
        }
        CaptureTime::from_local_seconds(time.local_seconds(), Some(offset)).ok_or_else(outside_range)
    }
}

enum Operation {
    Shift(i64),
    Zone(Zone),
    Exact(CaptureTime),
    Sync { clock: PhotoId, reference: Shot },
}

#[derive(Clone, Copy)]
struct Change {
    shot: Shot,
    after: CaptureTime,
}

struct Plan {
    changes: Vec<Change>,
    undated: usize,
    reference: Option<Shot>,
}

fn outside_range() -> String {
    "The correction moves at least one capture time outside the supported date range.".into()
}

fn shift(time: CaptureTime, seconds: i64) -> Result<CaptureTime, String> {
    time.local_seconds().checked_add(seconds)
        .and_then(|local| CaptureTime::from_local_seconds(local, time.offset_seconds()))
        .ok_or_else(outside_range)
}

fn shift_seconds(input: &str) -> Option<i64> {
    let input = input.trim();
    if !input.contains(':') {
        let seconds = (input.parse::<f64>().ok()? * 3600.0).round();
        return (seconds.is_finite() && seconds.abs() < i64::MAX as f64).then_some(seconds as i64);
    }
    let (unsigned, negative) = if let Some(value) = input.strip_prefix('-') {
        (value, true)
    } else {
        (input.strip_prefix('+').unwrap_or(input), false)
    };
    let mut parts = unsigned.split(':');
    let hours = parts.next()?.parse::<u64>().ok()?;
    let minutes = parts.next()?.parse::<u64>().ok()?;
    let seconds = parts.next().map_or(Some(0), |value| value.parse::<u64>().ok())?;
    if minutes >= 60 || seconds >= 60 || parts.next().is_some() {
        return None;
    }
    let total = i64::try_from(hours.checked_mul(3600)?.checked_add(minutes * 60 + seconds)?).ok()?;
    Some(if negative { -total } else { total })
}

fn make_plan(shots: &[Shot], mode: Operation) -> Result<Plan, String> {
    let first = shots.iter().filter_map(|shot| shot.time).min_by_key(|time| time.order_seconds());
    let mut plan = Plan { changes: Vec::new(), undated: 0, reference: None };
    let sync = if let Operation::Sync { clock, reference } = mode {
        let source = shots.iter().find(|shot| shot.id == clock).and_then(|shot| shot.time);
        let Some((source, actual)) = source.zip(reference.time) else { return Err("Choose two matching photos with capture times.".into()) };
        if clock == reference.id {
            return Err("Choose a different photo for the reference.".into());
        }
        let elapsed = if source.offset_seconds().is_some() && actual.offset_seconds().is_some() {
            actual.order_seconds() - source.order_seconds()
        } else {
            actual.local_seconds() - source.local_seconds()
        };
        plan.reference = Some(reference);
        Some((elapsed, reference.id))
    } else { None };
    if first.is_none() && !matches!(mode, Operation::Exact(_) if shots.len() == 1) {
        return Err("Select a dated photo for this correction, or set an exact time on one undated photo.".into());
    }
    for &shot in shots {
        if sync.is_some_and(|(_, id)| id == shot.id) {
            continue;
        }
        let after = match (shot.time, &mode) {
            (None, Operation::Exact(exact)) if shots.len() == 1 => *exact,
            (None, _) => {
                plan.undated += 1;
                continue;
            }
            (Some(time), Operation::Shift(seconds)) => shift(time, *seconds)?,
            (Some(time), Operation::Zone(zone)) => zone.assign(time)?,
            (Some(time), Operation::Exact(exact)) => {
                let first = first.expect("at least this shot is dated");
                let target = CaptureTime::from_local_seconds(exact.local_seconds(), exact.offset_seconds().or(first.offset_seconds()))
                    .ok_or_else(outside_range)?;
                let delta = time.order_seconds() - first.order_seconds();
                let seconds = target.order_seconds().checked_add(delta).ok_or_else(outside_range)?;
                CaptureTime::from_utc_seconds(seconds, exact.offset_seconds().or(time.offset_seconds())).ok_or_else(outside_range)?
            }
            (Some(time), Operation::Sync { .. }) => shift(time, sync.unwrap().0)?,
        };
        if shot.time != Some(after) {
            plan.changes.push(Change { shot, after });
        }
    }
    Ok(plan)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Shift,
    Zone,
    Exact,
    Sync,
}

struct Panel {
    app: WeakEntity<Laika>,
    generation: u64,
    shots: Vec<Shot>,
    references: HashMap<PhotoId, CaptureTime>,
    first_name: String,
    at_four: bool,
    mode: Mode,
    methods: Entity<SegmentedControl>,
    shift: Entity<TextField>,
    zone: Entity<TextField>,
    exact: Entity<TextField>,
    clock: Entity<Combobox>,
    reference: Entity<Combobox>,
    _subscribers: Vec<Subscription>,
}

impl Panel {
    fn operation(&self, cx: &Context<Self>) -> Result<Operation, String> {
        match self.mode {
            Mode::Shift => shift_seconds(self.shift.read(cx).text()).map(Operation::Shift)
                .ok_or_else(|| "Enter signed hours or a duration such as -00:12:30.".into()),
            Mode::Zone => Zone::parse(self.zone.read(cx).text()).map(Operation::Zone),
            Mode::Exact => CaptureTime::parse_metadata(self.exact.read(cx).text()).map(Operation::Exact)
                .ok_or_else(|| "Enter a date and time such as 2026-04-17 14:30:00.".into()),
            Mode::Sync => {
                let id = |field: &Entity<Combobox>| field.read(cx).value().and_then(|value| value.parse().ok());
                let clock = id(&self.clock);
                let reference = id(&self.reference).and_then(|id| Some(Shot { id, time: Some(*self.references.get(&id)?) }));
                clock.zip(reference).map(|(clock, reference)| Operation::Sync { clock, reference })
                    .ok_or_else(|| "Choose one matching photo from each camera.".into())
            }
        }
    }

    fn plan(&self, cx: &Context<Self>) -> Result<Plan, String> {
        make_plan(&self.shots, self.operation(cx)?)
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(plan) = self.plan(cx) else { return };
        if plan.changes.is_empty() {
            return;
        }
        let generation = self.generation;
        self.app.update(cx, |app, cx| {
            if generation != app.generation {
                return;
            }
            window.focus(&app.focus, cx);
            if self.shots.iter().chain(plan.reference.iter()).any(|shot| {
                !app.catalog.contains(shot.id) || app.catalog.photo(shot.id).capture_time != shot.time
            }) {
                app.close_history_dialog(cx);
                app.show_notice("Capture times changed while the editor was open. Open it again to review the new times.", cx);
                return;
            }
            app.close_history_dialog(cx);
            app.apply_capture_dates(&plan.changes, cx);
        }).ok();
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::ui::palette(cx);
        let t = crate::ui::theme(cx);
        let muted = |text: String| div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(text);
        let plan = self.plan(cx);
        let can_apply = plan.as_ref().is_ok_and(|plan| !plan.changes.is_empty());
        let preview = plan.map(|plan| {
            let mut moves = BTreeMap::new();
            for change in &plan.changes {
                let from = change.shot.time.map(|time| time.day(self.at_four));
                let to = change.after.day(self.at_four);
                *moves.entry((from, to)).or_insert(0usize) += 1;
            }
            let date = |day: Option<NaiveDate>| day.map_or_else(|| "Undated".into(), |date| date.format("%b %-d, %Y").to_string());
            div().flex().flex_col().gap(px(t.spacing.xsmall))
                .when(plan.changes.is_empty(), |e| e.child(muted("These settings leave the capture times unchanged.".into())))
                .when_some(plan.changes.first(), |e, first| {
                    let before = first.shot.time.map_or_else(|| "Undated".into(), CaptureTime::xmp_date);
                    e.child(muted(format!("{before} → {}", first.after.xmp_date())))
                })
                .when(plan.undated > 0, |e| e.child(muted(format!("{} undated photos will stay unchanged.", plan.undated))))
                .child(div().id("capture-preview-scroll").max_h(px(148.0)).overflow_y_scroll()
                    .children(moves.into_iter().map(|((before, after), count)| {
                        div().flex().justify_between().gap(px(t.spacing.small)).text_size(px(t.typography.caption))
                            .child(format!("{} → {}", date(before), date(Some(after))))
                            .child(format!("{count}"))
                    }))).into_any_element()
        }).unwrap_or_else(|message| muted(message).into_any_element());
        let label = |text| div().text_size(px(t.typography.caption)).child(text);
        div().w(px(480.0)).max_w_full().flex().flex_col().gap(px(t.spacing.medium))
            .child(muted(format!("{} selected · First by capture time {}", self.shots.len(), self.first_name)))
            .child(div().debug_selector(|| "capture-method".into()).child(self.methods.clone()))
            .map(|body| match self.mode {
                Mode::Shift => body.child(div().debug_selector(|| "capture-shift".into()).child(self.shift.clone())),
                Mode::Zone => body.child(div().debug_selector(|| "capture-zone".into()).child(self.zone.clone()))
                    .child(muted("Keeps the camera’s clock reading and corrects its UTC offset.".into())),
                Mode::Exact => body.child(div().debug_selector(|| "capture-exact".into()).child(self.exact.clone()))
                    .child(muted("Sets the first capture time and preserves the intervals between photos.".into())),
                Mode::Sync => body.child(muted("Select photos from the camera to adjust, then identify the matching shot and its reference. If either time zone is unknown, Laika compares camera clocks.".into()))
                    .child(label("Matching photo from the selection"))
                    .child(div().debug_selector(|| "capture-sync-clock".into()).child(self.clock.clone()))
                    .child(label("Reference photo"))
                    .child(div().debug_selector(|| "capture-sync-reference".into()).child(self.reference.clone())),
            })
            .child(div().debug_selector(|| "capture-preview".into()).flex().flex_col().gap(px(t.spacing.xsmall))
                .p(px(t.spacing.small)).rounded(px(t.radii.small)).bg(p.muted)
                .child(format!("Timeline preview · {}", if self.at_four { "day starts at 04:00" } else { "day starts at midnight" }))
                .child(preview))
            .child(div().flex().justify_end().gap(px(t.spacing.small))
                .child(Button::new("Cancel").id(crate::ui::id("capture-cancel")).variant(Variant::Ghost).size(Size::Small)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        panel.app.update(cx, |app, cx| {
                            window.focus(&app.focus, cx);
                            app.close_history_dialog(cx);
                        }).ok();
                    })))
                .child(div().debug_selector(|| "capture-apply".into()).child(
                    Button::new("Apply").id(crate::ui::id("capture-apply")).size(Size::Small).disabled(!can_apply)
                        .on_click(cx.listener(|panel, _, window, cx| panel.apply(window, cx))),
                )))
    }
}

fn options(catalog: &Catalog, ids: impl IntoIterator<Item = PhotoId>) -> Vec<combobox::OptionItem> {
    ids.into_iter().filter_map(|id| {
        let photo = catalog.photo(id);
        let time = photo.capture_time?;
        let camera = if photo.exif.camera.is_empty() { &photo.folder } else { &photo.exif.camera };
        Some(combobox::OptionItem::new(id.to_string(), format!("{} · {} · {camera}", photo.name, time.xmp_date())))
    }).collect()
}

impl Laika {
    pub(crate) fn open_capture_time(&mut self, cx: &mut Context<Self>) {
        if self.history_dialog.is_some() || !self.has_photos() {
            return;
        }
        let ids = self.selected_photos();
        let mut shots: Vec<_> = ids.iter().copied().filter(|&id| self.catalog.contains(id))
            .map(|id| Shot { id, time: self.catalog.photo(id).capture_time }).collect();
        if shots.is_empty() {
            return;
        }
        shots.sort_by_key(|shot| (shot.time.map_or(i64::MAX, CaptureTime::order_seconds), shot.id));
        let first = shots[0];
        let first_name = self.catalog.photo(first.id).name.clone();
        let default_exact = first.time.map_or_else(String::new, |time| time.local_clock().format("%Y-%m-%d %H:%M:%S").to_string());
        let clock_options = options(&self.catalog, shots.iter().map(|shot| shot.id));
        let reference_options = options(&self.catalog, self.catalog.photos().iter().map(|photo| photo.id));
        let references = self.catalog.photos().iter().filter_map(|photo| Some((photo.id, photo.capture_time?))).collect();
        let app = cx.entity().downgrade();
        let generation = self.generation;
        let at_four = self.timeline_starts_at_four;
        let panel = cx.new(|cx| {
            let methods = cx.new(|_| SegmentedControl::controlled("Capture-time correction", vec![
                Item::new("shift", "Shift"), Item::new("zone", "Time zone"),
                Item::new("exact", "Exact time"), Item::new("sync", "Sync cameras"),
            ], Some("shift".into())));
            let shift = cx.new(|cx| TextField::new(cx).with_label("Shift by hours or hours:minutes:seconds").with_placeholder("+7"));
            let zone = cx.new(|cx| TextField::new(cx).with_label("Time zone or UTC offset").with_placeholder("America/Los_Angeles or +05:30"));
            let exact = cx.new(|cx| {
                let mut field = TextField::new(cx).with_label("First photo’s date and time").with_placeholder("YYYY-MM-DD HH:MM:SS");
                field.set_value(default_exact, cx);
                field.select_all();
                field
            });
            let clock = cx.new(|_| Combobox::new("Search selected photos", clock_options, None));
            let reference = cx.new(|_| Combobox::new("Search catalog photos", reference_options, None));
            let mut subscribers = vec![cx.subscribe(&methods, |panel: &mut Panel, control, changed: &segmented_control::ValueChanged, cx| {
                panel.mode = match changed.0.as_deref() {
                    Some("zone") => Mode::Zone,
                    Some("exact") => Mode::Exact,
                    Some("sync") => Mode::Sync,
                    _ => Mode::Shift,
                };
                control.update(cx, |control, cx| control.set_value(changed.0.clone(), cx));
                cx.notify();
            })];
            for field in [&shift, &zone, &exact] {
                subscribers.push(cx.subscribe(field, |_, _, _: &text_field::InputChanged, cx| cx.notify()));
            }
            for picker in [&clock, &reference] {
                subscribers.push(cx.subscribe(picker, |_, _, _: &combobox::OptionSelected, cx| cx.notify()));
            }
            Panel { app, generation, shots, references, first_name, at_four, mode: Mode::Shift,
                methods, shift, zone, exact, clock, reference, _subscribers: subscribers }
        });
        let focus = self.focus.clone();
        let dialog = cx.new(|_| Dialog::with_content("Edit Capture Time", move || panel.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |app, _, change: &OpenChanged, cx| {
            if !change.0 {
                app.close_history_dialog(cx);
            }
        });
        self.history_dialog = Some((dialog, subscription));
        cx.notify();
    }

    fn apply_capture_dates(&mut self, changes: &[Change], cx: &mut Context<Self>) {
        let dates: HashMap<_, _> = changes.iter().map(|change| (change.shot.id, change.after)).collect();
        let ids: Vec<_> = changes.iter().map(|change| change.shot.id).collect();
        let sidecars = ids.iter().filter(|&&id| metadata::writable_path(self.catalog.photo(id)).is_some()).count();
        self.mark_photos(&ids, EDIT_LABEL, None, cx, |photo| {
            photo.set_capture_time(Some(dates[&photo.id]));
            photo.queue_capture_time_sync();
        });
        if self.date_limited() {
            self.reconcile_date_selection(cx);
        }
        self.reveal_pending = true;
        let count = changes.len();
        let suffix = if sidecars == 0 { " in the catalog" } else { "" };
        self.show_notice(format!("Corrected capture times for {count} photo{}{suffix}", if count == 1 { "" } else { "s" }), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(id: PhotoId, value: &str) -> Shot {
        Shot { id, time: CaptureTime::parse_metadata(value) }
    }

    #[test]
    fn exact_time_follows_elapsed_intervals_and_sets_an_undated_photo() {
        let shots = [shot(0, "2026-04-16T19:30:00-07:00"), shot(1, "2026-04-17T11:32:30+09:00")];
        let exact = CaptureTime::parse_metadata("2026-04-18T03:00:00+05:30").unwrap();
        let plan = make_plan(&shots, Operation::Exact(exact)).unwrap();
        assert_eq!(plan.changes[0].after, exact);
        assert_eq!(plan.changes[1].after.xmp_date(), "2026-04-18T03:02:30+05:30");
        let plan = make_plan(&[shot(2, "")], Operation::Exact(exact)).unwrap();
        assert_eq!(plan.changes[0].after, exact);
        assert!(make_plan(&[shot(2, ""), shot(3, "")], Operation::Exact(exact)).is_err());
    }

    #[test]
    fn named_time_zones_follow_each_date_and_reject_ambiguous_or_missing_hours() {
        let zone = Zone::parse("America/Los_Angeles").unwrap();
        let shots = [shot(0, "2026-01-17T09:00:00"), shot(1, "2026-07-17T09:00:00")];
        let plan = make_plan(&shots, Operation::Zone(zone)).unwrap();
        assert_eq!(plan.changes[0].after.xmp_date(), "2026-01-17T09:00:00-08:00");
        assert_eq!(plan.changes[1].after.xmp_date(), "2026-07-17T09:00:00-07:00");
        assert!(make_plan(&[shot(0, "2026-11-01T01:30:00")], Operation::Zone(zone)).is_err());
        assert!(make_plan(&[shot(0, "2026-03-08T02:30:00")], Operation::Zone(zone)).is_err());
        assert_eq!(shift_seconds("-00:12:30"), Some(-750));
        assert_eq!(shift_seconds("+7.5"), Some(27_000));
    }

    #[test]
    fn sync_uses_the_matching_moment_and_leaves_the_reference_alone() {
        let pair = [
            shot(0, "2026-04-16T21:15:00-07:00"),
            shot(1, "2026-04-17T13:15:47+09:00"),
            shot(2, "2026-04-16T22:00:00-07:00"),
        ];
        let plan = make_plan(&pair, Operation::Sync { clock: 0, reference: pair[1] }).unwrap();
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(plan.changes[0].after.order_seconds(), pair[1].time.unwrap().order_seconds());
        assert_eq!(plan.changes[1].after.xmp_date(), "2026-04-16T22:00:47-07:00");
        let unknown = shot(3, "2026-04-16T21:14:58");
        let plan = make_plan(&[pair[0]], Operation::Sync { clock: 0, reference: unknown }).unwrap();
        assert_eq!(plan.changes[0].after.xmp_date(), "2026-04-16T21:14:58-07:00");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn capture_sidecars_round_trip_on_import_and_keep_originals_and_other_xmp() {
        let folder = tempfile::tempdir().unwrap();
        let jpeg = folder.path().join("paired.jpg");
        let raw = folder.path().join("paired.arw");
        image::RgbImage::new(12, 8).save(&jpeg).unwrap();
        std::fs::write(&raw, b"raw fixture").unwrap();
        let original = std::fs::read(&jpeg).unwrap();
        let jpeg_packet = metadata::sidecar_path(&jpeg);
        let raw_packet = metadata::sidecar_path(&raw);
        assert_ne!(jpeg_packet, raw_packet);
        std::fs::write(&raw_packet, br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#).unwrap();
        let date = CaptureTime::parse_metadata("2026-04-17T01:15:30+05:45");
        let stamp = metadata::stamp(&jpeg);
        metadata::write_capture_date(&jpeg, date).unwrap();
        metadata::write_capture_date(&raw, date).unwrap();
        assert_ne!(metadata::stamp(&jpeg), stamp);
        assert_eq!(crate::ingest::probe(&jpeg).unwrap().capture_time, date);
        assert_eq!(metadata::read(&raw, None).unwrap().0.rating, 4);
        assert_eq!(metadata::read(&raw, None).unwrap().0.capture_time, date);
        assert_eq!(std::fs::read(&raw).unwrap(), b"raw fixture");
        assert_eq!(std::fs::read(&jpeg).unwrap(), original);
        metadata::write_capture_date(&raw, None).unwrap();
        assert_eq!(metadata::read(&raw, None).unwrap().0.rating, 4);
        assert_eq!(metadata::read(&raw, None).unwrap().0.capture_time, None);
    }
}
