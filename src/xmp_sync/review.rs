//! Review simultaneous catalog and file edits before writing shared XMP.

use gpui_pre::{Context, Entity, IntoElement, Render, WeakEntity, Window, div, prelude::*, px};
use mkit::{
    button::{Button, Variant},
    dialog::{Dialog, OpenChanged},
    select::{OptionItem, Select},
};
use std::path::PathBuf;

use crate::app::Laika;
use crate::catalog::{Photo, PhotoId};
use crate::imaging::Param;
use crate::metadata::{self, Managed};
use crate::metadata_policy::WritePolicy;
use crate::photo_metadata::{Category, Field as Iptc};
use crate::ui::{self, palette, theme};

use super::Overwrite;

#[derive(Clone, Copy)]
enum Field {
    Rating,
    Label,
    Keywords,
    Title,
    Caption,
    Details(Iptc),
    Capture,
    Location,
    Slider(Param),
    Crop,
    Curve,
    PointColour,
    Profile,
    BlackAndWhite,
    Lens,
    Transform,
    Effects,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Rating => "Rating",
            Self::Label => "Color label",
            Self::Keywords => "Keywords",
            Self::Title => "Title",
            Self::Caption => "Caption",
            Self::Details(field) => field.label(),
            Self::Capture => "Capture time",
            Self::Location => "GPS location",
            Self::Slider(param) => param.label(),
            Self::Crop => "Crop and orientation",
            Self::Curve => "Tone curve",
            Self::PointColour => "Point Colour",
            Self::Profile => "Profile",
            Self::BlackAndWhite => "Treatment",
            Self::Lens => "Lens corrections",
            Self::Transform => "Transform options",
            Self::Effects => "Vignette style",
        }
    }

    fn value(self, values: &Managed) -> String {
        let settings = &values.settings;
        match self {
            Self::Rating => format!("{} stars", values.rating),
            Self::Label => values.label.clone(),
            Self::Keywords => {
                let mut words = values.keywords.clone();
                words.sort_unstable();
                words.join(", ")
            }
            Self::Title => values.title.clone(),
            Self::Caption => values.caption.clone(),
            Self::Details(field) => values.details.get(field).unwrap_or_default().to_owned(),
            Self::Capture => values.capture_time.map(|time| time.xmp_date()).unwrap_or_default(),
            Self::Location => values
                .location
                .and_then(|location| location.gps)
                .map(|gps| {
                    let mut description = format!("{:.6}°, {:.6}°", gps.lat, gps.lon);
                    if let Some(altitude) = gps.altitude {
                        description.push_str(&format!(" · {altitude:.3} m"));
                    }
                    if let Some(direction) = gps.direction {
                        description.push_str(&format!(" · bearing {direction:.3}°"));
                    }
                    description
                })
                .unwrap_or_default(),
            Self::Slider(param) => format!("{:.*}", param.decimals(), settings.get(param)),
            Self::Crop => format!("{:?} · {:?}", settings.orientation, settings.crop),
            Self::Curve => format!("{:?}", settings.curve),
            Self::PointColour => format!("{:?}", settings.point_colours),
            Self::Profile => settings.profile.into(),
            Self::BlackAndWhite => if settings.bw { "Black and white" } else { "Color" }.into(),
            Self::Lens => {
                let lens = settings.lens;
                format!(
                    "Profile {} · Lens {} · Remove CA {} · Purple {:?} · Green {:?}",
                    lens.profile, lens.lens, lens.remove_ca, lens.purple_hue, lens.green_hue
                )
            }
            Self::Transform => format!(
                "{:?} · {:?} · {:?} · Constrain {}",
                settings.transform.upright,
                settings.transform.rectify,
                settings.transform.guides(),
                settings.transform.constrain
            ),
            Self::Effects => format!("{:?}", settings.effects.style),
        }
    }

    fn differs(self, catalog: &Managed, file: &Managed) -> bool {
        match self {
            Self::Slider(param) => {
                let tolerance = [0.51, 0.051, 0.006][param.decimals()];
                (catalog.settings.get(param) - file.settings.get(param)).abs() > tolerance
            }
            Self::Curve => !catalog.settings.curve.same_curve(&file.settings.curve),
            Self::Location => {
                let (catalog, file) = (
                    catalog.location.and_then(|loc| loc.gps),
                    file.location.and_then(|loc| loc.gps),
                );
                match (catalog, file) {
                    (Some(a), Some(b)) => {
                        (a.lat - b.lat).abs() > 1e-7
                            || (a.lon - b.lon).abs() > 1e-7
                            || a.altitude.map(|value| (value * 1000.0).round())
                                != b.altitude.map(|value| (value * 1000.0).round())
                            || a.direction.map(|value| (value * 1000.0).round())
                                != b.direction.map(|value| (value * 1000.0).round())
                    }
                    _ => catalog.is_some() != file.is_some(),
                }
            }
            Self::Crop => {
                let (a, b) = (catalog.settings.crop, file.settings.crop);
                catalog.settings.orientation != file.settings.orientation
                    || (a.angle - b.angle).abs() > 0.02
                    || [(a.left, b.left), (a.top, b.top), (a.right, b.right), (a.bottom, b.bottom)]
                        .into_iter()
                        .any(|(x, y)| (x - y).abs() > 0.002)
            }
            _ => self.value(catalog) != self.value(file),
        }
    }

    fn copy(self, from: &Managed, into: &mut Managed) {
        match self {
            Self::Rating => into.rating = from.rating,
            Self::Label => into.label = from.label.clone(),
            Self::Keywords => into.keywords = from.keywords.clone(),
            Self::Title => into.title = from.title.clone(),
            Self::Caption => into.caption = from.caption.clone(),
            Self::Details(field) => {
                into.details.insert(field, from.details.get(field).unwrap_or_default().to_owned())
            }
            Self::Capture => into.capture_time = from.capture_time,
            Self::Location => into.location = from.location,
            Self::Slider(param) => into.settings.set(param, from.settings.get(param)),
            Self::Crop => {
                into.settings.crop = from.settings.crop;
                into.settings.orientation = from.settings.orientation;
            }
            Self::Curve => into.settings.curve = from.settings.curve,
            Self::PointColour => into.settings.point_colours = from.settings.point_colours,
            Self::Profile => into.settings.profile = from.settings.profile,
            Self::BlackAndWhite => into.settings.bw = from.settings.bw,
            Self::Lens => into.settings.lens = from.settings.lens,
            Self::Transform => into.settings.transform = from.settings.transform,
            Self::Effects => into.settings.effects = from.settings.effects,
        }
    }
}

