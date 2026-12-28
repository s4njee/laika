//! Copy, paste and sync develop settings by group, Auto Sync, Paste from Previous and Match
//! Total Exposures.
//!
//! - **Copy Settings** (⌘⇧C) asks which groups to copy; **Paste** (⌘⇧V) applies only those.
//! - **Sync Settings** (⌥⌘⇧S) copies the chosen groups from the active photo to the rest of the
//!   selection.
//! - **Auto Sync** (⌥⌘⇧A) does that live: whatever changes on the active photo changes on every
//!   selected photo.
//! - **Paste from Previous** (⌥⌘V) takes every setting from the photo selected before.
//! - **Match Total Exposures** (⌥⇧⌘M) sets each selected photo's Exposure so that, with its
//!   shutter speed, aperture and ISO, it comes out as bright as the active photo.
//!
//! White balance travels as absolute colour between RAW files: Temp and Tint are offsets from
//! each photo's own As-shot white, so copying the offsets would give each photo a different
//! light. As Shot stays As Shot.

use gpui_pre::{App, AppContext, Context, Entity, IntoElement, Render, Subscription, WeakEntity, Window, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::dialog::{Dialog, OpenChanged};
use mkit::precision_slider::{self, PrecisionSlider};

use crate::app::Laika;
use crate::catalog::{Photo, PhotoId};
use crate::imaging::color::{target_kelvin, temp_offset};
use crate::imaging::{Param, Settings};
use crate::ui::{self, palette, theme};

/// The settings, grouped as the sync dialog offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Negative,
    WhiteBalance,
    Tone,
    ToneCurve,
    Presence,
    Treatment,
    Vignette,
    ColorMixer,
    BwMix,
    ColorGrading,
    Detail,
    Lens,
    Transform,
    Grain,
    Calibration,
    Profile,
    /// The masks and their local adjustments, as they lie on the photo they come from.
    Masks,
    Annotations,
    Crop,
    Location,
}

impl Group {
    pub const ALL: [Group; 20] = [
        Group::Negative,
        Group::WhiteBalance,
        Group::Tone,
        Group::ToneCurve,
        Group::Presence,
        Group::Treatment,
        Group::Vignette,
        Group::ColorMixer,
        Group::BwMix,
        Group::ColorGrading,
        Group::Detail,
        Group::Lens,
        Group::Transform,
        Group::Grain,
        Group::Calibration,
        Group::Profile,
        Group::Masks,
        Group::Annotations,
        Group::Crop,
        Group::Location,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Group::Negative => "film-negative",
            Group::WhiteBalance => "white-balance",
            Group::Tone => "tone",
            Group::ToneCurve => "tone-curve",
            Group::Presence => "presence",
            Group::Treatment => "treatment",
            Group::Vignette => "vignette",
            Group::ColorMixer => "color-mixer",
            Group::BwMix => "bw-mix",
            Group::ColorGrading => "color-grading",
            Group::Detail => "detail",
            Group::Lens => "lens",
            Group::Transform => "transform",
            Group::Grain => "grain",
            Group::Calibration => "calibration",
            Group::Profile => "profile",
            Group::Masks => "masks",
            Group::Annotations => "annotations",
            Group::Crop => "crop",
            Group::Location => "location",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Negative => "Film negative (stock, base and balance)",
            Group::WhiteBalance => "White balance",
            Group::Tone => "Basic tone (exposure, contrast, highlights, shadows, whites, blacks)",
            Group::ToneCurve => "Tone curve (parametric and point curves)",
            Group::Presence => "Presence (texture, clarity, dehaze, vibrance, saturation)",
            Group::Treatment => "Treatment (colour or black & white)",
            Group::Vignette => "Post-crop vignette (amount, shape and style)",
            Group::Grain => "Grain",
            Group::Calibration => "Calibration (shadow tint and primaries)",
            Group::Profile => "Profile and its amount",
            Group::ColorMixer => "Color mixer (hue, saturation, luminance)",
            Group::BwMix => "Black & white mix",
            Group::ColorGrading => "Color grading (shadows, midtones, highlights, global)",
            Group::Detail => "Detail (sharpening and noise reduction)",
            Group::Lens => "Lens corrections (profile, chromatic aberration, distortion, vignetting, defringe)",
            Group::Transform => "Transform (Upright as worked out, and the manual sliders)",
            Group::Masks => "Masks (brush, linear and radial, with their adjustments)",
            Group::Annotations => "Annotations (text, shapes and placed images)",
            Group::Crop => "Crop and straighten",
            Group::Location => "Photo location (GPS)",
        }
    }

    pub(crate) fn params(self) -> &'static [Param] {
        match self {
            Group::WhiteBalance => &Param::WHITE_BALANCE,
            Group::Tone => &Param::TONE,
            Group::ToneCurve => &Param::CURVE,
            Group::Presence => &Param::PRESENCE,
            Group::Vignette => &Param::VIGNETTE,
            Group::Grain => &Param::GRAIN,
            Group::Calibration => &Param::CALIBRATION,
            Group::Profile => &[Param::ProfileAmount],
            Group::ColorMixer => &Param::COLOUR_MIX,
            Group::BwMix => &Param::GREY_MIX,
            Group::ColorGrading => &Param::GRADE,
            Group::Detail => &Param::DETAIL,
            Group::Lens => &Param::LENS,
            Group::Transform => &Param::TRANSFORM,
            Group::Negative | Group::Treatment | Group::Masks | Group::Annotations | Group::Crop | Group::Location => &[],
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.id() == id)
    }

    /// The groups that differ between two sets of settings.
    pub fn changed(a: &Settings, b: &Settings) -> Vec<Group> {
        Group::ALL
            .into_iter()
            .filter(|g| match g {
                Group::Negative => a.negative != b.negative,
                Group::Treatment => a.bw != b.bw,
                Group::Crop => a.crop != b.crop || a.orientation != b.orientation,
                Group::Masks => a.masks != b.masks || a.cutout_background != b.cutout_background,
                Group::Annotations => a.annotations != b.annotations,
                Group::ToneCurve => a.curve != b.curve || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                // The panel's switch travels with the colour mix.
                Group::ColorMixer => a.mixer_on != b.mixer_on || a.point_colours != b.point_colours || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::ColorGrading => a.grade_on != b.grade_on || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Detail => a.detail_on != b.detail_on || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Lens => a.lens != b.lens || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                // The Effects switch travels with both of the panel's groups.
                Group::Vignette => a.effects != b.effects || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Grain => a.effects.on != b.effects.on || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Calibration => a.calibration_on != b.calibration_on || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Profile => a.profile != b.profile || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                Group::Transform => a.transform != b.transform || g.params().iter().any(|&p| a.get(p) != b.get(p)),
                _ => g.params().iter().any(|&p| a.get(p) != b.get(p)),
            })
            .collect()
    }
}

