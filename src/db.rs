//! The catalog database: one SQLite file holding photos, their edits and history, metadata and
//! collections. Originals are only referenced, never stored or modified.
//!
//! The file is [`sqlite`]'s business. Where there is no SQLite (a browser, for now) the
//! catalog is kept by [`memory`] instead, which answers to the same calls. What is here is
//! what both go by: what a write holds, and how settings are put into JSON.
//!
//! Develop settings and history are stored as JSON objects with named fields (see
//! [`Param::key`]), so adding a slider never invalidates an existing catalog.
//!
//! Masks are stored once per photo row (the `masks` column), and the coverage maps they
//! name (what was found in a photo, depth maps) once per catalog, in `mask_maps`; see
//! [`MapLink`] for when those are written and read.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, Collection, Exif, Followed, HistoryEntry, Photo, PhotoId, Snapshot};
use crate::imaging::curve::{Channel, DEFAULT_SPLITS, PointCurve, ToneCurve};
use crate::imaging::{Param, Settings};
use crate::imaging::effects::VignetteStyle;
use crate::imaging::lens::{LensSettings, Rectify, TransformSettings, UprightMode};
use crate::imaging::masks::{self, MaskSet};
use crate::imaging::profile;

// (Where there is SQLite, only its tests use it.)
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod memory;
#[cfg(not(target_family = "wasm"))]
mod catalog_lock;
#[cfg(not(target_family = "wasm"))]
mod sqlite;

#[cfg(target_family = "wasm")]
pub use memory::{Db, remember};
#[cfg(not(target_family = "wasm"))]
pub use sqlite::Db;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use sqlite::{SimilarMatches, SimilarityReader};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use sqlite::{TransferCollection, TransferIndex, TransferPhoto, TransferWrite, revision};

pub(crate) const BUNDLED_ORIGINALS: &str = "_laika-originals";

/// A bundle stores paths beneath its originals directory relative to the catalog file.
pub(crate) fn bundled_original(path: &std::path::Path) -> bool {
    use std::path::Component::Normal;
    let mut parts = path.components();
    matches!(parts.next(), Some(Normal(marker)) if marker == BUNDLED_ORIGINALS)
        && matches!(parts.next(), Some(Normal(uid)) if uid.to_str().is_some_and(|uid| {
            uid.len() == 32 && uid.bytes().all(|byte| byte.is_ascii_hexdigit())
        }))
        && matches!(parts.next(), Some(Normal(_)))
        && parts.next().is_none()
}

#[cfg(not(target_family = "wasm"))]
fn relative_original<'a>(catalog: &std::path::Path, original: &'a std::path::Path) -> &'a std::path::Path {
    catalog.parent().and_then(|parent| original.strip_prefix(parent).ok())
        .filter(|path| bundled_original(path)).unwrap_or(original)
}

#[cfg(not(target_family = "wasm"))]
fn resolve_original(catalog: &std::path::Path, path: String) -> PathBuf {
    let path = PathBuf::from(path);
    match catalog.parent() {
        Some(parent) if bundled_original(&path) => parent.join(path),
        _ => path,
    }
}

/// Catalog-level state written alongside photos when it changes.
#[derive(Clone)]
pub struct CatalogMeta {
    pub name: String,
    pub next_batch: usize,
    pub collections: Vec<Collection>,
    pub(crate) next_collection_id: u64,
    pub label_names: [String; 5],
    pub(crate) settings: crate::settings::CatalogSettings,
    pub target: Option<String>,
    pub shown_folders: Vec<String>,
    pub subfolders: bool,
    pub follows: Option<Followed>,
    pub(crate) stacks: crate::stacks::Stacks,
    pub(crate) timeline_events: crate::timeline::EventSettings,
    pub(crate) saved_places: Vec<crate::places::SavedPlace>,
    pub(crate) keyword_book: crate::keywords::KeywordBook,
    pub(crate) albums: crate::album::Albums,
}