fn values(photo: &Photo) -> Managed {
    let location = photo.location_edit.or_else(|| {
        photo.gps().map(|gps| crate::geo::Location {
            gps: Some(gps),
            source: crate::geo::Provenance::File,
        })
    });
    Managed { capture_time: photo.capture_time, location, ..Managed::of(photo) }
}

fn differences(catalog: &Managed, file: &Managed, policy: WritePolicy) -> Vec<Field> {
    let mut fields = vec![Field::Title, Field::Caption];
    if policy.ratings {
        fields.extend([Field::Rating, Field::Label]);
    }
    if policy.keywords {
        fields.push(Field::Keywords);
    }
    fields.extend(
        Iptc::ALL
            .iter()
            .copied()
            .filter(|field| {
                !matches!(field, Iptc::Title | Iptc::Caption)
                    && (policy.location || field.category() != Category::Location)
            })
            .map(Field::Details),
    );
    if file.capture_time.is_some() {
        fields.push(Field::Capture);
    }
    if policy.location && file.location.is_some() {
        fields.push(Field::Location);
    }
    if policy.develop {
        fields.extend(Param::ALL.map(Field::Slider));
        fields.extend([
            Field::Crop,
            Field::Curve,
            Field::PointColour,
            Field::Profile,
            Field::BlackAndWhite,
            Field::Lens,
            Field::Transform,
            Field::Effects,
        ]);
    }
    fields.retain(|field| field.differs(catalog, file));
    fields
}

struct Row {
    field: Field,
    source: Entity<Select>,
}

struct Review {
    file: Managed,
    stamp: String,
    rows: Vec<Row>,
    _changed: Vec<gpui_pre::Subscription>,
}

struct Panel {
    app: WeakEntity<Laika>,
    generation: u64,
    id: PhotoId,
    name: String,
    catalog: Managed,
    path: PathBuf,
    as_shot: Option<(f32, f32)>,
    policy: WritePolicy,
    review: Option<Review>,
    error: Option<String>,
    saving: bool,
}