/// Settings copied from one photo, with what's needed to apply them to another.
#[derive(Clone, Copy, Debug)]
pub struct Copied {
    pub settings: Settings,
    /// The source's As-shot white (RAW), for absolute white balance.
    pub as_shot: Option<(f32, f32)>,
    pub gps: Option<crate::geo::Gps>,
}

impl Copied {
    pub fn of(photo: &Photo) -> Self {
        Copied { settings: photo.settings, as_shot: photo.as_shot, gps: photo.gps() }
    }
}

/// `target`'s settings with `groups` taken from `source`.
pub fn merge(target: &Photo, source: &Copied, groups: &[Group]) -> Settings {
    let mut out = target.settings;
    let from = &source.settings;
    for group in groups {
        match group {
            Group::WhiteBalance => {
                let (temp, tint) = (from.get(Param::Temp), from.get(Param::Tint));
                match (source.as_shot, target.as_shot) {
                    // As Shot stays As Shot: each photo keeps its own camera white.
                    _ if temp == 0.0 && tint == 0.0 => {
                        out.set(Param::Temp, 0.0);
                        out.set(Param::Tint, 0.0);
                    }
                    // Between RAW files, the same light in Kelvin and tint.
                    (Some((src_k, src_tint)), Some((dst_k, dst_tint))) => {
                        let kelvin = target_kelvin(src_k, temp);
                        out.set(Param::Temp, temp_offset(dst_k, kelvin));
                        out.set(Param::Tint, src_tint + tint - dst_tint);
                    }
                    // Otherwise the relative adjustment, as Lightroom does for JPEGs.
                    _ => {
                        out.set(Param::Temp, temp);
                        out.set(Param::Tint, tint);
                    }
                }
            }
            Group::Negative => out.negative = from.negative,
            Group::Treatment => out.bw = from.bw,
            // The same places on this photo, as fractions of it.
            Group::Masks => {
                out.masks = from.masks;
                out.cutout_background = from.cutout_background;
            }
            Group::Annotations => out.annotations = from.annotations,
            Group::Crop => {
                // The same frame, kept on this photo whatever its shape.
                out.orientation = from.orientation;
                let (w, h) = from.orientation.size(target.photo_aspect(), 1.0);
                out.crop = from.crop.fit(&crate::imaging::geometry::Warp::plain(w, h));
            }
            other => {
                for &p in other.params() {
                    out.set(p, from.get(p));
                }
                if *other == Group::ToneCurve {
                    out.curve = from.curve;
                }
                if *other == Group::ColorMixer {
                    out.mixer_on = from.mixer_on;
                    out.point_colours = from.point_colours;
                }
                if *other == Group::ColorGrading {
                    out.grade_on = from.grade_on;
                }
                if *other == Group::Detail {
                    out.detail_on = from.detail_on;
                }
                // The profile is each photo's own: what travels is that one is wanted, and a
                // lens chosen by hand.
                if *other == Group::Lens {
                    out.lens = from.lens;
                }
                if *other == Group::Vignette {
                    out.effects = from.effects;
                }
                if *other == Group::Grain {
                    out.effects.on = from.effects.on;
                }
                if *other == Group::Calibration {
                    out.calibration_on = from.calibration_on;
                }
                if *other == Group::Profile {
                    out.profile = from.profile;
                }
                // Upright travels as what it worked out, not worked out again for each photo.
                if *other == Group::Transform {
                    out.transform = from.transform;
                }
            }
        }
    }
    out
}