impl CatalogMeta {
    pub fn of(catalog: &Catalog) -> Self {
        Self {
            name: catalog.name.clone(),
            next_batch: catalog.next_batch,
            collections: catalog.collections.clone(),
            next_collection_id: catalog.next_collection_id,
            label_names: catalog.label_names.clone(),
            settings: catalog.settings.clone(),
            target: catalog.target.clone(),
            shown_folders: catalog.shown_folders.iter().cloned().collect(),
            subfolders: catalog.subfolders,
            follows: catalog.follows.clone(),
            stacks: catalog.stacks.clone(),
            timeline_events: catalog.timeline_events.clone(),
            saved_places: catalog.saved_places.clone(),
            keyword_book: catalog.keyword_book.clone(),
            albums: catalog.albums.clone(),
        }
    }
}

/// The Photos library a catalog follows, as it is stored.
fn followed_to_json(followed: &Followed) -> Value {
    json!({ "library": followed.library, "left_out": followed.left_out })
}

fn followed_from_json(stored: &Value) -> Option<Followed> {
    let library = stored["library"].as_str().filter(|library| !library.is_empty())?.to_string();
    let left_out = stored["left_out"].as_array().into_iter().flatten().filter_map(|uuid| uuid.as_str().map(String::from)).collect();
    Some(Followed { library, left_out })
}

/// One write: a snapshot of changed photos, plus catalog state and view state if they changed.
/// Batches are built on the main thread and written on a background thread.
#[derive(Clone, Default)]
pub struct WriteBatch {
    pub photos: Vec<Photo>,
    pub deleted: Vec<PhotoId>,
    pub meta: Option<CatalogMeta>,
    pub ui: Option<Value>,
}

impl WriteBatch {
    pub fn is_empty(&self) -> bool {
        self.photos.is_empty() && self.deleted.is_empty() && self.meta.is_none() && self.ui.is_none()
    }
}

/// `~/Library/Application Support/Laika/catalog.sqlite`, or `$LAIKA_CATALOG`.
pub fn default_path() -> PathBuf {
    crate::app_paths::catalog_override().unwrap_or_else(|| crate::app_paths::data_dir().join("catalog.sqlite"))
}

/// Replace the old built-in catalog title when displaying data written before the rename.
fn catalog_title(name: &str) -> &str {
    match name {
        "Silverprint Catalog" => "Laika Catalog",
        name => name,
    }
}

fn err(e: impl std::fmt::Display) -> String {
    format!("Catalog database error: {e}")
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// Every mask set a photo's settings, history and snapshots refer to, each once and with
/// each brush stroke once (see [`masks::stored`]). The settings themselves hold only a set's
/// id, so a history of a hundred steps doesn't hold the masks a hundred times.
fn masks_to_json(photo: &Photo) -> Option<Value> {
    masks::stored(photo_mask_sets(photo))
}

fn photo_mask_sets(photo: &Photo) -> impl Iterator<Item = MaskSet> + '_ {
    std::iter::once(photo.settings.masks)
        .chain(photo.before_settings.iter().map(|settings| settings.masks))
        .chain(photo.history.iter().map(|step| step.settings.masks))
        .chain(photo.snapshots.iter().map(|snapshot| snapshot.settings.masks))
}

fn photo_settings_to_json(photo: &Photo) -> Value {
    let mut stored = settings_to_json(&photo.settings);
    if let Some(before) = &photo.before_settings {
        stored["comparison_before"] = settings_to_json(before);
    }
    stored
}

fn before_settings_from_json(stored: &Value) -> Option<Arc<Settings>> {
    stored.get("comparison_before")
        .filter(|value| value.is_object())
        .map(|value| Arc::new(settings_from_json(value)))
}