impl Laika {
    pub(crate) fn review_xmp_differences(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos()
            || self.xmp_review_dialog.is_some()
            || self.xmp_writing.contains(&self.selected)
        {
            return;
        }
        let photo = self.photo();
        let Some(path) = metadata::writable_path(photo).map(PathBuf::from) else { return };
        let generation = self.generation;
        let id = photo.id;
        let name = photo.name.clone();
        let current = values(photo);
        let as_shot = photo.as_shot;
        let policy = WritePolicy::for_app(self);
        let app = cx.entity().downgrade();
        let panel = cx.new(|_| Panel {
            app,
            generation,
            id,
            name,
            catalog: current,
            path: path.clone(),
            as_shot,
            policy,
            review: None,
            error: None,
            saving: false,
        });
        let content = panel.clone();
        let focus = self.focus.clone();
        let dialog = cx.new(|_| {
            Dialog::with_content("Review XMP Differences", move || content.clone())
                .return_focus_to(&focus)
        });
        let closed = cx.subscribe(&dialog, |app, _, event: &OpenChanged, cx| {
            if !event.0 {
                app.xmp_review_dialog = None;
                cx.notify();
            }
        });
        self.xmp_review_dialog = Some((dialog, closed));
        let read = cx.background_spawn(async move { metadata::read_with(&path, as_shot, policy) });
        let panel = panel.downgrade();
        cx.spawn(async move |_, cx| {
            let result = read.await;
            panel
                .update(cx, |panel, cx| {
                    match result {
                        Ok((file, stamp)) => {
                            let rows = differences(&panel.catalog, &file, panel.policy)
                                .into_iter()
                                .map(|field| {
                                    let source = cx.new(|_| {
                                        Select::new(
                                            field.label(),
                                            vec![
                                                OptionItem::new("catalog", "Keep Laika"),
                                                OptionItem::new("file", "Use File"),
                                            ],
                                            None,
                                        )
                                    });
                                    Row { field, source }
                                })
                                .collect::<Vec<_>>();
                            let changed = rows
                                .iter()
                                .map(|row| {
                                    cx.subscribe(
                                        &row.source,
                                        |_, _, _: &mkit::select::ValueChanged, cx| cx.notify(),
                                    )
                                })
                                .collect();
                            panel.review = Some(Review { file, stamp, rows, _changed: changed });
                        }
                        Err(error) => panel.error = Some(error),
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Panel {
    fn choose_all(&mut self, source: &str, cx: &mut Context<Self>) {
        if let Some(review) = &self.review {
            for row in &review.rows {
                row.source.update(cx, |select, cx| select.set_value(Some(source.into()), cx));
            }
            cx.notify();
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.review else { return };
        if self.saving
            || review.rows.is_empty()
            || review.rows.iter().any(|row| row.source.read(cx).value().is_none())
        {
            return;
        }
        let mut merged = self.catalog.clone();
        for row in &review.rows {
            if row.source.read(cx).value() == Some("file") {
                row.field.copy(&review.file, &mut merged);
            }
        }
        let stamp = review.stamp.clone();
        let path = self.path.clone();
        let as_shot = self.as_shot;
        let policy = self.policy;
        let task = cx.background_spawn(async move { metadata::read_with(&path, as_shot, policy) });
        self.saving = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |panel, cx| {
            let result = task.await;
            panel.update(cx, |panel, cx| {
                panel.saving = false;
                let result = result.and_then(|(file, current_stamp)| {
                    let Some(review) = &panel.review else { return Err("Reopen the review to continue.".into()) };
                    if current_stamp != stamp || file.file_digest() != review.file.file_digest() {
                        return Err("The file changed while you reviewed it. Close and reopen the review.".into());
                    }
                    panel.app.update(cx, |app, cx| panel.commit(app, merged, file, stamp, cx))
                        .map_err(|error| error.to_string())?
                });
                if let Err(error) = result {
                    panel.error = Some(error);
                    cx.notify();
                }
            }).ok();
        }).detach();
    }

    fn commit(
        &self,
        app: &mut Laika,
        merged: Managed,
        file: Managed,
        stamp: String,
        cx: &mut Context<Laika>,
    ) -> Result<(), String> {
        if app.generation != self.generation
            || app.xmp_review_dialog.is_none()
            || !app.catalog.contains(self.id)
            || app.xmp_writing.contains(&self.id)
            || WritePolicy::for_app(app) != self.policy
        {
            return Err(
                "The catalog changed while you reviewed it. Close and reopen the review.".into()
            );
        }
        let photo = app.catalog.photo(self.id);
        if metadata::writable_path(photo) != Some(self.path.as_path())
            || values(photo) != self.catalog
        {
            return Err(
                "The photo changed while you reviewed it. Close and reopen the review.".into()
            );
        }
        let needs_write = differences(&merged, &file, self.policy)
            .into_iter()
            .any(|field| !matches!(field, Field::Capture | Field::Location));
        let keep_capture_pending = photo.xmp.capture_pending && file.capture_time.is_none();
        let keep_location_pending = photo.xmp.location_pending && file.location.is_none();
        let capture_pending =
            file.capture_time.is_some() && merged.capture_time != file.capture_time;
        let location_pending = self.policy.location
            && file.location.is_some()
            && Field::Location.differs(&merged, &file);
        let mut merged = merged;
        if location_pending && merged.location.is_none() {
            merged.location =
                Some(crate::geo::Location { gps: None, source: crate::geo::Provenance::User });
        }
        let before = app.capture_photos(&[self.id], true);
        app.apply_file_metadata(self.id, merged, stamp, true, cx);
        let photo = app.catalog.photo_mut(self.id);
        let catalog_digest = if needs_write {
            file.for_policy(self.policy).digest()
        } else {
            Managed::of(photo).for_policy(self.policy).digest()
        };
        photo.xmp.set_digests(&catalog_digest, &file.file_digest());
        photo.xmp.capture_pending = capture_pending || keep_capture_pending;
        photo.xmp.location_pending = location_pending || keep_location_pending;
        photo.xmp.capture_only_digest = None;
        app.record_catalog_and_photos(None, "resolve XMP differences", before, None);
        app.auto_sync_base = app.has_photos().then(|| (app.selected, app.photo().settings));
        app.flush_blocking()?;
        app.xmp_review_dialog = None;
        app.save_sidecar_edits(&[self.id], true, false, cx);
        if needs_write {
            app.save_metadata(vec![self.id], Overwrite::CatalogChanges, cx);
        }
        app.show_notice("Applied XMP choices", cx);
        cx.notify();
        Ok(())
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let color = palette(cx);
        let t = theme(cx);
        let review = self.review.as_ref();
        let ready = review.is_some_and(|review| !review.rows.is_empty());
        let chosen = review.is_some_and(|review| {
            review.rows.iter().all(|row| row.source.read(cx).value().is_some())
        });
        div()
            .w(px((f32::from(window.viewport_size().width) - 80.).clamp(260., 660.)))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .child(self.name.clone())
            .when(review.is_none() && self.error.is_none(), |el| el.child("Reading file metadata…"))
            .when(review.is_some() && !ready, |el| {
                el.child("The catalog and file agree on the metadata Laika can sync.")
            })
            .when(ready, |el| {
                el.child(
                    div()
                        .flex()
                        .gap(px(t.spacing.small))
                        .child(
                            div().debug_selector(|| "xmp-keep-all".into()).child(
                                Button::new("Keep Laika for All")
                                    .id(ui::id("xmp-keep-all"))
                                    .variant(Variant::Outline)
                                    .disabled(self.saving)
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.choose_all("catalog", cx)
                                    })),
                            ),
                        )
                        .child(
                            Button::new("Use File for All")
                                .variant(Variant::Outline)
                                .disabled(self.saving)
                                .on_click(
                                    cx.listener(|panel, _, _, cx| panel.choose_all("file", cx)),
                                ),
                        ),
                )
            })
            .when_some(review, |el, review| {
                el.child(
                    div()
                        .id("xmp-review-fields")
                        .max_h(px((f32::from(window.viewport_size().height) - 240.).max(100.)))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(t.spacing.medium))
                        .children(review.rows.iter().map(|row| {
                            let current = row.field.value(&self.catalog);
                            let file = row.field.value(&review.file);
                            let line = |label: &str, value: String| {
                                let value: String = value.chars().take(260).collect();
                                div().text_color(color.text_muted).child(format!(
                                    "{label} · {}",
                                    if value.is_empty() { "Empty" } else { &value }
                                ))
                            };
                            let label = row.field.label();
                            div()
                                .debug_selector(move || format!("xmp-review-{label}"))
                                .border_b_1()
                                .border_color(color.border)
                                .pb(px(t.spacing.small))
                                .flex()
                                .flex_col()
                                .gap(px(t.spacing.xsmall))
                                .child(row.field.label())
                                .child(line("Laika", current))
                                .child(line("File", file))
                                .child(
                                    div()
                                        .debug_selector(move || format!("xmp-choice-{label}"))
                                        .child(row.source.clone()),
                                )
                        })),
                )
            })
            .children(self.error.clone().map(|error| div().child(error)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(t.spacing.small))
                    .child(Button::new("Close").variant(Variant::Ghost).on_click(cx.listener(
                        |panel, _, _, cx| {
                            panel
                                .app
                                .update(cx, |app, cx| {
                                    app.xmp_review_dialog = None;
                                    cx.notify();
                                })
                                .ok();
                        },
                    )))
                    .when(ready, |el| {
                        el.child(
                            div().debug_selector(|| "apply-xmp-review".into()).child(
                                Button::new("Apply Choices")
                                    .id(ui::id("apply-xmp-review"))
                                    .disabled(self.saving || !chosen)
                                    .on_click(cx.listener(|panel, _, _, cx| panel.apply(cx))),
                            ),
                        )
                    }),
            )
    }
}