/// How much light reached the sensor, in stops, from the recorded shutter speed, aperture and
/// ISO (higher is brighter), or `None` without them.
pub fn exposure_stops(photo: &Photo) -> Option<f32> {
    let exif = &photo.exif;
    let shutter = exif.shutter.trim().trim_end_matches('s').trim();
    let seconds = match shutter.split_once('/') {
        Some((a, b)) => a.trim().parse::<f32>().ok()? / b.trim().parse::<f32>().ok()?,
        None => shutter.parse::<f32>().ok()?,
    };
    let aperture: f32 = exif.aperture.trim().trim_start_matches('ƒ').trim_start_matches('f').trim_start_matches('/').parse().ok()?;
    let iso: f32 = exif.iso.trim().trim_start_matches("ISO").trim().parse().ok()?;
    (seconds > 0.0 && aperture > 0.0 && iso > 0.0).then(|| (seconds * iso / (aperture * aperture)).log2())
}

/// The Exposure that makes `target` as bright as `reference` (with its own Exposure).
pub fn matched_exposure(reference: &Photo, target: &Photo) -> Option<f32> {
    let difference = exposure_stops(reference)? - exposure_stops(target)?;
    Some(((reference.settings.get(Param::Exposure) + difference) * 100.0).round() / 100.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Sync,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Choices {
    groups: Vec<Group>,
    sliders: Vec<Param>,
}

impl Choices {
    fn read(text: &str) -> Self {
        let keys: Vec<_> = text.split(',').collect();
        let groups = keys.iter().filter_map(|key| Group::from_id(key)).collect();
        let sliders = Param::TONE.into_iter().chain(Param::PRESENCE)
            .filter(|p| keys.contains(&p.key())).collect();
        Self { groups, sliders }
    }

    fn write(&self) -> String {
        self.groups.iter().map(|g| g.id()).chain(self.sliders.iter().map(|p| p.key()))
            .collect::<Vec<_>>().join(",")
    }

    fn apply(&self, target: &Photo, source: &Copied) -> Settings {
        let mut settings = merge(target, source, &self.groups);
        for &slider in &self.sliders {
            settings.set(slider, source.settings.get(slider));
        }
        settings
    }

    fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.sliders.is_empty()
    }
}

struct GroupRow {
    group: Group,
    parent: Entity<Checkbox>,
    children: Vec<(Param, Entity<Checkbox>)>,
    expanded: bool,
}

impl GroupRow {
    fn update_parent(&self, cx: &mut App) {
        let count = self.children.iter().filter(|(_, b)| b.read(cx).is_checked()).count();
        self.parent.update(cx, |b, cx| {
            b.set_checked(count == self.children.len(), cx);
            b.set_indeterminate(count > 0 && count < self.children.len(), cx);
        });
    }
}

/// The dialog's content.
pub struct SyncPanel {
    app: WeakEntity<Laika>,
    mode: Mode,
    /// Photos a sync would change.
    count: usize,
    rows: Vec<GroupRow>,
    relative: bool,
    deltas: Vec<(Param, Entity<PrecisionSlider>)>,
    targets: Vec<PhotoId>,
    _subscriptions: Vec<Subscription>,
}

impl SyncPanel {
    fn chosen(&self, cx: &Context<Self>) -> Choices {
        let mut chosen = Choices::default();
        for row in &self.rows {
            if row.parent.read(cx).is_checked() {
                chosen.groups.push(row.group);
            } else {
                chosen.sliders.extend(row.children.iter().filter(|(_, b)| b.read(cx).is_checked()).map(|(p, _)| *p));
            }
        }
        chosen
    }

    fn set_all(&mut self, on: bool, cx: &mut Context<Self>) {
        for row in &self.rows {
            row.parent.update(cx, |b, cx| b.set_checked(on, cx));
            for (_, child) in &row.children {
                child.update(cx, |b, cx| b.set_checked(on, cx));
            }
        }
        cx.notify();
    }

    fn deltas(&self, cx: &App) -> Vec<(Param, f32)> {
        self.deltas.iter().filter_map(|(param, slider)| {
            let value = slider.read(cx).value() as f32;
            (value != 0.0).then_some((*param, value))
        }).collect()
    }

    fn render_choices(&self, spacing: f32, cx: &mut Context<Self>) -> impl IntoElement {
        div().id("sync-settings-scroll").max_h(px(420.0)).overflow_y_scroll()
            .flex().flex_col().gap(px(spacing))
            .children(self.rows.iter().enumerate().map(|(index, row)| {
                div().flex().flex_col().flex_shrink_0().gap(px(spacing))
                    .child(div().flex().items_center().justify_between()
                        .child(row.parent.clone())
                        .when(!row.children.is_empty(), |line| line.child(
                            Button::new(if row.expanded { "Hide sliders" } else { "Show sliders" })
                                .id(ui::id(&format!("sync-expand-{}", row.group.id())))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(move |panel, _, _, cx| {
                                    panel.rows[index].expanded = !panel.rows[index].expanded;
                                    cx.notify();
                                }))
                        )))
                    .when(row.expanded, |r| r.children(row.children.iter().map(|(_, b)| {
                        div().ml(px(24.0)).child(b.clone())
                    })))
            }))
    }
}