/// Develop settings as JSON: only what differs from the defaults. Masks are named by their
/// set's id; the sets themselves are in the photo row's `masks` column.
pub fn settings_to_json(settings: &Settings) -> Value {
    let mut map = Map::new();
    for param in Param::ALL {
        let v = settings.get(param);
        if v != param.default_value() {
            map.insert(param.key().into(), json!(v));
        }
    }
    if settings.bw {
        map.insert("bw".into(), json!(true));
    }
    if let Some(negative) = settings.negative {
        map.insert("negative".into(), negative.to_json());
    }
    if !settings.mixer_on {
        map.insert("mixer_off".into(), json!(true));
    }
    if !settings.grade_on {
        map.insert("grade_off".into(), json!(true));
    }
    if !settings.detail_on {
        map.insert("detail_off".into(), json!(true));
    }
    if settings.orientation != Default::default() {
        map.insert("orientation".into(), json!(settings.orientation as u8));
    }
    let c = settings.crop;
    if !c.is_full() {
        map.insert("crop".into(), json!([c.left, c.top, c.right, c.bottom, c.angle]));
    }
    if settings.curve != ToneCurve::default() {
        map.insert("curve".into(), curve_to_json(&settings.curve));
    }
    if settings.lens != LensSettings::default() {
        map.insert("lens".into(), lens_to_json(&settings.lens));
    }
    if settings.profile != profile::DEFAULT {
        map.insert("profile".into(), json!(settings.profile));
    }
    if settings.effects.style != VignetteStyle::default() {
        map.insert("vignette_style".into(), json!(settings.effects.style.id()));
    }
    if !settings.effects.on {
        map.insert("effects_off".into(), json!(true));
    }
    if !settings.calibration_on {
        map.insert("calibration_off".into(), json!(true));
    }
    if settings.transform != TransformSettings::default() {
        map.insert("transform".into(), transform_to_json(&settings.transform));
    }
    if !settings.point_colours.is_empty() {
        map.insert("point_colours".into(), settings.point_colours.to_json());
    }
    if !settings.masks.is_none() {
        map.insert("masks".into(), json!(settings.masks.to_hex()));
    }
    if !settings.retouches.is_empty() {
        map.insert("retouches".into(), settings.retouches.to_json());
    }
    if !settings.annotations.is_empty() {
        map.insert("annotations".into(), settings.annotations.to_json());
    }
    if settings.cutout_background != Default::default() {
        map.insert("cutout_background".into(), settings.cutout_background.to_json());
    }
    Value::Object(map)
}

/// The Lens corrections panel's settings that aren't sliders; only what differs from the default.
pub(crate) fn lens_to_json(lens: &LensSettings) -> Value {
    let mut map = Map::new();
    let rest = LensSettings::default();
    if !lens.on {
        map.insert("off".into(), json!(true));
    }
    if lens.profile {
        map.insert("profile".into(), json!(true));
    }
    if lens.lens != 0 {
        map.insert("lens".into(), json!(lens.lens));
    }
    if lens.remove_ca {
        map.insert("remove_ca".into(), json!(true));
    }
    if lens.purple_hue != rest.purple_hue {
        map.insert("purple_hue".into(), json!([lens.purple_hue.0, lens.purple_hue.1]));
    }
    if lens.green_hue != rest.green_hue {
        map.insert("green_hue".into(), json!([lens.green_hue.0, lens.green_hue.1]));
    }
    Value::Object(map)
}

pub(crate) fn lens_from_json(value: &Value) -> LensSettings {
    let mut lens = LensSettings::default();
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let pair = |key: &str, rest: (f32, f32)| match value.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>()) {
        Some(ends) if ends.len() == 2 => ((ends[0] as f32).clamp(0.0, 100.0), (ends[1] as f32).clamp(0.0, 100.0)),
        _ => rest,
    };
    lens.on = !flag("off");
    lens.profile = flag("profile");
    lens.lens = value.get("lens").and_then(Value::as_u64).unwrap_or(0) as u32;
    lens.remove_ca = flag("remove_ca");
    lens.purple_hue = pair("purple_hue", lens.purple_hue);
    lens.green_hue = pair("green_hue", lens.green_hue);
    lens
}

