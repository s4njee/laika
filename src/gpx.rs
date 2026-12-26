//! GPX track segments stay separate. Matching never extrapolates across a gap.
use chrono::{FixedOffset, LocalResult, TimeZone};
use gpui_pre::{
    AnyElement, AppContext, Context, Entity, IntoElement, PathPromptOptions, Window, div,
    prelude::*, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::text_field::TextField;

use crate::settings::ACCEPT_PLACE_NAMES;
use crate::app::Laika;
use crate::capture_time::{CaptureTime, exif_offset};
use crate::catalog::PhotoId;
use crate::geo::{Gps, Location, Provenance};
use crate::ui;

#[derive(Clone, Copy, Debug)]
struct Point {
    at: i64,
    gps: Gps,
}
type Segment = Vec<Point>;

struct Panel {
    zone: Entity<TextField>,
    offset: Entity<TextField>,
    gap: Entity<TextField>,
}

#[derive(Default)]
pub(crate) struct Tracks {
    segments: Vec<Segment>,
    files: usize,
    panel: Option<Panel>,
    pub(crate) preview: Vec<(PhotoId, Gps, CaptureTime)>,
    adjust_clock: bool,
}

impl Tracks {
    pub(crate) fn paths(&self) -> Vec<Vec<(Gps, f32)>> {
        self.segments
            .iter()
            .map(|track| {
                let start = track[0].at;
                let span = (track.last().unwrap().at - start).max(1);
                track
                    .iter()
                    .map(|point| (point.gps, (point.at - start) as f32 / span as f32))
                    .collect()
            })
            .collect()
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse(text: &str) -> Result<Vec<Segment>, String> {
    let tree = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    if tree.root_element().tag_name().name() != "gpx" {
        return Err("The file is not GPX.".into());
    }
    let mut segments = Vec::new();
    for segment in tree
        .descendants()
        .filter(|node| node.has_tag_name("trkseg") || node.has_tag_name("rte"))
    {
        let mut points: Vec<_> = segment
            .children()
            .filter_map(|point| {
                if !point.has_tag_name("trkpt") && !point.has_tag_name("rtept") {
                    return None;
                }
                let field = |name| {
                    point
                        .children()
                        .find(|child| child.has_tag_name(name))?
                        .text()
                };
                let time = chrono::DateTime::parse_from_rfc3339(field("time")?)
                    .ok()?
                    .timestamp();
                let gps = Gps::new(
                    point.attribute("lat")?.parse().ok()?,
                    point.attribute("lon")?.parse().ok()?,
                )?;
                Some(Point {
                    at: time,
                    gps: gps.with_details(field("ele").and_then(|s| s.parse().ok()), None),
                })
            })
            .collect();
        points.sort_by_key(|pt| pt.at);
        points.dedup_by_key(|pt| pt.at);
        if !points.is_empty() {
            segments.push(points);
        }
    }
    if segments.is_empty() {
        return Err("No track points with timestamps were found.".into());
    }
    Ok(segments)
}

fn interpolate(segments: &[Segment], at: i64, max_gap: i64) -> Option<Gps> {
    segments
        .iter()
        .filter_map(|segment| {
            let index = segment.partition_point(|point| point.at < at);
            let after = segment.get(index)?;
            if after.at == at {
                return Some((0, after.gps));
            }
            let before = segment.get(index.checked_sub(1)?)?;
            let gap = after.at - before.at;
            if gap > max_gap {
                return None;
            }
            let fraction = (at - before.at) as f64 / gap as f64;
            let latitude = before.gps.lat + (after.gps.lat - before.gps.lat) * fraction;
            let delta = (after.gps.lon - before.gps.lon + 180.0).rem_euclid(360.0) - 180.0;
            let longitude = (before.gps.lon + delta * fraction + 180.0).rem_euclid(360.0) - 180.0;
            let altitude = before
                .gps
                .altitude
                .zip(after.gps.altitude)
                .map(|(a, b)| a + (b - a) * fraction);
            Some((
                gap,
                Gps::new(latitude, longitude)?.with_details(altitude, None),
            ))
        })
        .min_by_key(|(gap, _)| *gap)
        .map(|(_, gps)| gps)
}

enum Zone {
    Camera,
    Fixed(i32),
    Named(chrono_tz::Tz),
}

impl Zone {
    fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return Some(Self::Camera);
        }
        if value.eq_ignore_ascii_case("utc") || value == "Z" {
            return Some(Self::Fixed(0));
        }
        exif_offset(value)
            .map(Self::Fixed)
            .or_else(|| value.parse().ok().map(Self::Named))
    }

    fn assign(&self, time: CaptureTime) -> Option<i32> {
        use chrono::Offset;
        match self {
            Self::Camera => time.offset_seconds(),
            Self::Fixed(offset) => Some(*offset),
            Self::Named(tz) => match tz.from_local_datetime(&time.local_clock()) {
                LocalResult::Single(value) => Some(value.offset().fix().local_minus_utc()),
                _ => None,
            },
        }
        .filter(|value| FixedOffset::east_opt(*value).is_some() && *value % 60 == 0)
    }
}

impl Laika {
    pub(crate) fn open_gpx(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Open GPX tracks".into()),
            });
            let generation = self.generation;
            cx.spawn(async move |app, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let job = cx.background_executor().spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| {
                            if std::fs::metadata(&path)
                                .map_or(true, |meta| meta.len() > 32 * 1024 * 1024)
                            {
                                return Err(format!("Couldn't read {}", path.display()));
                            }
                            std::fs::read_to_string(path)
                                .map_err(|e| e.to_string())
                                .and_then(|text| parse(&text))
                        })
                        .collect::<Vec<_>>()
                });
                let tracks = job.await;
                app.update(cx, |app, cx| {
                    if app.generation != generation {
                        return;
                    }
                    let mut errors = Vec::new();
                    for track in tracks {
                        match track {
                            Ok(segments) => {
                                app.map.gpx.files += 1;
                                app.map.gpx.segments.extend(segments);
                            }
                            Err(error) => errors.push(error),
                        }
                    }
                    if let Some(error) = errors.first() {
                        app.show_notice(error.clone(), cx);
                    }
                    if !app.map.gpx.segments.is_empty() {
                        let points: Vec<_> = app
                            .map
                            .gpx
                            .segments
                            .iter()
                            .flatten()
                            .map(|pt| pt.gps)
                            .collect();
                        app.map.fit_points(points);
                        app.map_changed_gpx(cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    fn map_changed_gpx(&mut self, cx: &mut Context<Self>) {
        if self.map.gpx.panel.is_none() {
            let make = |label, value: &str, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut field = TextField::new(cx).with_label(label).with_placeholder(label);
                    field.set_value(value.to_owned(), cx);
                    field
                })
            };
            let panel = Panel {
                zone: make("Camera time zone if needed", "", cx),
                offset: make("Clock correction in seconds", "0", cx),
                gap: make("Maximum track gap in seconds", "300", cx),
            };
            for field in [&panel.zone, &panel.offset, &panel.gap] {
                cx.subscribe(field, |_, _, _: &mkit::text_field::InputChanged, cx| {
                    cx.notify();
                })
                .detach();
            }
            self.map.gpx.panel = Some(panel);
        }
        cx.notify();
    }

    pub(crate) fn update_gpx_preview(&mut self, cx: &Context<Self>) {
        let Some(panel) = &self.map.gpx.panel else {
            return;
        };
        self.map.gpx.preview.clear();
        let Some(zone) = Zone::parse(panel.zone.read(cx).text()) else {
            return;
        };
        let Ok(offset) = panel.offset.read(cx).text().trim().parse::<i64>() else {
            return;
        };
        let Ok(gap) = panel.gap.read(cx).text().trim().parse::<i64>() else {
            return;
        };
        if gap < 1 {
            return;
        }
        self.map.gpx.preview = self
            .selected_photos()
            .into_iter()
            .filter_map(|id| {
                let photo = self.catalog.photo(id);
                let capture = photo.capture_time?;
                let corrected = CaptureTime::from_local_seconds(
                    capture.local_seconds().checked_add(offset)?,
                    Some(zone.assign(capture)?),
                )?;
                let gps = interpolate(&self.map.gpx.segments, corrected.order_seconds(), gap)?;
                Some((id, gps, corrected))
            })
            .collect();
    }

    fn apply_gpx(&mut self, cx: &mut Context<Self>) {
        self.update_gpx_preview(cx);
        let edits: std::collections::HashMap<_, _> = self
            .map
            .gpx
            .preview
            .iter()
            .map(|&(id, gps, time)| (id, (gps, time)))
            .collect();
        let ids: Vec<_> = edits.keys().copied().collect();
        if ids.is_empty() {
            return;
        }
        let names: std::collections::HashMap<_, _> = edits
            .iter()
            .map(|(&id, &(gps, _))| {
                (
                    id,
                    crate::places::Suggestion::at(gps, &self.catalog.saved_places),
                )
            })
            .collect();
        let accept_names = self.catalog_setting(&ACCEPT_PLACE_NAMES);
        let adjust = self.map.gpx.adjust_clock;
        self.mark_photos(&ids, "match GPX track", None, cx, |photo| {
            let (gps, time) = edits[&photo.id];
            photo.set_location(Some(Location {
                gps: Some(gps),
                source: Provenance::Gpx,
            }));
            let suggestion = &names[&photo.id];
            if accept_names {
                suggestion.apply(photo);
            }
            photo.place_suggestion = Some(Box::new(suggestion.clone()));
            if adjust && photo.capture_time != Some(time) {
                photo.set_capture_time(Some(time));
                photo.queue_capture_time_sync();
            }
        });
        self.reconcile_date_selection(cx);
        self.show_notice(format!("Matched {} photos to the track", ids.len()), cx);
    }

    pub(crate) fn render_gpx_controls(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.map.gpx.panel.as_ref()?;
        let matched = self.map.gpx.preview.len();
        let count = self.selected_count();
        let adjust = self.map.gpx.adjust_clock;
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .p(px(8.0))
                .items_end()
                .child(div().w(px(164.0)).child(panel.zone.clone()))
                .child(div().w(px(154.0)).child(panel.offset.clone()))
                .child(div().w(px(158.0)).child(panel.gap.clone()))
                .child(div().child(format!("{matched} of {count} match")))
                .child(
                    Button::new("Adjust capture times")
                        .id(ui::id("gpx-adjust-clock"))
                        .size(Size::Small)
                        .variant(if adjust {
                            Variant::Default
                        } else {
                            Variant::Secondary
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.map.gpx.adjust_clock = !app.map.gpx.adjust_clock;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("Apply track locations")
                        .id(ui::id("gpx-apply"))
                        .size(Size::Small)
                        .disabled(matched == 0)
                        .on_click(cx.listener(|app, _, _, cx| app.apply_gpx(cx))),
                )
                .child(
                    Button::new("Close tracks")
                        .id(ui::id("gpx-close"))
                        .size(Size::Small)
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.map.gpx = Tracks::default();
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    #[test]
    fn interpolation_stays_in_a_recorded_segment_and_respects_gaps() {
        let tracks = parse(
            r#"<gpx xmlns="http://www.topografix.com/GPX/1/1"><trk>
            <trkseg><trkpt lat="0" lon="179"><time>2026-01-01T00:00:00Z</time></trkpt>
            <trkpt lat="2" lon="-179"><time>2026-01-01T00:00:10Z</time></trkpt></trkseg>
            <trkseg><trkpt lat="8" lon="-100"><time>2026-01-01T00:00:30Z</time></trkpt></trkseg>
            </trk></gpx>"#,
        )
        .unwrap();
        let first = tracks[0][0].at;
        let middle = interpolate(&tracks, first + 5, 15).unwrap();
        assert_eq!((middle.lat, middle.lon), (1.0, -180.0));
        assert!(interpolate(&tracks, first + 5, 9).is_none());
        assert!(interpolate(&tracks, first + 20, 90).is_none());
    }
}

#[test]
fn three_hundred_photos_match_a_walk_without_filling_the_offline_gap() {
    let gps = |index: i64| Gps::new(38.0 + index as f64 * 0.00001, -9.15).unwrap();
    let route = |range: std::ops::RangeInclusive<i64>| {
        range
            .step_by(5)
            .map(|at| Point { at, gps: gps(at) })
            .collect::<Segment>()
    };
    let tracks = vec![route(0..=100), route(155..=300)];
    let corrected: Vec<_> = (0..300)
        .map(|camera| interpolate(&tracks, camera + 1, 10))
        .collect();
    assert!(corrected[99].unwrap().distance(gps(100)) < 1e-7);
    assert!(corrected[100..154].iter().all(Option::is_none));
    assert!(corrected[154..].iter().all(Option::is_some));
}