impl Render for SyncPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let t = theme(cx);
        let deltas = self.deltas(cx);
        let (affected, limited) = if self.relative {
            self.app.upgrade().map(|app| app.read(cx).relative_counts(&self.targets, &deltas)).unwrap_or_default()
        } else {
            (0, 0)
        };
        let any = if self.relative { affected > 0 } else { !self.chosen(cx).is_empty() };
        let (title, action) = match self.mode {
            Mode::Copy => ("Choose the settings to copy.".to_string(), "Copy"),
            Mode::Sync if self.relative => (
                format!("Adjust {affected} selected photos. {limited} values will reach a slider limit."),
                "Apply adjustments",
            ),
            Mode::Sync => (
                format!("Copy these settings from the active photo to the other {} selected.", self.count),
                "Synchronize",
            ),
        };
        div()
            .w(px(460.0))
            .flex()
            .flex_col()
            .gap(px(t.spacing.medium))
            .text_color(p.text)
            .child(title)
            .when(self.mode == Mode::Sync, |panel| panel.child(
                Button::new(if self.relative { "Copy absolute values" } else { "Adjust by…" })
                    .id(ui::id("sync-relative-mode"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.relative = !panel.relative;
                        cx.notify();
                    }))
            ))
            .when(self.relative, |panel| panel.child(
                div().flex().flex_col().gap(px(t.spacing.small))
                    .children(self.deltas.iter().map(|(_, slider)| slider.clone()))
            ))
            .when(!self.relative, |panel| panel.child(self.render_choices(t.spacing.small, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing.small))
                    .when(!self.relative, |buttons| buttons.child(
                        Button::new("Check all")
                            .id(ui::id("sync-check-all"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| panel.set_all(true, cx))),
                    )
                    .child(
                        Button::new("Check none")
                            .id(ui::id("sync-check-none"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, _, cx| panel.set_all(false, cx))),
                    ))
                    .child(div().flex_1())
                    .child(
                        Button::new("Cancel")
                            .id(ui::id("sync-cancel"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.app.update(cx, |app, cx| {
                                    app.close_sync_dialog(cx);
                                    window.focus(&app.focus, cx);
                                }).ok();
                            })),
                    )
                    .child(
                        div().debug_selector(|| "sync-confirm".into()).child(Button::new(action)
                            .id(ui::id("sync-confirm"))
                            .variant(ButtonVariant::Default)
                            .size(ButtonSize::Small)
                            .disabled(!any)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let (mode, groups) = (panel.mode, panel.chosen(cx));
                                panel.app.update(cx, |app, cx| {
                                    if panel.relative {
                                        app.close_sync_dialog(cx);
                                        app.adjust_by(&panel.targets, &panel.deltas(cx), cx);
                                    } else {
                                        app.finish_sync_dialog(mode, groups, cx);
                                    }
                                    window.focus(&app.focus, cx);
                                }).ok();
                            }))),
                    ),
            )
    }
}

/// Catalog setting key for the remembered choice of groups.
const REMEMBERED: &str = "sync_groups";

impl Laika {
    fn remembered_groups(&self) -> Choices {
        if let Some(choices) = &self.sync_choices { return choices.clone(); }
        let saved = self.db.as_ref().and_then(|db| crate::save::lock(db).meta(REMEMBERED));
        match saved {
            Some(text) => Choices::read(&text),
            None => Choices { groups: Group::ALL.into_iter().filter(|&g| g != Group::Location).collect(), sliders: Vec::new() },
        }
    }

    fn remember_groups(&mut self, choices: &Choices) {
        self.sync_choices = Some(choices.clone());
        if let Some(db) = &self.db {
            let _ = crate::save::lock(db).set_meta(REMEMBERED, &choices.write());
        }
    }

    /// ⌘⇧C: choose what to copy.
    pub fn open_copy_dialog(&mut self, cx: &mut Context<Self>) {
        self.open_sync_dialog(Mode::Copy, cx);
    }

    /// ⌥⌘⇧S: choose what to copy from the active photo to the rest of the selection.
    pub fn open_sync_settings(&mut self, cx: &mut Context<Self>) {
        if self.selected_count() < 2 {
            self.show_notice("Select more than one photo to sync settings", cx);
            return;
        }
        self.open_sync_dialog(Mode::Sync, cx);
    }