/// Upright (its mode, what it worked out and its guides), Constrain Crop and the Transform
/// panel's switch; only what differs from the default.
fn transform_to_json(transform: &TransformSettings) -> Value {
    let mut map = Map::new();
    if !transform.on {
        map.insert("off".into(), json!(true));
    }
    if transform.upright != UprightMode::Off {
        map.insert("upright".into(), json!(transform.upright.id()));
    }
    let r = transform.rectify;
    if !r.is_none() {
        map.insert("rectify".into(), json!([r.pitch, r.yaw, r.roll, r.focal]));
    }
    if !transform.guides().is_empty() {
        map.insert("guides".into(), json!(transform.guides()));
    }
    if transform.constrain {
        map.insert("constrain".into(), json!(true));
    }
    Value::Object(map)
}

fn transform_from_json(value: &Value) -> TransformSettings {
    let mut transform = TransformSettings::default();
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    transform.on = !flag("off");
    transform.upright = value.get("upright").and_then(Value::as_str).and_then(UprightMode::from_id).unwrap_or_default();
    let numbers = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|n| n.as_f64().map(|n| n as f32)).collect::<Vec<_>>());
    if let Some(r) = value.get("rectify").and_then(numbers)
        && let [pitch, yaw, roll, focal] = r[..]
        && r.iter().all(|v| v.is_finite())
        && focal > 0.0
    {
        transform.rectify = Rectify { pitch, yaw, roll, focal };
    }
    if let Some(lines) = value.get("guides").and_then(Value::as_array) {
        let guides: Vec<[f32; 4]> = lines
            .iter()
            .filter_map(numbers)
            .filter_map(|line| <[f32; 4]>::try_from(line).ok())
            .filter(|line| line.iter().all(|v| v.is_finite()))
            .collect();
        transform.set_guides(&guides);
    }
    transform.constrain = flag("constrain");
    transform
}

/// The tone curve's splits, point curves and switch; only what differs from the default.
pub fn curve_to_json(curve: &ToneCurve) -> Value {
    let mut map = Map::new();
    if !curve.enabled {
        map.insert("off".into(), json!(true));
    }
    if curve.splits() != DEFAULT_SPLITS {
        map.insert("splits".into(), json!(curve.splits()));
    }
    for channel in Channel::ALL {
        let points = curve.point(channel);
        if !points.is_linear() {
            map.insert(channel.key().into(), json!(points.points().iter().map(|&(x, y)| [x, y]).collect::<Vec<_>>()));
        }
    }
    Value::Object(map)
}

pub fn curve_from_json(value: &Value) -> ToneCurve {
    let mut curve = ToneCurve::default();
    curve.enabled = !value.get("off").and_then(Value::as_bool).unwrap_or(false);
    if let Some(splits) = value.get("splits").and_then(Value::as_array)
        && let [a, b, c] = splits.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect::<Vec<_>>()[..]
    {
        curve.set_splits([a, b, c]);
    }
    for channel in Channel::ALL {
        let Some(points) = value.get(channel.key()).and_then(Value::as_array) else { continue };
        let points: Vec<(u8, u8)> = points
            .iter()
            .filter_map(|p| {
                let p = p.as_array()?;
                Some((p.first()?.as_u64()?.min(255) as u8, p.get(1)?.as_u64()?.min(255) as u8))
            })
            .collect();
        *curve.point_mut(channel) = PointCurve::from_points(&points);
    }
    curve
}

pub fn settings_from_json(value: &Value) -> Settings {
    let mut settings = Settings::default();
    if let Some(map) = value.as_object() {
        for param in Param::ALL {
            if let Some(v) = map.get(param.key()).and_then(Value::as_f64) {
                settings.set(param, v as f32);
            }
        }
        settings.orientation = crate::imaging::orientation::Orientation::from_code(
            map.get("orientation").and_then(Value::as_u64).unwrap_or(1),
        );
        settings.bw = map.get("bw").and_then(Value::as_bool).unwrap_or(false);
        settings.negative = crate::imaging::negative::Negative::from_json(&value["negative"]);
        settings.mixer_on = !map.get("mixer_off").and_then(Value::as_bool).unwrap_or(false);
        settings.grade_on = !map.get("grade_off").and_then(Value::as_bool).unwrap_or(false);
        settings.detail_on = !map.get("detail_off").and_then(Value::as_bool).unwrap_or(false);
        if let Some(c) = map.get("crop").and_then(Value::as_array)
            && let [l, t, r, b, a] = c.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect::<Vec<_>>()[..]
            && r > l
            && b > t
        {
            settings.crop = crate::imaging::Crop { left: l, top: t, right: r, bottom: b, angle: a };
        }
        if let Some(curve) = map.get("curve") {
            settings.curve = curve_from_json(curve);
        }
        if let Some(lens) = map.get("lens") {
            settings.lens = lens_from_json(lens);
        }
        // A profile this build doesn't have (a newer one, say) reads as the default.
        settings.profile = map.get("profile").and_then(Value::as_str).map_or(profile::DEFAULT, profile::known);
        settings.effects.style = map.get("vignette_style").and_then(Value::as_str).and_then(VignetteStyle::from_id).unwrap_or_default();
        settings.effects.on = !map.get("effects_off").and_then(Value::as_bool).unwrap_or(false);
        settings.calibration_on = !map.get("calibration_off").and_then(Value::as_bool).unwrap_or(false);
        if let Some(transform) = map.get("transform") {
            settings.transform = transform_from_json(transform);
        }
        // A set that isn't known (its row's `masks` didn't hold it) reads as no masks.
        settings.masks = map.get("masks").and_then(Value::as_str).map_or(MaskSet::NONE, MaskSet::from_hex);
        settings.point_colours = crate::imaging::point_colour::PointColours::from_json(&value["point_colours"]);
        settings.retouches = crate::imaging::retouch::Retouches::from_json(&value["retouches"]);
        settings.annotations = crate::imaging::annotation::AnnotationSet::from_json(&value["annotations"]);
        settings.cutout_background = crate::imaging::cutout::Background::from_json(&value["cutout_background"]);
    }
    settings
}

fn history_to_json(history: &[HistoryEntry]) -> Value {
    Value::Array(
        history
            .iter()
            .map(|h| {
                json!({ "key": h.key, "label": h.label, "value": h.value, "settings": settings_to_json(&h.settings) })
            })
            .collect(),
    )
}

fn history_from_json(text: &str) -> Vec<HistoryEntry> {
    let value = parse(text);
    let text_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    value
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|e| HistoryEntry {
                    key: text_of(e, "key"),
                    label: text_of(e, "label"),
                    value: text_of(e, "value"),
                    settings: settings_from_json(e.get("settings").unwrap_or(&Value::Null)),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn snapshots_to_json(snapshots: &[Snapshot]) -> Value {
    Value::Array(snapshots.iter().map(|s| json!({ "name": s.name, "settings": settings_to_json(&s.settings) })).collect())
}

fn snapshots_from_json(text: &str) -> Vec<Snapshot> {
    let mut snapshots: Vec<Snapshot> = parse(text)
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|e| Snapshot {
                    name: e.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    settings: settings_from_json(e.get("settings").unwrap_or(&Value::Null)),
                })
                .collect()
        })
        .unwrap_or_default();
    snapshots.sort_by_key(|s| s.name.to_lowercase());
    snapshots
}

fn exif_to_json(exif: &Exif) -> Value {
    json!({
        "iso": exif.iso, "focal": exif.focal, "aperture": exif.aperture,
        "shutter": exif.shutter, "lens": exif.lens, "dimensions": exif.dimensions,
        "camera": exif.camera, "location": exif.location.map(|(lat, lon)| [lat, lon]),
        "gps_altitude": exif.gps_altitude, "gps_direction": exif.gps_direction,
        "video": exif.video.map(crate::video::Info::to_json),
    })
}

fn exif_from_json(text: &str) -> Exif {
    let value = parse(text);
    let field = |k: &str| value.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Exif {
        iso: field("iso"),
        focal: field("focal"),
        aperture: field("aperture"),
        shutter: field("shutter"),
        lens: field("lens"),
        dimensions: field("dimensions"),
        camera: field("camera"),
        location: value.get("location").and_then(Value::as_array).and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))),
        gps_altitude: value["gps_altitude"].as_f64(),
        gps_direction: value["gps_direction"].as_f64(),
        video: crate::video::Info::from_json(&value["video"]),
    }
}