    fn open_sync_dialog(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.sync_dialog.is_some() || !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        let remembered = self.remembered_groups();
        let targets: Vec<_> = self.selected_photos().into_iter()
            .filter(|&id| self.catalog.photo(id).exif.video.is_none()).collect();
        let count = targets.len().saturating_sub(usize::from(targets.contains(&self.selected)));
        let app = cx.entity().downgrade();
        let panel = cx.new(|cx| {
            let mut rows = Vec::new();
            let mut subscriptions = Vec::new();
            for group in Group::ALL.into_iter().filter(|&g| g != Group::Location || crate::map::SUPPORTED) {
                let index = rows.len();
                let all = remembered.groups.contains(&group);
                let label = match group {
                    Group::Tone => "Basic tone",
                    Group::Presence => "Presence",
                    _ => group.label(),
                };
                let parent = cx.new(|_| Checkbox::new(label, all));
                let children: Vec<_> = if matches!(group, Group::Tone | Group::Presence) {
                    group.params().iter().map(|&p| {
                        let selected = all || remembered.sliders.contains(&p);
                        (p, cx.new(|_| Checkbox::new(p.label(), selected)))
                    }).collect()
                } else {
                    Vec::new()
                };
                subscriptions.push(cx.subscribe(&parent, move |panel: &mut SyncPanel, _, e: &checkbox::ChangeRequested, cx| {
                    for (_, child) in &panel.rows[index].children {
                        child.update(cx, |b, cx| b.set_checked(e.0, cx));
                    }
                    cx.notify();
                }));
                for (_, child) in &children {
                    subscriptions.push(cx.subscribe(child, move |panel: &mut SyncPanel, _, _: &checkbox::ChangeRequested, cx| {
                        panel.rows[index].update_parent(cx);
                        cx.notify();
                    }));
                }
                let expanded = children.iter().any(|(p, _)| remembered.sliders.contains(p));
                let row = GroupRow { group, parent, children, expanded };
                if expanded {
                    row.update_parent(cx);
                }
                rows.push(row);
            }
            let deltas = if mode == Mode::Sync {
                Param::TONE.into_iter().map(|param| {
                    let (min, max, step) = param.range();
                    let slider = cx.new(|_| PrecisionSlider::new(
                        format!("{} change", param.label()), 0.0, min - max, max - min,
                        if param == Param::Exposure { 0.01 } else { step },
                    ).bipolar(true));
                    subscriptions.push(cx.subscribe(&slider, |_, _, _: &precision_slider::ChangeRequested, cx| cx.notify()));
                    (param, slider)
                }).collect()
            } else {
                Vec::new()
            };
            SyncPanel { app, mode, count, rows, relative: false, deltas, targets, _subscriptions: subscriptions }
        });
        let focus = self.focus.clone();
        let title = if mode == Mode::Copy { "Copy settings" } else { "Synchronize settings" };
        let dialog = cx.new(|_| Dialog::with_content(title, move || panel.clone()).return_focus_to(&focus));
        let subscription = cx.subscribe(&dialog, |this, _, e: &OpenChanged, cx| {
            if !e.0 {
                this.sync_dialog = None;
                cx.notify();
            }
        });
        self.sync_dialog = Some((dialog, subscription));
        cx.notify();
    }

    pub fn close_sync_dialog(&mut self, cx: &mut Context<Self>) {
        self.sync_dialog = None;
        cx.notify();
    }

    fn finish_sync_dialog(&mut self, mode: Mode, groups: Choices, cx: &mut Context<Self>) {
        self.close_sync_dialog(cx);
        if groups.is_empty() { return; }
        self.remember_groups(&groups);
        match mode {
            Mode::Copy => {
                self.clipboard = Some((Copied::of(self.photo()), groups));
                self.show_notice(format!("Copied settings from {}", self.photo().name), cx);
            }
            Mode::Sync => {
                let source = Copied::of(self.photo());
                let targets: Vec<PhotoId> = self.selected_photos().into_iter().filter(|&id| id != self.selected).collect();
                let n = self.apply_groups(&targets, &source, &groups, "Sync settings", cx);
                self.show_notice(format!("Synchronized {n} photo{}", if n == 1 { "" } else { "s" }), cx);
            }
        }
    }

    /// ⌘⇧V: paste the copied groups onto the photos an action applies to.
    pub fn paste_settings(&mut self, cx: &mut Context<Self>) {
        let Some((source, groups)) = self.clipboard.clone() else { return };
        let targets = self.targets();
        let n = self.apply_groups(&targets, &source, &groups, "Paste settings", cx);
        self.notice_batch(n, |n| format!("Pasted settings onto {n} photos"), cx);
    }

    /// Copy just the calibration, leaving each frame's develop edits in place.
    pub(crate) fn sync_film_negative(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() { return; }
        let source = Copied::of(self.photo());
        if source.settings.negative.and_then(|negative| negative.base()).is_none() {
            return;
        }
        let targets: Vec<_> = self.selected_photos().into_iter().filter(|&id| id != self.selected).collect();
        let count = self.apply_groups(&targets, &source, &Choices { groups: vec![Group::Negative], ..Choices::default() }, "Sync film negative", cx);
        self.show_notice(format!("Synchronized film calibration to {count} photo{}", if count == 1 { "" } else { "s" }), cx);
    }

    /// Apply `groups` from `source` to `targets`, one history step each. Returns how many.
    fn apply_groups(&mut self, targets: &[PhotoId], source: &Copied, choices: &Choices, label: &'static str, cx: &mut Context<Self>) -> usize {
        let before = self.capture_photos(targets, true);
        let mut changed = Vec::new();
        for &id in targets {
            if !self.catalog.contains(id) || self.catalog.photo(id).exif.video.is_some() {
                continue;
            }
            let merged = choices.apply(self.catalog.photo(id), source);
            let photo = self.catalog.photo_mut(id);
            let gps_changed = choices.groups.contains(&Group::Location) && photo.gps() != source.gps;
            if photo.settings == merged && !gps_changed { continue; }
            if gps_changed {
                photo.set_location(Some(crate::geo::Location { gps: source.gps, source: crate::geo::Provenance::Copied }));
                photo.place_suggestion = None;
            }
            if photo.settings != merged {
                photo.settings = merged;
                let key = format!("{}-{}", label.to_lowercase().replace(' ', "-"), photo.history.len());
                photo.record(key, label, "");
            }
            self.dirty.insert(id);
            changed.push(id);
        }
        let description = if label == "Sync settings" { "sync settings" } else { "paste settings" };
        self.record_catalog_and_photos(None, description, before, None);
        self.auto_sync_base = self.has_photos().then(|| (self.selected, self.photo().settings));
        // Masks that find something (a sky, a subject) find it again in each photo they land on.
        if choices.groups.contains(&Group::Masks) {
            for &id in &changed {
                self.ensure_found(id, cx);
            }
        }
        self.save_now(cx);
        self.sync_controls(cx);
        self.request_develop(cx);
        cx.notify();
        changed.len()
    }

    fn relative_counts(&self, targets: &[PhotoId], deltas: &[(Param, f32)]) -> (usize, usize) {
        let mut affected = 0;
        let mut limited = 0;
        for &id in targets {
            if !self.catalog.contains(id) { continue; }
            let settings = self.catalog.photo(id).settings;
            let mut changed = false;
            for &(param, delta) in deltas {
                let wanted = settings.get(param) + delta;
                let (min, max, _) = param.range();
                let actual = wanted.clamp(min as f32, max as f32);
                limited += usize::from(wanted <= min as f32 || wanted >= max as f32);
                changed |= actual != settings.get(param);
            }
            affected += usize::from(changed);
        }
        (affected, limited)
    }

    pub(crate) fn adjust_by(&mut self, targets: &[PhotoId], deltas: &[(Param, f32)], cx: &mut Context<Self>) {
        let targets: Vec<_> = targets.iter().copied().filter(|&id| self.catalog.contains(id)).collect();
        self.edit_photos(&targets, "adjust by", cx, |photo| {
            let mut settings = photo.settings;
            for &(param, delta) in deltas {
                settings.set(param, settings.get(param) + delta);
            }
            if settings != photo.settings {
                photo.settings = settings;
                photo.record(format!("adjust-by-{}", photo.history.len()), "Adjust by", "");
            }
        });
        self.take_auto_sync_before();
        self.auto_sync_base = self.has_photos().then(|| (self.selected, self.photo().settings));

    }

    /// ⌥⌘⇧A: Auto Sync on or off.
    pub fn toggle_auto_sync(&mut self, cx: &mut Context<Self>) {
        self.auto_sync = !self.auto_sync;
        self.auto_sync_base = None;
        self.take_auto_sync_before();
        self.undo_log.end_text_edit();
        let text = if self.auto_sync { "Auto Sync on: edits go to every selected photo" } else { "Auto Sync off" };
        self.show_notice(text, cx);
    }

    /// With Auto Sync on, copy whatever changed on the active photo since last time to the rest
    /// of the selection. Called every frame, so every way of editing (sliders, the white balance
    /// menu, presets and the crop tool) is covered.
    pub fn run_auto_sync(&mut self, cx: &mut Context<Self>) {
        let undo = self.take_auto_sync_before();
        if !self.auto_sync || !self.has_photos() || self.photo().exif.video.is_some() || self.selection.len() < 2 {
            self.auto_sync_base = None;
            return;
        }
        let (id, now) = (self.selected, self.photo().settings);
        let Some((base_id, base)) = self.auto_sync_base.replace((id, now)) else { return };
        if base_id != id || base == now {
            return;
        }
        let groups = Group::changed(&base, &now);
        let source = Copied::of(self.photo());
        let targets: Vec<PhotoId> = self.selected_photos().into_iter()
            .filter(|&t| t != id && self.catalog.photo(t).exif.video.is_none()).collect();
        let key = self.photo().history.first().map_or_else(String::new, |step| step.key.clone());
        let mut before = if undo.is_some() { self.capture_photos(&targets, true) } else { Vec::new() };
        let mut changed = false;
        for &t in &targets {
            let merged = merge(self.catalog.photo(t), &source, &groups);
            let photo = self.catalog.photo_mut(t);
            if photo.settings != merged {
                photo.settings = merged;
                photo.record(format!("auto-sync-{key}"), "Auto Sync", "");
                self.dirty.insert(t);
                changed = true;
            }
        }
        if let Some((active, snapshot)) = undo.filter(|(active, _)| *active == id) {
            if changed {
                before.push((active, snapshot));
                self.record_catalog_and_photos(None, "auto sync", before, Some(crate::undo::Group::AutoSync(id, key, targets)));
            } else {
                self.undo_log.develop_touched();
            }
        }
        cx.notify();
    }

    /// ⌥⇧⌘M: match the selected photos' brightness to the active one's.
    pub fn match_total_exposures(&mut self, cx: &mut Context<Self>) {
        if !self.has_photos() || self.photo().exif.video.is_some() {
            return;
        }
        let reference = self.selected;
        let targets: Vec<PhotoId> = self.selected_photos().into_iter()
            .filter(|&t| t != reference && self.catalog.photo(t).exif.video.is_none()).collect();
        if targets.is_empty() {
            self.show_notice("Select the photos to match, with the one to match to active", cx);
            return;
        }
        let before = self.capture_photos(&targets, true);
        let (mut matched, mut skipped) = (0, 0);
        for t in targets {
            match matched_exposure(self.catalog.photo(reference), self.catalog.photo(t)) {
                Some(ev) => {
                    let photo = self.catalog.photo_mut(t);
                    photo.set_param(Param::Exposure, ev);
                    self.dirty.insert(t);
                    matched += 1;
                }
                None => skipped += 1,
            }
        }
        self.record_catalog_and_photos(None, "match exposures", before, None);
        self.save_now(cx);
        let note = if skipped > 0 { format!("; {skipped} without shutter, aperture and ISO left alone") } else { String::new() };
        self.show_notice(format!("Matched the exposure of {matched} photo{}{note}", if matched == 1 { "" } else { "s" }), cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::imaging::curve::{Channel, PointCurve};

    fn photo(catalog: &mut Catalog, i: usize) -> Photo {
        catalog.photo(i).clone()
    }

    /// Syncing only white balance leaves every other setting of every target as it was.
    #[test]
    fn photo_backlog_individual_settings_round_trip_and_preserve_other_edits() {
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings = Settings::default().with(&[(Param::Exposure, 3.0), (Param::Contrast, 18.0), (Param::Dehaze, 42.0)]);
        let selection = Choices::read(&format!("{},{}", Param::Contrast.key(), Param::Dehaze.key()));
        assert_eq!(Choices::read(&selection.write()), selection);
        assert!(Choices::read("").is_empty());
        assert_eq!(Choices::read("tone,presence").groups, vec![Group::Tone, Group::Presence]);
        for (i, exposure) in [-0.7, 0.4].into_iter().enumerate() {
            let mut target = photo(&mut catalog, i + 1);
            target.settings = target.settings.with(&[(Param::Exposure, exposure), (Param::Highlights, -20.0)]);
            target.settings.masks = crate::imaging::masks::MaskSet::of(crate::imaging::masks::tests::three());
            let expected = target.settings.with(&[(Param::Contrast, 18.0), (Param::Dehaze, 42.0)]);
            assert_eq!(selection.apply(&target, &Copied::of(&source)), expected);
        }
    }

    #[test]
    fn white_balance_only_leaves_tone_alone() {
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings = source.settings.with(&[(Param::Temp, 12.0), (Param::Tint, -5.0), (Param::Exposure, 1.5)]);
        let copied = Copied::of(&source);
        for i in 1..20 {
            let target = photo(&mut catalog, i);
            let merged = merge(&target, &copied, &[Group::WhiteBalance]);
            for p in Param::ALL.into_iter().filter(|p| !Param::WHITE_BALANCE.contains(p)) {
                assert_eq!(merged.get(p), target.settings.get(p), "{p:?} of photo {i}");
            }
            assert_eq!((merged.bw, merged.crop), (target.settings.bw, target.settings.crop));
        }
    }

    /// Between RAW files with different As-shot whites, the same Kelvin and tint arrive.
    #[test]
    fn white_balance_is_absolute_between_raw_files() {
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.as_shot = Some((5200.0, 4.0));
        source.settings = source.settings.with(&[(Param::Temp, 20.0), (Param::Tint, 3.0)]);
        let mut target = photo(&mut catalog, 1);
        target.as_shot = Some((6800.0, -2.0));
        let merged = merge(&target, &Copied::of(&source), &[Group::WhiteBalance]);
        let kelvin = |as_shot: (f32, f32), s: &Settings| target_kelvin(as_shot.0, s.get(Param::Temp));
        assert!((kelvin((6800.0, -2.0), &merged) - kelvin((5200.0, 4.0), &source.settings)).abs() < 1.0);
        // Absolute tint 4 + 3 = 7 at the source is 7 − (−2) = 9 from the target's As shot.
        assert!((merged.get(Param::Tint) - 9.0).abs() < 1e-3);
        // As Shot stays As Shot.
        source.settings = Settings::default();
        let merged = merge(&target, &Copied::of(&source), &[Group::WhiteBalance]);
        assert_eq!((merged.get(Param::Temp), merged.get(Param::Tint)), (0.0, 0.0));
    }

    #[test]
    fn changed_groups_are_found() {
        let a = Settings::default();
        let mut b = a.with(&[(Param::Exposure, 0.3)]);
        assert_eq!(Group::changed(&a, &b), vec![Group::Tone]);
        b.bw = true;
        assert_eq!(Group::changed(&a, &b), vec![Group::Tone, Group::Treatment]);
        // The tone curve is its amounts, its splits, its points and its switch.
        for change in [
            (|s: &mut Settings| s.set(Param::CurveDarks, -20.0)) as fn(&mut Settings),
            |s| s.curve.set_split(1, 60.0),
            |s| *s.curve.point_mut(Channel::Blue) = PointCurve::MEDIUM_CONTRAST,
            |s| s.curve.enabled = false,
        ] {
            let mut c = a;
            change(&mut c);
            assert_eq!(Group::changed(&a, &c), vec![Group::ToneCurve]);
        }
    }

    /// Sharpening and noise reduction travel together, as the Detail group.
    #[test]
    fn detail_syncs_as_one_group() {
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings = source.settings.with(&[(Param::SharpenAmount, 60.0), (Param::SharpenRadius, 1.8), (Param::NoiseLuminance, 25.0)]);
        source.settings.detail_on = false;
        let target = photo(&mut catalog, 1);
        let copied = Copied::of(&source);
        let without = merge(&target, &copied, &[Group::Tone, Group::ColorGrading]);
        assert_eq!((without.get(Param::SharpenAmount), without.get(Param::SharpenRadius), without.detail_on), (0.0, 1.0, true));
        let with = merge(&target, &copied, &[Group::Detail]);
        assert_eq!((with.get(Param::SharpenAmount), with.get(Param::SharpenRadius), with.get(Param::NoiseLuminance)), (60.0, 1.8, 25.0));
        assert!(!with.detail_on);
        assert_eq!(Group::changed(&target.settings, &with), vec![Group::Detail]);
    }

    /// The grade travels as one group: every zone, Blending, Balance and the switch.
    #[test]
    fn the_grade_syncs_as_one_group() {
        use crate::imaging::grading::{Part, Zone};
        let hue = Param::Grade(Zone::Highlights, Part::Hue);
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings = source.settings.with(&[(hue, 45.0), (Param::Grade(Zone::Highlights, Part::Saturation), 30.0), (Param::GradeBlending, 70.0), (Param::GradeBalance, -20.0)]);
        let target = photo(&mut catalog, 1);
        let copied = Copied::of(&source);
        let without = merge(&target, &copied, &[Group::Tone, Group::ColorMixer]);
        assert_eq!((without.get(hue), without.get(Param::GradeBlending)), (0.0, 50.0));
        let with = merge(&target, &copied, &[Group::ColorGrading]);
        assert_eq!((with.get(hue), with.get(Param::GradeBlending), with.get(Param::GradeBalance)), (45.0, 70.0, -20.0));
        assert_eq!(Group::changed(&target.settings, &with), vec![Group::ColorGrading]);
    }

    /// The colour mix and the black & white mix are separate groups.
    #[test]
    fn the_mixer_syncs_as_two_groups() {
        use crate::imaging::mixer::{Band, Mix};
        let (blue, grey) = (Param::Mix(Mix::Luminance, Band::Blue), Param::Mix(Mix::Grey, Band::Red));
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings.set(blue, -40.0);
        source.settings.set(grey, 25.0);
        source.settings.mixer_on = false;
        let target = photo(&mut catalog, 1);
        let copied = Copied::of(&source);
        let colour = merge(&target, &copied, &[Group::ColorMixer]);
        assert_eq!((colour.get(blue), colour.get(grey), colour.mixer_on), (-40.0, 0.0, false));
        let bw = merge(&target, &copied, &[Group::BwMix]);
        assert_eq!((bw.get(blue), bw.get(grey), bw.mixer_on), (0.0, 25.0, true));
        assert_eq!(Group::changed(&target.settings, &colour), vec![Group::ColorMixer]);
        assert_eq!(Group::changed(&target.settings, &bw), vec![Group::BwMix]);
        let mut switched = target.settings;
        switched.mixer_on = false;
        assert_eq!(Group::changed(&target.settings, &switched), vec![Group::ColorMixer]);
    }

    /// The tone curve travels whole, and only when its group is chosen.
    #[test]
    fn the_tone_curve_syncs_as_one_group() {
        let mut catalog = Catalog::sample();
        let mut source = photo(&mut catalog, 0);
        source.settings.set(Param::CurveLights, 35.0);
        source.settings.curve.set_split(0, 30.0);
        *source.settings.curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
        let target = photo(&mut catalog, 1);
        let copied = Copied::of(&source);
        let without = merge(&target, &copied, &[Group::Tone, Group::Presence]);
        assert_eq!((without.curve, without.get(Param::CurveLights)), (target.settings.curve, 0.0));
        let with = merge(&target, &copied, &[Group::ToneCurve]);
        assert_eq!((with.curve, with.get(Param::CurveLights)), (source.settings.curve, 35.0));
        assert_eq!(with.get(Param::Exposure), target.settings.get(Param::Exposure));
    }

    #[test]
    fn total_exposures_match() {
        let mut catalog = Catalog::sample();
        let mut reference = photo(&mut catalog, 0);
        reference.exif.shutter = "1/125 s".into();
        reference.exif.aperture = "ƒ/8".into();
        reference.exif.iso = "ISO 100".into();
        reference.settings.set(Param::Exposure, 0.5);
        let mut darker = photo(&mut catalog, 1);
        // One stop less light: half the shutter time.
        darker.exif.shutter = "1/250 s".into();
        darker.exif.aperture = "ƒ/8".into();
        darker.exif.iso = "ISO 100".into();
        assert_eq!(matched_exposure(&reference, &darker), Some(1.5));
        // ISO 400 at f/16 is the same light as ISO 100 at f/8.
        darker.exif.shutter = "1/125 s".into();
        darker.exif.aperture = "ƒ/16".into();
        darker.exif.iso = "ISO 400".into();
        assert_eq!(matched_exposure(&reference, &darker), Some(0.5));
        darker.exif.iso = String::new();
        assert_eq!(matched_exposure(&reference, &darker), None);
    }
}
