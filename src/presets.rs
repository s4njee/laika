//! Develop presets (L14): the built-in ones, the person's own, and Lightroom `.xmp` presets.
//!
//! A preset holds only the settings it was made with (whole groups when made here, whichever
//! fields are present when imported), and applying it leaves everything else, including the
//! crop, as it was. White balance is kept as As shot, as offsets, or as a colour temperature
//! (applied as the same light to RAW files). An applied preset can be turned down or up with
//! Amount: the photo moves between how it was and the preset's result.
//!
//! The person's presets, their groups and favourites live in `develop-presets.json` beside
//! the preferences, so every catalog shares them.

use crate::imaging::point_colour::{PointColours, XMP_COLOURS, XMP_VARIANCE};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::catalog::{PRESETS, PresetGroup, WHITE_BALANCE};
use crate::imaging::color::{target_kelvin, temp_offset};
use crate::imaging::curve::{Channel, PointCurve, SPLIT_PATHS, ToneCurve};
use crate::imaging::{Param, Settings};
use crate::imaging::effects::VignetteStyle;
use crate::imaging::lens::LensSettings;
use crate::metadata::{CRS_CONSTRAIN, CRS_DEFRINGE_HUES, CRS_PROFILE, CRS_REMOVE_CA, CRS_VIGNETTE_STYLE, crs_params};
use crate::sync_settings::Group;
use crate::imaging::detect::Detect;
use crate::imaging::masks::{Mask, MaskSet, Masks, Shape};

/// The setting groups a preset can capture (everything but the crop).
pub const PRESET_GROUPS: [Group; 15] = [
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
];

pub const FAVOURITES: &str = "Favourites";
pub const USER_FOLDER: &str = "User presets";
pub const IMPORTED_FOLDER: &str = "Imported presets";

#[derive(Clone, Debug, PartialEq)]
pub enum Wb {
    AsShot,
    /// Offsets from each photo's own white (JPEGs, Lightroom's incremental values).
    Relative { temp: f32, tint: f32 },
    /// A colour temperature and tint, for RAW files. `relative` is what to use on a photo
    /// without an As-shot white, when the preset was made from offsets.
    Absolute { kelvin: f32, tint: f32, relative: Option<(f32, f32)> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct DevelopPreset {
    pub id: String,
    pub name: String,
    /// The group it's listed under.
    pub folder: String,
    pub builtin: bool,
    pub white_balance: Option<Wb>,
    /// The parameters it sets (never Temp or Tint, which `white_balance` covers).
    pub values: Vec<(Param, f32)>,
    /// Colour or black & white, if it sets the treatment.
    pub bw: Option<bool>,
    pub point_colours: Option<PointColours>,
    /// The tone curve's splits, point curves and switch, if it sets them (the region amounts
    /// are in `values`).
    pub curve: Option<ToneCurve>,
    /// Lens corrections that aren't sliders, if it sets them: the profile, chromatic
    /// aberration and the defringe hue ranges. (Upright is each photo's own and isn't kept.)
    pub lens: Option<LensSettings>,
    /// The profile, if it sets one (its amount is in `values`).
    pub profile: Option<&'static str>,
    /// How the vignette darkens, if it sets the vignette.
    pub vignette_style: Option<VignetteStyle>,
    pub(crate) adaptive_masks: Vec<Mask>,
}

impl DevelopPreset {
    /// Capture only portable detections. The destination always supplies its own map.
    pub(crate) fn adaptive_template(mask: &Mask) -> Option<Mask> {
        let [component] = mask.components.as_slice() else { return None };
        if mask.invert || component.invert || component.blend != crate::imaging::masks::Blend::Add {
            return None;
        }
        let Shape::Detected { what: Detect::Subject | Detect::Background | Detect::Sky, .. } = component.shape else {
            return None;
        };
        let mut template = mask.clone();
        template.preset = None;
        if let Shape::Detected { map, of, .. } = &mut template.components[0].shape {
            *map = None;
            of.clear();
        }
        Some(template)
    }

    pub(crate) fn has_adaptive_application(&self, settings: &Settings) -> bool {
        !self.adaptive_masks.is_empty() && !settings.masks.is_none()
            && settings.masks.get().masks.iter().any(|mask| mask.preset.as_deref() == Some(self.id.as_str()))
    }

    fn apply_adaptive(&self, out: &mut Settings, amount: f32) {
        if self.adaptive_masks.is_empty() || amount == 0.0 { return; }
        let mut masks = (*out.masks.get()).clone();
        let index = masks.masks.iter().position(|mask| mask.preset.as_deref() == Some(self.id.as_str()))
            .unwrap_or(masks.masks.len());
        masks.masks.retain(|mask| mask.preset.as_deref() != Some(self.id.as_str()));
        masks.masks.splice(index..index, self.adaptive_masks.iter().cloned().map(|mut mask| {
            mask.preset = Some(self.id.clone());
            mask.adjust.set_amount(f32::from(mask.adjust.amount()) * amount);
            mask
        }));
        out.masks = MaskSet::of(masks);
    }

    /// A preset of `groups` from a photo's settings.
    pub fn capture(
        name: impl Into<String>,
        folder: impl Into<String>,
        settings: &Settings,
        as_shot: Option<(f32, f32)>,
        groups: &[Group],
    ) -> Self {
        let mut preset = DevelopPreset {
            id: String::new(),
            name: name.into(),
            folder: folder.into(),
            builtin: false,
            white_balance: None,
            values: Vec::new(),
            bw: None,
            point_colours: None,
            curve: None,
            lens: None,
            profile: None,
            vignette_style: None,
            adaptive_masks: Vec::new(),
        };
        for group in groups {
            match group {
                Group::WhiteBalance => preset.white_balance = Some(wb_of(settings, as_shot)),
                Group::Treatment => preset.bw = Some(settings.bw),
                // A crop and masks belong to one photo: a preset holds neither.
                Group::Crop | Group::Masks | Group::Negative => {}
                other => {
                    preset.values.extend(other.params().iter().map(|&p| (p, settings.get(p))));
                    if *other == Group::ColorMixer {
                        preset.point_colours = Some(settings.point_colours);
                    }
                    if *other == Group::ToneCurve {
                        preset.curve = Some(settings.curve);
                    }
                    if *other == Group::Lens {
                        preset.lens = Some(settings.lens);
                    }
                    if *other == Group::Profile {
                        preset.profile = Some(settings.profile);
                    }
                    if *other == Group::Vignette {
                        preset.vignette_style = Some(settings.effects.style);
                    }
                }
            }
        }
        in_order(&mut preset.values);
        preset
    }

    /// Take the same settings again from a photo ("Update with current settings").
    pub fn recapture(&mut self, settings: &Settings, as_shot: Option<(f32, f32)>) {
        for (param, value) in &mut self.values {
            *value = settings.get(*param);
        }
        if self.bw.is_some() {
            self.bw = Some(settings.bw);
        }
        if self.point_colours.is_some() {
            self.point_colours = Some(settings.point_colours);
        }
        if self.curve.is_some() {
            self.curve = Some(settings.curve);
        }
        if self.lens.is_some() {
            self.lens = Some(settings.lens);
        }
        if self.profile.is_some() {
            self.profile = Some(settings.profile);
        }
        if self.vignette_style.is_some() {
            self.vignette_style = Some(settings.effects.style);
        }
        if self.white_balance.is_some() {
            self.white_balance = Some(wb_of(settings, as_shot));
        }
    }

    /// The groups it touches.
    #[cfg(test)]
    pub fn groups(&self) -> Vec<Group> {
        PRESET_GROUPS
            .into_iter()
            .filter(|g| match g {
                Group::WhiteBalance => self.white_balance.is_some(),
                Group::Treatment => self.bw.is_some(),
                Group::ToneCurve => self.curve.is_some(),
                Group::ColorMixer => self.point_colours.is_some() || self.values.iter().any(|(p, _)| g.params().contains(p)),
                Group::Lens => self.lens.is_some(),
                Group::Profile => self.profile.is_some(),
                other => self.values.iter().any(|(p, _)| other.params().contains(p)),
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.white_balance.is_none() && self.values.is_empty() && self.bw.is_none() && self.point_colours.is_none() && self.curve.is_none() && self.lens.is_none() && self.profile.is_none() && self.adaptive_masks.is_empty()
    }

    /// `base` with the preset applied, for a photo whose As-shot white is `as_shot`.
    pub fn apply(&self, base: &Settings, as_shot: Option<(f32, f32)>) -> Settings {
        let mut out = *base;
        for &(param, value) in &self.values {
            out.set(param, value);
        }
        if let Some(bw) = self.bw {
            out.bw = bw;
        }
        if let Some(points) = self.point_colours {
            out.point_colours = points;
        }
        if let Some(curve) = self.curve {
            out.curve = curve;
        }
        if let Some(lens) = self.lens {
            // The panel's switch stays as the photo has it.
            out.lens = LensSettings { on: base.lens.on, ..lens };
        }
        if let Some(profile) = self.profile {
            out.profile = profile;
        }
        if let Some(style) = self.vignette_style {
            out.effects.style = style;
        }
        let offsets = match &self.white_balance {
            None => None,
            Some(Wb::AsShot) => Some((0.0, 0.0)),
            Some(Wb::Relative { temp, tint }) => Some((*temp, *tint)),
            Some(Wb::Absolute { kelvin, tint, relative }) => match as_shot {
                // The same light, whatever the camera chose.
                Some((own_kelvin, own_tint)) => Some((temp_offset(own_kelvin, *kelvin), tint - own_tint)),
                None => *relative,
            },
        };
        if let Some((temp, tint)) = offsets {
            out.set(Param::Temp, temp);
            out.set(Param::Tint, tint);
        }
        self.apply_adaptive(&mut out, 1.0);
        out
    }

    /// The preset at `amount` (1 is as saved, 0 leaves `base` alone, 2 doubles its effect).
    pub fn apply_amount(&self, base: &Settings, as_shot: Option<(f32, f32)>, amount: f32) -> Settings {
        if amount == 0.0 {
            return *base;
        }
        let full = self.apply(base, as_shot);
        if amount == 1.0 {
            return full;
        }
        let mut out = *base;
        for param in Param::ALL {
            let (from, to) = (base.get(param), full.get(param));
            if from == to {
                continue;
            }
            // To the precision the sliders show: hundredths of a stop, whole units otherwise.
            let scale = 10f32.powi(param.decimals() as i32);
            let value = from + (to - from) * amount;
            out.set(param, (value * scale).round() / scale);
        }
        if amount > 0.0 {
            out.bw = full.bw;
            if let Some(points) = self.point_colours {
                out.point_colours = PointColours::of(points.get().iter().copied().map(|mut swatch| {
                    swatch.shift = swatch.shift.map(|shift| (shift * amount).clamp(-1.0, 1.0));
                    swatch.variance = (swatch.variance * amount).clamp(-1.0, 1.0);
                    swatch
                }));
            }
            // The region amounts scale with the rest; the splits and points come whole.
            out.curve = full.curve;
            out.lens = full.lens;
            out.profile = full.profile;
            out.effects.style = full.effects.style;
            self.apply_adaptive(&mut out, amount);
        }
        out
    }

    /// Whether `settings` already are what applying it gives.
    pub fn is_applied(&self, settings: &Settings, as_shot: Option<(f32, f32)>) -> bool {
        !self.is_empty() && (self.adaptive_masks.is_empty() || self.has_adaptive_application(settings)) && close(&self.apply(settings, as_shot), settings)
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut values = Map::new();
        for (param, value) in &self.values {
            values.insert(param.key().into(), json!(value));
        }
        let mut record = json!({
            "id": self.id,
            "name": self.name,
            "folder": self.folder,
            "white_balance": match &self.white_balance {
                None => Value::Null,
                Some(Wb::AsShot) => json!("as-shot"),
                Some(Wb::Relative { temp, tint }) => json!({ "relative": [temp, tint] }),
                Some(Wb::Absolute { kelvin, tint, relative }) => {
                    json!({ "absolute": [kelvin, tint], "relative": relative.map(|(a, b)| [a, b]) })
                }
            },
            "values": values,
            "bw": self.bw,
            "curve": self.curve.as_ref().map(crate::db::curve_to_json),
            "lens": self.lens.as_ref().map(crate::db::lens_to_json),
            "profile": self.profile,
            "vignette_style": self.vignette_style.map(VignetteStyle::id),
        });
        if let Some(points) = self.point_colours {
            record["point_colours"] = points.to_json();
        }
        if !self.adaptive_masks.is_empty() {
            record["adaptive_masks"] = Masks { masks: self.adaptive_masks.clone() }.to_json();
        }
        record
    }

    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let pair = |v: &Value| -> Option<(f32, f32)> {
            let a = v.as_array()?;
            Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32))
        };
        let wb = v.get("white_balance")?;
        let white_balance = if wb.as_str() == Some("as-shot") {
            Some(Wb::AsShot)
        } else if let Some((kelvin, tint)) = wb.get("absolute").and_then(pair) {
            Some(Wb::Absolute { kelvin, tint, relative: wb.get("relative").and_then(pair) })
        } else {
            wb.get("relative").and_then(pair).map(|(temp, tint)| Wb::Relative { temp, tint })
        };
        let values = v.get("values").and_then(Value::as_object).map_or_else(Vec::new, |map| {
            Param::ALL
                .into_iter()
                .filter(|p| !Param::WHITE_BALANCE.contains(p))
                .filter_map(|p| Some((p, map.get(p.key())?.as_f64()? as f32)))
                .collect()
        });
        Some(DevelopPreset {
            id: text("id")?,
            name: text("name")?,
            folder: text("folder").filter(|f| !f.trim().is_empty()).unwrap_or_else(|| USER_FOLDER.into()),
            builtin: false,
            white_balance,
            values,
            bw: v.get("bw").and_then(Value::as_bool),
            point_colours: v.get("point_colours").filter(|v| v.is_array()).map(PointColours::from_json),
            curve: v.get("curve").filter(|c| c.is_object()).map(crate::db::curve_from_json),
            lens: v.get("lens").filter(|l| l.is_object()).map(crate::db::lens_from_json),
            profile: v.get("profile").and_then(Value::as_str).map(crate::imaging::profile::known),
            vignette_style: v.get("vignette_style").and_then(Value::as_str).and_then(VignetteStyle::from_id),
            adaptive_masks: Masks::from_json(&v["adaptive_masks"]).masks.iter().filter_map(Self::adaptive_template).collect(),
        })
    }
}

/// Values in the one order every preset keeps them in, however they were gathered.
fn in_order(values: &mut [(Param, f32)]) {
    values.sort_by_key(|(param, _)| Param::ALL.iter().position(|p| p == param));
}

fn wb_of(settings: &Settings, as_shot: Option<(f32, f32)>) -> Wb {
    let (temp, tint) = (settings.get(Param::Temp), settings.get(Param::Tint));
    match as_shot {
        _ if temp == 0.0 && tint == 0.0 => Wb::AsShot,
        Some((kelvin, own_tint)) => {
            Wb::Absolute { kelvin: target_kelvin(kelvin, temp), tint: own_tint + tint, relative: Some((temp, tint)) }
        }
        None => Wb::Relative { temp, tint },
    }
}

/// Equal but for rounding (a Kelvin value goes through mireds and back).
fn close(a: &Settings, b: &Settings) -> bool {
    a.bw == b.bw
        && a.crop == b.crop
        && a.point_colours == b.point_colours
        && a.curve == b.curve
        && a.lens == b.lens
        && a.profile == b.profile
        && a.effects.style == b.effects.style
        && Param::ALL.into_iter().all(|p| {
            let slack = if Param::WHITE_BALANCE.contains(&p) { 0.6 } else { 0.011 };
            (a.get(p) - b.get(p)).abs() < slack
        })
}

/// The compiled-in presets. They set every group, as they always have, but not the crop, the
/// lens corrections, the transform, calibration or the profile, which belong to the photo
/// rather than to a look.
pub fn builtin_presets() -> Vec<DevelopPreset> {
    PRESETS
        .iter()
        .map(|p| {
            let full = p.settings();
            let (temp, tint) = (full.get(Param::Temp), full.get(Param::Tint));
            DevelopPreset {
                id: p.id.into(),
                name: p.name.into(),
                folder: match p.group {
                    PresetGroup::Color => "Color".into(),
                    PresetGroup::BlackAndWhite => "Black & white".into(),
                },
                builtin: true,
                white_balance: Some(if temp == 0.0 && tint == 0.0 { Wb::AsShot } else { Wb::Relative { temp, tint } }),
                values: Param::ALL
                    .into_iter()
                    .filter(|p| {
                        let photos_own = [&Param::WHITE_BALANCE[..], &Param::LENS, &Param::TRANSFORM, &Param::CALIBRATION, &[Param::ProfileAmount]];
                        !photos_own.iter().any(|group| group.contains(p))
                    })
                    .map(|p| (p, full.get(p)))
                    .collect(),
                bw: Some(full.bw),
                point_colours: Some(full.point_colours),
                curve: Some(full.curve),
                lens: None,
                profile: None,
                vignette_style: Some(full.effects.style),
                adaptive_masks: Vec::new(),
            }
        })
        .collect()
}

/// One group as the Presets panel lists it.
pub struct Folder {
    pub name: String,
    /// A group the person made (it can be renamed and deleted).
    pub user: bool,
    pub presets: Vec<DevelopPreset>,
}

/// The person's presets, groups and favourites.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresetStore {
    pub user: Vec<DevelopPreset>,
    /// The person's groups, in order; one can be empty.
    pub folders: Vec<String>,
    /// Ids of favourite presets, built-in or not.
    pub favourites: BTreeSet<String>,
    /// Ids of favourite profiles: the profile browser lists them first.
    pub favourite_profiles: BTreeSet<String>,
    pub creative_profiles: Vec<crate::imaging::profile::CreativeProfile>,
    /// Groups shown closed.
    pub collapsed: BTreeSet<String>,
    /// The setting groups ticked the last time a preset was made.
    pub last_groups: Option<Vec<Group>>,
}

impl PresetStore {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let store = Self::from_document(&v);
        store.register_profiles();
        store
    }

    pub(crate) fn register_profiles(&self) {
        for profile in &self.creative_profiles {
            profile.register();
        }
    }

    fn from_document(v: &Value) -> Self {
        let strings = |k: &str| -> Vec<String> {
            v.get(k)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
                .unwrap_or_default()
        };
        let mut store = PresetStore {
            user: v
                .get("presets")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(DevelopPreset::from_json).collect())
                .unwrap_or_default(),
            folders: strings("folders"),
            favourites: strings("favourites").into_iter().collect(),
            favourite_profiles: strings("favourite_profiles").into_iter().collect(),
            creative_profiles: v["creative_profiles"].as_array().into_iter().flatten()
                .filter_map(crate::imaging::profile::CreativeProfile::from_json).collect(),
            collapsed: strings("collapsed").into_iter().collect(),
            last_groups: v
                .get("last_groups")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|g| Group::from_id(g.as_str()?)).collect()),
        };
        for folder in store.user.iter().map(|p| p.folder.clone()).collect::<Vec<_>>() {
            store.add_folder(&folder);
        }
        store
    }

    #[cfg(not(target_family = "wasm"))]
    fn document(&self) -> Value {
        json!({
            "presets": self.user.iter().map(DevelopPreset::to_json).collect::<Vec<_>>(),
            "folders": self.folders,
            "favourites": self.favourites,
            "favourite_profiles": self.favourite_profiles,
            "creative_profiles": self.creative_profiles.iter().map(crate::imaging::profile::CreativeProfile::to_json).collect::<Vec<_>>(),
            "collapsed": self.collapsed,
            "last_groups": self.last_groups.as_ref().map(|groups| groups.iter().map(|group| group.id()).collect::<Vec<_>>()),
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if !crate::host::FILES {
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let _lock = crate::prefs::lock_json(path).map_err(|error| error.to_string())?;
            crate::prefs::write_json(path, &self.document()).map_err(|error| error.to_string())?;
        }
        #[cfg(target_family = "wasm")]
        let _ = path;
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn save_confirmed(&self, path: &Path, before: &Self) -> Result<(), String> {
        let _lock = crate::prefs::lock_json(path).map_err(|error| error.to_string())?;
        let mut current = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(error) => return Err(error.to_string()),
        };
        if Self::from_document(&current).document() != before.document() {
            return Err("Develop presets changed. Reopen the archive to review the import.".into());
        }
        let fields = current.as_object_mut().ok_or("The local develop presets file has an invalid format.")?;
        let records = fields.entry("presets").or_insert_with(|| json!([]))
            .as_array_mut().ok_or("The local develop preset list has an invalid format.")?;
        let existing: BTreeSet<_> = before.user.iter().map(|preset| preset.id.as_str()).collect();
        records.extend(self.user.iter().filter(|preset| !existing.contains(preset.id.as_str())).map(DevelopPreset::to_json));
        if self.folders != before.folders {
            fields.insert("folders".into(), json!(self.folders));
        }
        if self.favourites != before.favourites {
            fields.insert("favourites".into(), json!(self.favourites));
        }
        if self.favourite_profiles != before.favourite_profiles {
            fields.insert("favourite_profiles".into(), json!(self.favourite_profiles));
        }
        if self.creative_profiles != before.creative_profiles {
            let profiles = fields.entry("creative_profiles").or_insert_with(|| json!([]))
                .as_array_mut().ok_or("The local creative profile list has an invalid format.")?;
            profiles.extend(self.creative_profiles.iter().filter(|profile| !before.creative_profiles.contains(profile))
                .map(crate::imaging::profile::CreativeProfile::to_json));
        }
        crate::prefs::write_json(path, &current).map_err(|error| error.to_string())
    }

    /// Built-in presets, then the person's.
    pub fn all(&self) -> Vec<DevelopPreset> {
        builtin_presets().into_iter().chain(self.user.iter().cloned()).collect()
    }

    pub fn get(&self, id: &str) -> Option<DevelopPreset> {
        self.user.iter().find(|p| p.id == id).cloned().or_else(|| builtin_presets().into_iter().find(|p| p.id == id))
    }

    pub fn is_favourite(&self, id: &str) -> bool {
        self.favourites.contains(id)
    }

    /// The groups as listed: Favourites (if any), the built-in groups, then the person's.
    pub fn folders(&self) -> Vec<Folder> {
        let all = self.all();
        let mut out = Vec::new();
        let favourites: Vec<_> = all.iter().filter(|p| self.is_favourite(&p.id)).cloned().collect();
        if !favourites.is_empty() {
            out.push(Folder { name: FAVOURITES.into(), user: false, presets: favourites });
        }
        for name in ["Color", "Black & white"] {
            let presets = all.iter().filter(|p| p.builtin && p.folder == name).cloned().collect();
            out.push(Folder { name: name.into(), user: false, presets });
        }
        for name in &self.folders {
            let presets = self.user.iter().filter(|p| &p.folder == name).cloned().collect();
            out.push(Folder { name: name.clone(), user: true, presets });
        }
        out
    }

    /// Make sure a group exists; returns its name as stored. Names that would clash with the
    /// fixed groups get " (user)".
    pub fn add_folder(&mut self, name: &str) -> String {
        let mut name = name.trim().to_string();
        if name.is_empty() {
            name = USER_FOLDER.into();
        }
        if [FAVOURITES, "Color", "Black & white"].contains(&name.as_str()) {
            name.push_str(" (user)");
        }
        if !self.folders.contains(&name) {
            self.folders.push(name.clone());
        }
        name
    }

    /// Add a preset, giving it an id if it has none; one with the same id is replaced.
    pub fn add(&mut self, mut preset: DevelopPreset) -> String {
        preset.builtin = false;
        preset.folder = self.add_folder(&preset.folder);
        if preset.id.is_empty() {
            preset.id = (1..).map(|n| format!("user-{n}")).find(|id| self.get(id).is_none()).expect("a free id");
        }
        let id = preset.id.clone();
        match self.user.iter_mut().find(|p| p.id == id) {
            Some(existing) => *existing = preset,
            None => self.user.push(preset),
        }
        id
    }

    pub fn user_mut(&mut self, id: &str) -> Option<&mut DevelopPreset> {
        self.user.iter_mut().find(|p| p.id == id)
    }

    pub fn remove(&mut self, id: &str) -> Option<DevelopPreset> {
        let index = self.user.iter().position(|p| p.id == id)?;
        self.favourites.remove(id);
        Some(self.user.remove(index))
    }

    pub fn move_to(&mut self, id: &str, folder: &str) {
        let folder = self.add_folder(folder);
        if let Some(preset) = self.user_mut(id) {
            preset.folder = folder;
        }
    }

    pub fn toggle_favourite(&mut self, id: &str) -> bool {
        if !self.favourites.remove(id) {
            self.favourites.insert(id.to_string());
        }
        self.is_favourite(id)
    }

    /// Rename a group, merging into one of the new name if there is one.
    pub fn rename_folder(&mut self, old: &str, new: &str) {
        let Some(at) = self.folders.iter().position(|f| f == old) else { return };
        if new.trim().is_empty() || new.trim() == old {
            return;
        }
        self.folders.remove(at);
        let new = self.add_folder(new);
        // Keep its place in the list unless it merged into an existing group.
        if self.folders.last() == Some(&new) && at < self.folders.len() {
            let name = self.folders.pop().expect("just added");
            self.folders.insert(at, name);
        }
        for preset in self.user.iter_mut().filter(|p| p.folder == old) {
            preset.folder = new.clone();
        }
        if self.collapsed.remove(old) {
            self.collapsed.insert(new);
        }
    }

    /// Delete a group and the presets in it; returns how many presets went.
    pub fn remove_folder(&mut self, name: &str) -> usize {
        let ids: Vec<String> = self.user.iter().filter(|p| p.folder == name).map(|p| p.id.clone()).collect();
        for id in &ids {
            self.remove(id);
        }
        self.folders.retain(|f| f != name);
        self.collapsed.remove(name);
        ids.len()
    }
}

pub fn presets_path() -> PathBuf {
    // A run on a chosen catalog (tests, manual checks) keeps its presets beside that catalog.
    match crate::app_paths::catalog_override() {
        Some(catalog) => catalog.with_file_name("develop-presets.json"),
        None => crate::prefs::default_path().with_file_name("develop-presets.json"),
    }
}

// -------------------------------------------------------------------- applied presets

/// The history key of a preset step: which preset, and a number so that applying the same
/// preset twice makes two steps.
pub fn history_key(id: &str, step: usize) -> String {
    format!("preset|{id}|{step}")
}

/// The preset id in a history key made by [`history_key`].
pub fn preset_of_key(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("preset|")?;
    rest.rsplit_once('|').map(|(id, _)| id)
}

/// The Amount as a history step shows it: nothing at 100%.
pub fn amount_label(amount: f32) -> String {
    let percent = (amount * 100.0).round() as i32;
    if percent == 100 { String::new() } else { format!("{percent}%") }
}

pub fn amount_of_label(label: &str) -> f32 {
    label.trim().strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()).map_or(1.0, |p| p / 100.0)
}

// -------------------------------------------------------------------- Lightroom presets

/// A top-level `crs:` field of an XMP preset.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Field {
    Text(String),
    List(Vec<String>),
    /// A structure Laika doesn't read (a Look, a mask...).
    Struct,
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(ch) => out.push(ch),
            None => out.push_str(&rest[..=end]),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The attributes of an opening tag (`text` starts after the tag name); returns them and
/// what follows the tag, with whether it closed itself.
fn attributes(mut text: &str) -> Option<(Vec<(String, String)>, &str, bool)> {
    let mut out = Vec::new();
    loop {
        text = text.trim_start();
        if let Some(rest) = text.strip_prefix("/>") {
            return Some((out, rest, true));
        }
        if let Some(rest) = text.strip_prefix('>') {
            return Some((out, rest, false));
        }
        let eq = text.find('=')?;
        let name = text[..eq].trim().to_string();
        let after = text[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let end = after[1..].find(quote)?;
        out.push((name, unescape(&after[1..1 + end])));
        text = &after[end + 2..];
    }
}

/// The `crs:` fields of the first `rdf:Description`: its attributes and its child elements.
fn crs_fields(xml: &str) -> Option<Vec<(String, Field)>> {
    let start = xml.find("<rdf:Description")?;
    let (attrs, mut rest, closed) = attributes(&xml[start + "<rdf:Description".len()..])?;
    let mut fields: Vec<(String, Field)> = attrs
        .into_iter()
        .filter_map(|(name, value)| Some((name.strip_prefix("crs:")?.to_string(), Field::Text(value))))
        .collect();
    if closed {
        return Some(fields);
    }
    loop {
        let at = rest.find('<')?;
        rest = &rest[at..];
        if rest.starts_with("</rdf:Description") {
            break;
        }
        let name_end = rest[1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/')? + 1;
        let tag = &rest[1..name_end];
        let (attrs, after, closed) = attributes(&rest[name_end..])?;
        let (inner, next) = if closed {
            ("", after)
        } else {
            let close = format!("</{tag}>");
            let end = after.find(&close)?;
            (&after[..end], &after[end + close.len()..])
        };
        rest = next;
        let Some(name) = tag.strip_prefix("crs:") else { continue };
        let field = if inner.contains("<rdf:li") {
            let mut items = Vec::new();
            let mut list = inner;
            let mut simple = true;
            while let Some(at) = list.find("<rdf:li") {
                let Some((_, body, closed)) = attributes(&list[at + "<rdf:li".len()..]) else { break };
                if closed {
                    items.push(String::new());
                    list = body;
                    continue;
                }
                let Some(end) = body.find("</rdf:li>") else { break };
                simple &= !body[..end].contains('<');
                items.push(unescape(body[..end].trim()));
                list = &body[end + "</rdf:li>".len()..];
            }
            if simple { Field::List(items) } else { Field::Struct }
        } else if inner.contains('<') || !attrs.is_empty() {
            Field::Struct
        } else {
            Field::Text(unescape(inner.trim()))
        };
        // An element wins over an (often empty) attribute of the same name.
        fields.retain(|(n, _)| n != name);
        fields.push((name.to_string(), field));
    }
    Some(fields)
}

/// A preset read from a Lightroom file, and what in it Laika has no control for.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub preset: DevelopPreset,
    pub ignored: Vec<String>,
}

/// Fields that describe the preset rather than set anything.
const BOOKKEEPING: [&str; 29] = [
    "CompatibleVersion",
    "ShowInPresets",
    "OverrideLookVignette",
    "PresetType",
    "Cluster",
    "UUID",
    "SupportsAmount",
    "SupportsAmount2",
    "SupportsColor",
    "SupportsMonochrome",
    "SupportsHighDynamicRange",
    "SupportsNormalDynamicRange",
    "SupportsSceneReferred",
    "SupportsOutputReferred",
    "RequiresRGBTables",
    "CameraModelRestriction",
    "Copyright",
    "ContactInfo",
    "Version",
    "ProcessVersion",
    "HasSettings",
    "Name",
    "ShortName",
    "SortName",
    "Group",
    "Description",
    "ToneCurveName",
    "ToneCurveName2012",
    "AlreadyApplied",
];

/// What a field Laika doesn't apply belongs to, in the words of Lightroom's panels.
fn feature_of(name: &str) -> String {
    const FEATURES: [(&[&str], &str); 14] = [
        (&["ToneCurve", "Parametric", "CurveRefineSaturation"], "Tone curve"),
        (&["PointColor", "ColorVariance"], "Point color"),
        (&["AutoGrayscaleMix"], "Auto black & white mix"),
        (&["AutoTone", "AutoExposure", "AutoContrast", "AutoShadows", "AutoBrightness"], "Auto tone"),
        (&["Grain"], "Grain"),
        (&["PostCropVignette"], "Vignette"),
        (&["LensProfileName", "LensProfileFilename", "LensProfileDigest", "LensProfileIsEmbedded"], "A chosen lens profile"),
        (
            &["LensProfile", "LensManual", "VignetteAmount", "VignetteMidpoint", "Defringe", "ChromaticAberration", "AutoLateralCA"],
            "Lens corrections",
        ),
        (&["PerspectiveUpright", "Upright"], "Upright"),
        (&["Perspective"], "Transform"),
        (
            &["ShadowTint", "RedHue", "RedSaturation", "GreenHue", "GreenSaturation", "BlueHue", "BlueSaturation"],
            "Calibration",
        ),
        (&["Look", "CameraProfile", "Table_", "RGBTable"], "Profile"),
        (&["Mask", "Gradient", "Paint", "Retouch", "RedEye", "CircularGradient", "Correction"], "Local adjustments"),
        (&["HasCrop", "Crop"], "Crop"),
    ];
    const OLD_TONE: [&str; 9] =
        ["Exposure", "Contrast", "Shadows", "Brightness", "FillLight", "HighlightRecovery", "Highlights", "Blacks", "Clarity"];
    if OLD_TONE.contains(&name) {
        return "Tone settings from an older process version".into();
    }
    FEATURES
        .iter()
        .find(|(prefixes, _)| prefixes.iter().any(|p| name.starts_with(p)))
        .map_or_else(|| name.to_string(), |(_, label)| label.to_string())
}

/// Whether an unread field actually asks for something (rather than restating a default).
fn is_set(name: &str, field: &Field) -> bool {
    match field {
        Field::Struct => true,
        // A tone curve of two end points on the diagonal is no curve.
        Field::List(points) if name.starts_with("ToneCurve") => {
            let pairs: Vec<(f32, f32)> = points
                .iter()
                .filter_map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
                })
                .collect();
            pairs.iter().any(|(x, y)| (x - y).abs() > 0.5)
        }
        Field::List(items) => items.iter().any(|i| !i.trim().is_empty()),
        Field::Text(value) => {
            let value = value.trim();
            let default: &[&str] = match name {
                "ParametricShadowSplit" => &["25"],
                "ParametricMidtoneSplit" => &["50"],
                "ParametricHighlightSplit" => &["75"],
                "PostCropVignetteMidpoint" | "PostCropVignetteFeather" => &["50"],
                "PostCropVignetteStyle" => &["1"],
                "CameraProfile" => &["Default Profile", "Embedded", "Adobe Standard"],
                "SharpenRadius" => &["+1.0", "1.0", "1"],
                "SharpenDetail" | "ColorNoiseReductionDetail" | "ColorNoiseReductionSmoothness" | "LuminanceNoiseReductionDetail" => {
                    &["25", "50"]
                }
                "GrainSize" => &["25"],
                "LensProfileChromaticAberrationScale" | "LensProfileDistortionScale" | "LensProfileVignettingScale" | "PerspectiveScale" => {
                    &["100"]
                }
                "VignetteMidpoint" => &["50"],
                "LensProfileSetup" => &["LensDefaults", "Auto"],
                "UprightVersion" | "UprightCenterMode" | "UprightFocalMode" | "UprightFocalLength35mm" | "UprightCenterNormX"
                | "UprightCenterNormY" | "UprightTransformCount" | "UprightFourSegmentsCount" | "UprightPreview" => {
                    return false;
                }
                "GrainFrequency" => &["50"],
                _ => &[],
            };
            if value.is_empty() || default.contains(&value) || ["false", "linear"].contains(&value.to_lowercase().as_str()) {
                return false;
            }
            value.trim_start_matches('+').parse::<f32>().map_or(true, |n| n != 0.0)
        }
    }
}

/// Read a Lightroom (Camera Raw) `.xmp` preset. `fallback_name` names it if the file doesn't.
mod legacy;

pub(crate) use legacy::{LegacyPreset, read as from_legacy_lightroom};

pub fn from_lightroom(xml: &str, fallback_name: &str) -> Result<Imported, String> {
    let fields = crs_fields(xml).filter(|f| !f.is_empty()).ok_or("it isn't a Lightroom preset")?;
    let imported = from_lightroom_fields(&fields, fallback_name)?;
    if imported.preset.is_empty() {
        return Err(match imported.ignored.as_slice() {
            [] => "it has no settings".to_string(),
            features => format!("it only uses what Laika doesn't have yet ({})", features.join(", ")),
        });
    }
    Ok(imported)
}

pub(crate) fn from_lightroom_fields(fields: &[(String, Field)], fallback_name: &str) -> Result<Imported, String> {
    let text = |name: &str| -> Option<String> {
        fields.iter().find(|(n, _)| n == name).and_then(|(_, f)| match f {
            Field::Text(t) => Some(t.clone()),
            Field::List(items) => items.first().cloned(),
            Field::Struct => None,
        })
    };
    let number = |name: &str| text(name).and_then(|t| t.trim().trim_start_matches('+').parse::<f32>().ok()).filter(|v| v.is_finite());
    if let Some(kind) = text("PresetType").filter(|k| !k.eq_ignore_ascii_case("normal")) {
        return Err(format!("it's a {} profile, not a develop preset", kind.to_lowercase()));
    }
    let mut used: Vec<&str> = Vec::new();
    let list = |path: &str| {
        let name = path.trim_start_matches("crs:");
        fields.iter().find(|(n, _)| n == name).and_then(|(_, f)| match f {
            Field::List(items) => Some(items.clone()),
            Field::Text(text) => Some(vec![text.clone()]),
            Field::Struct => None,
        })
    };
    let point_colours = list(XMP_COLOURS).and_then(|records| {
        PointColours::from_xmp(&records, &list(XMP_VARIANCE).unwrap_or_default())
    });
    if point_colours.is_some() {
        used.extend([XMP_COLOURS, XMP_VARIANCE].map(|path| path.trim_start_matches("crs:")));
    }
    let mut values = Vec::new();
    for (param, path) in crs_params() {
        let name = path.trim_start_matches("crs:");
        if let Some(value) = number(name) {
            values.push((param, value));
            used.push(name);
        }
    }
    in_order(&mut values);
    let bw = text("ConvertToGrayscale").map(|v| v.eq_ignore_ascii_case("true") || v == "1");
    // The tone curve: whichever of the splits and point curves the file has, on a linear curve.
    let mut curve: Option<ToneCurve> = None;
    let splits = SPLIT_PATHS.map(|path| number(path.trim_start_matches("crs:")));
    if let [Some(a), Some(b), Some(c)] = splits {
        curve.get_or_insert_with(ToneCurve::default).set_splits([a, b, c]);
        used.extend(SPLIT_PATHS.map(|path| path.trim_start_matches("crs:")));
    }
    for channel in Channel::ALL {
        let name = channel.crs_path().trim_start_matches("crs:");
        let points = fields.iter().find(|(n, _)| n == name).and_then(|(_, f)| match f {
            Field::List(items) => PointCurve::from_xmp(items),
            _ => None,
        });
        if let Some(points) = points {
            *curve.get_or_insert_with(ToneCurve::default).point_mut(channel) = points;
            used.push(name);
        }
    }
    let white_balance = match text("WhiteBalance") {
        Some(wb) if wb.eq_ignore_ascii_case("as shot") => Some(Wb::AsShot),
        Some(wb) => match (number("Temperature"), number("IncrementalTemperature")) {
            (Some(kelvin), _) => Some(Wb::Absolute { kelvin, tint: number("Tint").unwrap_or(0.0), relative: None }),
            (None, Some(temp)) => Some(Wb::Relative { temp, tint: number("IncrementalTint").unwrap_or(0.0) }),
            // A named light (Daylight, Tungsten...) without numbers.
            (None, None) => WHITE_BALANCE
                .iter()
                .find(|w| w.1.eq_ignore_ascii_case(&wb))
                .map(|w| Wb::Absolute { kelvin: w.2, tint: w.3, relative: None }),
        },
        None => match (number("Temperature"), number("IncrementalTemperature")) {
            (Some(kelvin), _) => Some(Wb::Absolute { kelvin, tint: number("Tint").unwrap_or(0.0), relative: None }),
            (None, Some(temp)) => Some(Wb::Relative { temp, tint: number("IncrementalTint").unwrap_or(0.0) }),
            (None, None) => None,
        },
    };
    used.extend(["ConvertToGrayscale", "WhiteBalance", "Temperature", "Tint", "IncrementalTemperature", "IncrementalTint"]);
    // Lens corrections that aren't sliders: the profile, chromatic aberration, the hue ranges.
    let flag = |name: &str| text(name).map(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"));
    let lens_names = [CRS_PROFILE, CRS_REMOVE_CA].into_iter().chain(CRS_DEFRINGE_HUES).map(|path| path.trim_start_matches("crs:"));
    let mut lens: Option<LensSettings> = None;
    if lens_names.clone().any(|name| text(name).is_some()) {
        let rest = LensSettings::default();
        let [profile, remove_ca] = [CRS_PROFILE, CRS_REMOVE_CA].map(|path| flag(path.trim_start_matches("crs:")).unwrap_or(false));
        let hue = |i: usize, rest: f32| number(CRS_DEFRINGE_HUES[i].trim_start_matches("crs:")).map_or(rest, |v| v.clamp(0.0, 100.0));
        lens = Some(LensSettings {
            profile,
            remove_ca,
            purple_hue: (hue(0, rest.purple_hue.0), hue(1, rest.purple_hue.1)),
            green_hue: (hue(2, rest.green_hue.0), hue(3, rest.green_hue.1)),
            ..rest
        });
        used.extend(lens_names);
    }
    // The vignette's style, when the preset sets a vignette at all.
    let style_name = CRS_VIGNETTE_STYLE.trim_start_matches("crs:");
    let vignette_style = number(style_name)
        .and_then(|n| VignetteStyle::from_crs(n as u8))
        .filter(|_| values.iter().any(|(p, v)| *p == Param::Vignette && *v != 0.0));
    used.push(style_name);
    // Constrain Crop goes with a photo's crop, which a preset never touches.
    used.push(CRS_CONSTRAIN.trim_start_matches("crs:"));
    let mut ignored: Vec<String> = Vec::new();
    for (name, field) in fields {
        if used.contains(&name.as_str()) || BOOKKEEPING.contains(&name.as_str()) || !is_set(name, field) {
            continue;
        }
        let feature = feature_of(name);
        if !ignored.contains(&feature) {
            ignored.push(feature);
        }
    }
    let name = text("Name").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| fallback_name.to_string());
    let preset = DevelopPreset {
        id: text("UUID").filter(|u| !u.trim().is_empty()).map(|u| format!("lr-{}", u.trim())).unwrap_or_default(),
        name: name.trim().to_string(),
        folder: text("Group").filter(|g| !g.trim().is_empty()).unwrap_or_else(|| IMPORTED_FOLDER.into()).trim().to_string(),
        builtin: false,
        white_balance,
        values,
        bw,
        point_colours,
        curve,
        lens,
        // Camera Raw's profiles are Adobe's own; a preset that names one says so in `ignored`.
        profile: None,
        vignette_style,
        adaptive_masks: Vec::new(),
    };
    Ok(Imported { preset, ignored })
}

fn signed(value: f32, decimals: usize) -> String {
    if value == 0.0 { format!("{:.*}", decimals, 0.0) } else { format!("{:+.*}", decimals, value) }
}

/// The preset as a Lightroom (Camera Raw) `.xmp` preset file.
pub fn to_lightroom(preset: &DevelopPreset) -> String {
    // Keep the UUID salt from before the rename so re-exported presets are not duplicates.
    let uuid = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(format!("silverprint-preset:{}:{}", preset.id, preset.name).as_bytes());
        digest.iter().take(16).map(|b| format!("{b:02X}")).collect::<String>()
    };
    let has_points = preset.point_colours.is_some_and(|points| !points.is_empty());
    let mut attrs: Vec<(String, String)> = [
        ("PresetType", "Normal"),
        ("Cluster", ""),
        ("UUID", uuid.as_str()),
        ("SupportsAmount", "False"),
        ("SupportsColor", "True"),
        ("SupportsMonochrome", "True"),
        ("SupportsHighDynamicRange", "True"),
        ("SupportsNormalDynamicRange", "True"),
        ("SupportsSceneReferred", "True"),
        ("SupportsOutputReferred", "True"),
        ("CameraModelRestriction", ""),
        ("Copyright", ""),
        ("ContactInfo", ""),
        ("Version", if has_points { "18.0" } else { "15.0" }),
        ("ProcessVersion", if has_points { "15.4" } else { "11.0" }),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    match &preset.white_balance {
        None => {}
        Some(Wb::AsShot) => attrs.push(("WhiteBalance".into(), "As Shot".into())),
        Some(Wb::Relative { temp, tint }) => {
            attrs.push(("WhiteBalance".into(), "Custom".into()));
            attrs.push(("IncrementalTemperature".into(), signed(*temp, 0)));
            attrs.push(("IncrementalTint".into(), signed(*tint, 0)));
        }
        Some(Wb::Absolute { kelvin, tint, .. }) => {
            attrs.push(("WhiteBalance".into(), "Custom".into()));
            attrs.push(("Temperature".into(), format!("{kelvin:.0}")));
            attrs.push(("Tint".into(), signed(*tint, 0)));
        }
    }
    for (param, path) in crs_params() {
        if let Some((_, value)) = preset.values.iter().find(|(p, _)| *p == param) {
            let decimals = param.decimals();
            // Hues, saturations, Blending and the Detail sliders carry no sign; the sharpening
            // radius does.
            let text = if param.bipolar() || param == Param::SharpenRadius {
                signed(*value, decimals)
            } else {
                format!("{value:.0}")
            };
            attrs.push((path.trim_start_matches("crs:").into(), text));
        }
    }
    if let Some(bw) = preset.bw {
        attrs.push(("ConvertToGrayscale".into(), if bw { "True" } else { "False" }.into()));
    }
    if let Some(style) = preset.vignette_style {
        attrs.push((CRS_VIGNETTE_STYLE.trim_start_matches("crs:").into(), style.crs().to_string()));
    }
    if let Some(lens) = &preset.lens {
        let flag = |on: bool| if on { "1" } else { "0" }.to_string();
        attrs.push((CRS_PROFILE.trim_start_matches("crs:").into(), flag(lens.profile)));
        attrs.push((CRS_REMOVE_CA.trim_start_matches("crs:").into(), flag(lens.remove_ca)));
        let hues = [lens.purple_hue.0, lens.purple_hue.1, lens.green_hue.0, lens.green_hue.1];
        for (path, hue) in CRS_DEFRINGE_HUES.iter().zip(hues) {
            attrs.push((path.trim_start_matches("crs:").into(), format!("{hue:.0}")));
        }
    }
    let mut sequences = String::new();
    let mut sequence = |tag: &str, values: Vec<String>| {
        let items: String = values.iter().map(|p| format!("     <rdf:li>{p}</rdf:li>\n")).collect();
        sequences.push_str(&format!("   <{tag}>\n    <rdf:Seq>\n{items}    </rdf:Seq>\n   </{tag}>\n"));
    };
    if let Some(points) = preset.point_colours {
        let (records, variance) = points.to_xmp();
        sequence(XMP_COLOURS, records);
        sequence(XMP_VARIANCE, variance);
    }
    if let Some(curve) = &preset.curve {
        for (path, split) in SPLIT_PATHS.iter().zip(curve.splits()) {
            attrs.push((path.trim_start_matches("crs:").into(), format!("{split:.0}")));
        }
        attrs.push(("ToneCurveName2012".into(), curve.point_curve_name().into()));
        for channel in Channel::ALL {
            sequence(channel.crs_path(), curve.point(channel).to_xmp());
        }
    }
    attrs.push(("HasSettings".into(), "True".into()));
    let attrs: String = attrs.iter().map(|(k, v)| format!("\n   crs:{k}=\"{}\"", escape(v))).collect();
    let alt = |tag: &str, value: &str| {
        format!(
            "   <crs:{tag}>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n    </rdf:Alt>\n   </crs:{tag}>\n",
            escape(value)
        )
    };
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Laika\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\"\n    xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"{attrs}>\n{}{}{}{}{}{sequences}  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n",
        alt("Name", &preset.name),
        alt("ShortName", ""),
        alt("SortName", ""),
        alt("Group", &preset.folder),
        alt("Description", ""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::imaging::grading::{Part, Zone};
    use crate::imaging::mixer::{Band, Mix};

    const RAW: Option<(f32, f32)> = Some((5200.0, 4.0));

    fn edited() -> Settings {
        let mut s = Settings::default();
        s.set(Param::Temp, 12.0);
        s.set(Param::Tint, -5.0);
        s.set(Param::Exposure, 0.7);
        s.set(Param::Contrast, 20.0);
        s.set(Param::Clarity, 15.0);
        s.set(Param::Vignette, -30.0);
        s.set(Param::CurveLights, 30.0);
        s.set(Param::Mix(Mix::Luminance, Band::Blue), -25.0);
        s.set(Param::Mix(Mix::Grey, Band::Orange), 14.0);
        s.set(Param::Grade(Zone::Shadows, Part::Hue), 215.0);
        s.set(Param::Grade(Zone::Shadows, Part::Saturation), 22.0);
        s.set(Param::Grade(Zone::Global, Part::Luminance), -8.0);
        s.set(Param::GradeBlending, 75.0);
        s.set(Param::SharpenAmount, 45.0);
        s.set(Param::SharpenRadius, 1.7);
        s.set(Param::NoiseColor, 30.0);
        s.set(Param::LensDistortion, 12.0);
        s.set(Param::DefringePurple, 5.0);
        s.set(Param::PerspRotate, -1.5);
        s.set(Param::PerspScale, 95.0);
        s.lens.profile = true;
        s.lens.purple_hue = (20.0, 70.0);
        s.curve.set_split(1, 45.0);
        *s.curve.point_mut(Channel::Green) = PointCurve::from_points(&[(0, 0), (120, 140), (255, 250)]);
        s.bw = true;
        s.crop = crate::imaging::Crop { left: 0.1, top: 0.1, right: 0.9, bottom: 0.8, angle: 2.0 };
        s
    }

    #[test]
    fn photo_backlog_adaptive_preset_round_trip_and_reapply() {
        use crate::imaging::masks::{Blend, Component, Local, tests::{linear, mask}};
        let mut sky = mask("Blue sky", vec![Component {
            shape: Shape::Detected { what: Detect::Sky, map: Some(crate::imaging::masks::put_map(
                crate::mask_finder::flat_map(8, 6, 200)
            )), of: "source-photo".into() },
            blend: Blend::Add, invert: false,
        }], &[(Local::Exposure, -0.5)]);
        sky.adjust.set_amount(60.0);
        let mut preset = DevelopPreset::capture("Sky", USER_FOLDER, &Settings::default(), None, &[]);
        preset.id = "sky-test".into();
        preset.adaptive_masks = vec![DevelopPreset::adaptive_template(&sky).unwrap()];
        let preset = DevelopPreset::from_json(&preset.to_json()).unwrap();
        assert!(!preset.is_empty());
        let manual = mask("Existing gradient", vec![linear([0.0, 0.0], [1.0, 1.0])], &[(Local::Exposure, 1.0)]);
        let mut base = Settings::default();
        base.masks = MaskSet::of(Masks { masks: vec![manual.clone()] });
        let applied = preset.apply(&base, None);
        let masks = applied.masks.get();
        assert_eq!(masks.masks[0], manual);
        assert_eq!(masks.masks[1].adjust.amount(), 60);
        assert!(matches!(&masks.masks[1].components[0].shape,
            Shape::Detected { what: Detect::Sky, map: None, of } if of.is_empty()));
        assert_eq!(preset.apply(&applied, None), applied);
        assert_eq!(preset.apply_amount(&base, None, 0.5).masks.get().masks[1].adjust.amount(), 30);
    }

    #[test]
    fn point_colour_preset_round_trips_without_other_adjustments() {
        let mut source = Settings::default();
        source.point_colours = PointColours::from_xmp(&[crate::imaging::point_colour::tests::ORANGE.into()], &[]).unwrap();
        let mut preset = DevelopPreset::capture("Orange", USER_FOLDER, &source, None, &[Group::ColorMixer]);
        preset.values.clear();
        let xmp = to_lightroom(&preset);
        let imported = from_lightroom(&xmp, "Imported").unwrap();
        assert!(imported.ignored.is_empty());
        assert_eq!(imported.preset.groups(), [Group::ColorMixer]);
        let settings = imported.preset.apply(&Settings::default(), None);
        assert_eq!(settings.point_colours, source.point_colours);
        assert_eq!(DevelopPreset::from_json(&preset.to_json()), Some(preset));

        // A few in-gamut patches from the published Camera Raw 18.7 synthetic D65 chart.
        // Start with its unedited RGB to measure Point Colour independently of the RAW decoder.
        use crate::imaging::color::{delta_e2000, srgb8_to_lab};
        use crate::imaging::{DEFAULT_WHITE, Prepared, SourceImage, develop16};
        let base: [[u16; 3]; 4] = [
            [44305, 14776, 9050], [58417, 11300, 14792], [65330, 43882, 18701], [61511, 30422, 25468],
        ];
        let reference: [[u16; 3]; 4] = [
            [42507, 23264, 6246], [55961, 27316, 11690], [61864, 52359, 14817], [58817, 39571, 23692],
        ];
        let linear = base.into_iter().flatten().map(|c| crate::imaging::space::decode(f32::from(c) / 65535.0)).collect();
        let prepared = Prepared::new(std::sync::Arc::new(SourceImage::from_wide(4, 1, linear)));
        let result = develop16(&prepared, &settings, DEFAULT_WHITE);
        let lab = |value: [u16; 3]| srgb8_to_lab(value.map(|c| ((u32::from(c) + 128) / 257) as u8));
        for (pixel, expected) in result.rgb.chunks_exact(3).zip(reference) {
            let delta = delta_e2000(lab(pixel.try_into().unwrap()), lab(expected));
            assert!(delta < 1.5, "Point Colour differs from the reference by {delta:.2} ΔE00");
        }
    }

    /// The backlog's check: a preset made from one photo and applied to another reproduces
    /// only the chosen groups.
    #[test]
    fn a_preset_carries_only_its_groups() {
        let source = edited();
        let preset = DevelopPreset::capture("Look", USER_FOLDER, &source, None, &[Group::Tone, Group::Vignette]);
        assert_eq!(preset.groups(), [Group::Tone, Group::Vignette]);
        let mut other = Settings::default();
        other.set(Param::Temp, -20.0);
        other.set(Param::Shadows, 33.0);
        other.set(Param::Vibrance, 40.0);
        other.crop = crate::imaging::Crop { left: 0.0, top: 0.2, right: 0.5, bottom: 1.0, angle: 0.0 };
        let out = preset.apply(&other, None);
        // Tone and vignette come from the preset, zeros included.
        assert_eq!((out.get(Param::Exposure), out.get(Param::Contrast), out.get(Param::Shadows)), (0.7, 20.0, 0.0));
        assert_eq!(out.get(Param::Vignette), -30.0);
        // White balance, presence, treatment and the crop are the photo's own.
        assert_eq!((out.get(Param::Temp), out.get(Param::Vibrance), out.get(Param::Clarity)), (-20.0, 40.0, 0.0));
        assert!(!out.bw);
        assert_eq!(out.crop, other.crop);
        assert!(preset.is_applied(&out, None) && !preset.is_applied(&other, None));
    }

    #[test]
    fn white_balance_travels_as_the_same_light_between_raw_files() {
        let preset = DevelopPreset::capture("Warm", USER_FOLDER, &edited(), RAW, &[Group::WhiteBalance]);
        let Some(Wb::Absolute { kelvin, tint, relative }) = preset.white_balance.clone() else { panic!("absolute") };
        assert_eq!((tint, relative), (-1.0, Some((12.0, -5.0))));
        // Another RAW with a different camera white ends at the same Kelvin and tint.
        let other = Some((4000.0, 10.0));
        let out = preset.apply(&Settings::default(), other);
        assert!((target_kelvin(4000.0, out.get(Param::Temp)) - kelvin).abs() < 15.0);
        assert_eq!(out.get(Param::Tint), -11.0);
        // A JPEG gets the offsets; As shot stays As shot everywhere.
        let jpeg = preset.apply(&Settings::default(), None);
        assert_eq!((jpeg.get(Param::Temp), jpeg.get(Param::Tint)), (12.0, -5.0));
        let as_shot = DevelopPreset::capture("AS", USER_FOLDER, &Settings::default(), RAW, &[Group::WhiteBalance]);
        assert_eq!(as_shot.white_balance, Some(Wb::AsShot));
        assert_eq!(as_shot.apply(&edited(), other).get(Param::Temp), 0.0);
    }

    #[test]
    fn amount_moves_between_before_and_the_preset() {
        let preset = DevelopPreset::capture("Look", USER_FOLDER, &edited(), None, &[Group::Tone, Group::Treatment]);
        let mut base = Settings::default();
        base.set(Param::Exposure, 0.1);
        base.set(Param::Vibrance, 25.25);
        let at = |amount: f32| preset.apply_amount(&base, None, amount);
        assert_eq!(at(1.0), preset.apply(&base, None));
        assert_eq!(at(0.0), base);
        let half = at(0.5);
        assert!((half.get(Param::Exposure) - 0.4).abs() < 1e-5);
        assert_eq!((half.get(Param::Contrast), half.get(Param::Vibrance)), (10.0, 25.25));
        // In-between amounts land on slider steps.
        let odd = at(1.51);
        assert_eq!(odd.get(Param::Contrast), 30.0);
        assert!((odd.get(Param::Exposure) - 1.01).abs() < 1e-5);
        assert!(half.bw);
        let double = at(2.0);
        assert!((double.get(Param::Exposure) - 1.3).abs() < 1e-5);
        assert_eq!(double.get(Param::Contrast), 40.0);
        // History keys and labels carry the preset and the amount.
        assert_eq!(preset_of_key(&history_key("lr-AB|CD", 7)), Some("lr-AB|CD"));
        assert_eq!(preset_of_key("preset-warm-3"), None);
        assert_eq!((amount_label(1.0).as_str(), amount_label(1.5).as_str()), ("", "150%"));
        assert_eq!((amount_of_label(""), amount_of_label("150%")), (1.0, 1.5));
    }

    #[test]
    fn built_in_presets_keep_the_crop_and_match_their_old_settings() {
        let catalog = Catalog::sample();
        let photo = catalog.photo(0);
        for (old, new) in PRESETS.iter().zip(builtin_presets()) {
            let mut cropped = photo.settings;
            cropped.crop = edited().crop;
            let out = new.apply(&cropped, photo.as_shot);
            let mut expected = old.settings();
            expected.crop = cropped.crop;
            assert_eq!(out, expected, "{}", old.name);
            assert!(new.is_applied(&out, photo.as_shot));
        }
    }

    #[test]
    fn the_store_keeps_groups_favourites_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("laika-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("develop-presets.json");
        let mut store = PresetStore::load(&path);
        assert_eq!(store, PresetStore::default());
        assert_eq!(store.folders().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Color", "Black & white"]);

        let a = store.add(DevelopPreset::capture("Matte", "Film", &edited(), RAW, &PRESET_GROUPS));
        let b = store.add(DevelopPreset::capture("Punch", "", &edited(), None, &[Group::Presence]));
        assert_eq!((a.as_str(), b.as_str()), ("user-1", "user-2"));
        assert_eq!(store.folders, ["Film", USER_FOLDER]);
        assert_eq!(store.add_folder("Color"), "Color (user)");
        assert!(store.toggle_favourite("warm") && store.toggle_favourite(&a));
        store.move_to(&b, "Film");
        store.rename_folder("Film", "Analog");
        store.collapsed.insert("Analog".into());
        store.last_groups = Some(vec![Group::Tone]);
        let names = |s: &PresetStore| s.folders().iter().map(|f| (f.name.clone(), f.presets.len())).collect::<Vec<_>>();
        assert_eq!(
            names(&store),
            [
                (FAVOURITES.to_string(), 2),
                ("Color".to_string(), 4),
                ("Black & white".to_string(), 2),
                ("Analog".to_string(), 2),
                (USER_FOLDER.to_string(), 0),
                ("Color (user)".to_string(), 0),
            ]
        );
        store.save(&path).unwrap();
        let back = PresetStore::load(&path);
        assert_eq!(back, store);
        assert_eq!(back.get(&a).unwrap().white_balance, store.get(&a).unwrap().white_balance);

        // Updating keeps what the preset covers; deleting a group takes its presets.
        let mut brighter = edited();
        brighter.set(Param::Clarity, 60.0);
        brighter.set(Param::Exposure, 2.0);
        store.user_mut(&b).unwrap().recapture(&brighter, None);
        let punch = store.get(&b).unwrap();
        assert_eq!(punch.groups(), [Group::Presence]);
        assert!(punch.values.contains(&(Param::Clarity, 60.0)));
        assert_eq!(store.remove_folder("Analog"), 2);
        assert!(store.user.is_empty() && !store.is_favourite(&a) && store.is_favourite("warm"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A Lightroom preset with Basic settings and a tone curve, laid out as Lightroom writes
    /// them: settings as attributes, names and curves as elements.
    const LIGHTROOM: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000 1.000000, 0000/00/00-00:00:00        ">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:PresetType="Normal"
   crs:Cluster=""
   crs:UUID="5A1B7B4C0D5E4F1E9A2B3C4D5E6F7A8B"
   crs:SupportsAmount="False"
   crs:SupportsColor="True"
   crs:SupportsMonochrome="True"
   crs:Version="15.0"
   crs:ProcessVersion="11.0"
   crs:WhiteBalance="Custom"
   crs:Temperature="6100"
   crs:Tint="+12"
   crs:Exposure2012="+0.35"
   crs:Contrast2012="+18"
   crs:Highlights2012="-40"
   crs:Shadows2012="+25"
   crs:Whites2012="0"
   crs:Blacks2012="-10"
   crs:Clarity2012="+8"
   crs:Vibrance="+15"
   crs:ParametricShadows="0"
   crs:ParametricShadowSplit="25"
   crs:SplitToningShadowHue="0"
   crs:Sharpness="0"
   crs:GrainAmount="20"
   crs:ConvertToGrayscale="False"
   crs:ToneCurveName2012="Custom"
   crs:HasSettings="True">
   <crs:Name>
    <rdf:Alt>
     <rdf:li xml:lang="x-default">Faded &amp; Warm</rdf:li>
    </rdf:Alt>
   </crs:Name>
   <crs:ShortName>
    <rdf:Alt>
     <rdf:li xml:lang="x-default"/>
    </rdf:Alt>
   </crs:ShortName>
   <crs:Group>
    <rdf:Alt>
     <rdf:li xml:lang="x-default">Film looks</rdf:li>
    </rdf:Alt>
   </crs:Group>
   <crs:ToneCurvePV2012>
    <rdf:Seq>
     <rdf:li>0, 18</rdf:li>
     <rdf:li>64, 60</rdf:li>
     <rdf:li>190, 200</rdf:li>
     <rdf:li>255, 240</rdf:li>
    </rdf:Seq>
   </crs:ToneCurvePV2012>
   <crs:ToneCurvePV2012Red>
    <rdf:Seq>
     <rdf:li>0, 0</rdf:li>
     <rdf:li>255, 255</rdf:li>
    </rdf:Seq>
   </crs:ToneCurvePV2012Red>
   <crs:Look>
    <rdf:Description crs:Name="Adobe Color" crs:Amount="1"/>
   </crs:Look>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    /// The backlog's check: a Lightroom preset using Basic and Tone curve imports and applies.
    /// Its Basic settings, its curve and its grain apply; the profile is reported, not guessed at.
    #[test]
    fn a_lightroom_preset_imports_its_basic_settings_and_reports_the_rest() {
        let Imported { preset, ignored } = from_lightroom(LIGHTROOM, "file name").unwrap();
        assert_eq!((preset.name.as_str(), preset.folder.as_str()), ("Faded & Warm", "Film looks"));
        assert_eq!(preset.id, "lr-5A1B7B4C0D5E4F1E9A2B3C4D5E6F7A8B");
        assert_eq!(preset.white_balance, Some(Wb::Absolute { kelvin: 6100.0, tint: 12.0, relative: None }));
        assert_eq!(preset.bw, Some(false));
        let value = |p| preset.values.iter().find(|(q, _)| *q == p).map(|(_, v)| *v);
        assert_eq!(value(Param::Exposure), Some(0.35));
        assert_eq!((value(Param::Highlights), value(Param::Whites), value(Param::Vibrance)), (Some(-40.0), Some(0.0), Some(15.0)));
        // Fields the file doesn't have aren't part of the preset.
        assert_eq!((value(Param::Dehaze), value(Param::Vignette)), (None, None));
        assert_eq!(ignored, ["Profile"]);
        assert_eq!(value(Param::GrainAmount), Some(20.0));
        // The tone curve: its faded point curve, the default splits, and a zero Shadows amount.
        let curve = preset.curve.expect("the curve is read");
        assert_eq!(curve.point(Channel::Rgb).points(), [(0, 18), (64, 60), (190, 200), (255, 240)]);
        assert!(curve.point(Channel::Red).is_linear() && curve.point(Channel::Green).is_linear());
        assert_eq!((curve.splits(), value(Param::CurveShadows), value(Param::CurveLights)), ([25.0, 50.0, 75.0], Some(0.0), None));

        // Applied to a RAW photo: the Kelvin lands, Basic lands, what it lacks stays.
        let mut before = Settings::default();
        before.set(Param::Dehaze, 30.0);
        before.set(Param::Exposure, -1.0);
        before.bw = true;
        let out = preset.apply(&before, RAW);
        assert!((target_kelvin(5200.0, out.get(Param::Temp)) - 6100.0).abs() < 20.0);
        assert_eq!(out.get(Param::Tint), 8.0);
        assert_eq!((out.get(Param::Exposure), out.get(Param::Contrast), out.get(Param::Dehaze)), (0.35, 18.0, 30.0));
        assert!(!out.bw);
        assert_eq!(out.curve, curve);
        // On a JPEG the Kelvin has nothing to stand on: white balance is left alone.
        assert_eq!(preset.apply(&before, None).get(Param::Temp), 0.0);
    }

    /// Every preset that ships with Lightroom Classic (if it's installed) reads without a
    /// panic: it imports, or is refused with a reason. Run with `--ignored`; prints counts.
    #[test]
    #[ignore]
    fn reads_the_presets_installed_with_lightroom() {
        let root = Path::new("/Applications/Adobe Lightroom Classic/Adobe Lightroom Classic.app/Contents/Resources/Settings");
        let mut stack = vec![root.to_path_buf()];
        let (mut imported, mut refused, mut with_ignored) = (0, 0, 0);
        let mut features: std::collections::BTreeMap<String, usize> = Default::default();
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "xmp") {
                    let Ok(xml) = std::fs::read_to_string(&path) else { continue };
                    match from_lightroom(&xml, "file") {
                        Ok(Imported { preset, ignored }) => {
                            assert!(!preset.name.is_empty() && !preset.is_empty());
                            imported += 1;
                            with_ignored += usize::from(!ignored.is_empty());
                            for f in ignored {
                                *features.entry(f).or_default() += 1;
                            }
                        }
                        Err(reason) => {
                            refused += 1;
                            let kind = reason.split(" (").next().unwrap_or_default().to_string();
                            *features.entry(format!("refused: {kind}")).or_default() += 1;
                        }
                    }
                }
            }
        }
        println!("imported {imported} ({with_ignored} with something left out), refused {refused}");
        println!("{features:#?}");
        assert!(imported + refused == 0 || imported > 0);
    }

    #[test]
    fn exported_presets_read_back_the_same_and_odd_files_are_refused() {
        let mut preset = DevelopPreset::capture("Río <B&W> \"1\"", "Mine", &edited(), RAW, &PRESET_GROUPS);
        preset.id = "user-4".into();
        let xml = to_lightroom(&preset);
        assert!(xml.contains("crs:PresetType=\"Normal\"") && xml.contains("crs:Exposure2012=\"+0.70\""), "{xml}");
        assert!(xml.contains("crs:ConvertToGrayscale=\"True\"") && xml.contains("crs:Contrast2012=\"+20\""));
        let Imported { preset: back, ignored } = from_lightroom(&xml, "x").unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!((back.name.as_str(), back.folder.as_str(), back.bw), (preset.name.as_str(), "Mine", Some(true)));
        // Everything but the profile, which is Laika's own and has no place in a
        // Lightroom preset.
        let lightroom_has: Vec<_> = preset.values.iter().copied().filter(|(p, _)| *p != Param::ProfileAmount).collect();
        assert_eq!(back.values, lightroom_has);
        assert_eq!((back.profile, back.vignette_style), (None, preset.vignette_style));
        // The mixer goes out under Camera Raw's names, every band of every set.
        assert!(xml.contains("crs:LuminanceAdjustmentBlue=\"-25\"") && xml.contains("crs:GrayMixerOrange=\"+14\""), "{xml}");
        assert!(xml.contains("crs:HueAdjustmentMagenta=\"0\""));
        // The grade: the shadows' colour under Split Toning's names, unsigned; the rest as named.
        assert!(xml.contains("crs:SplitToningShadowHue=\"215\"") && xml.contains("crs:SplitToningShadowSaturation=\"22\""), "{xml}");
        assert!(xml.contains("crs:ColorGradeGlobalLum=\"-8\"") && xml.contains("crs:ColorGradeBlending=\"75\"") && xml.contains("crs:SplitToningBalance=\"0\""));
        // The Detail panel: unsigned amounts, a signed radius to a tenth.
        assert!(xml.contains("crs:Sharpness=\"45\"") && xml.contains("crs:SharpenRadius=\"+1.7\""), "{xml}");
        assert!(xml.contains("crs:ColorNoiseReduction=\"30\"") && xml.contains("crs:SharpenDetail=\"25\""));
        // Lens corrections and the transform: the switches as 1 or 0, the hue ranges, the sliders.
        assert_eq!(back.lens, preset.lens);
        assert!(xml.contains("crs:LensProfileEnable=\"1\"") && xml.contains("crs:AutoLateralCA=\"0\""), "{xml}");
        assert!(xml.contains("crs:DefringePurpleHueLo=\"20\"") && xml.contains("crs:DefringePurpleAmount=\"5\""));
        assert!(xml.contains("crs:PerspectiveRotate=\"-1.5\"") && xml.contains("crs:PerspectiveScale=\"95\""), "{xml}");
        assert!(xml.contains("crs:LensManualDistortionAmount=\"+12\"") && xml.contains("crs:LensProfileVignettingScale=\"100\""));
        // The tone curve goes out as Camera Raw's splits, name and four point lists.
        assert_eq!(back.curve, preset.curve);
        assert_eq!(back.curve.unwrap().point(Channel::Green).points(), [(0, 0), (120, 140), (255, 250)]);
        assert!(xml.contains("crs:ParametricMidtoneSplit=\"45\"") && xml.contains("crs:ParametricLights=\"+30\""), "{xml}");
        assert!(xml.contains("crs:ToneCurveName2012=\"Custom\"") && xml.contains("<rdf:li>120, 140</rdf:li>"));
        let (Some(Wb::Absolute { kelvin: a, tint: t1, .. }), Some(Wb::Absolute { kelvin: b, tint: t2, .. })) =
            (&back.white_balance, &preset.white_balance)
        else {
            panic!("absolute white balance")
        };
        assert!((a - b).abs() < 1.0 && (t1 - t2).abs() < 0.6);
        // The same preset exports with the same UUID, so a re-import replaces it.
        assert_eq!(back.id, from_lightroom(&to_lightroom(&preset), "x").unwrap().preset.id);

        // A relative one, as made from a JPEG.
        let relative = DevelopPreset::capture("Rel", "Mine", &edited(), None, &[Group::WhiteBalance]);
        let back = from_lightroom(&to_lightroom(&relative), "x").unwrap().preset;
        assert_eq!(back.white_balance, Some(Wb::Relative { temp: 12.0, tint: -5.0 }));

        assert!(from_lightroom("<svg/>", "x").is_err());
        let profile = LIGHTROOM.replace("PresetType=\"Normal\"", "PresetType=\"Look\"");
        assert!(from_lightroom(&profile, "x").unwrap_err().contains("profile"));
        let unsupported = r#"<rdf:Description xmlns:crs="x" crs:PresetType="Normal" crs:Look="Vintage 03" crs:PerspectiveUpright="4" crs:UprightVersion="151388160"/>"#;
        let error = from_lightroom(unsupported, "x").unwrap_err();
        assert!(error.contains("Profile") && error.contains("Upright"), "{error}");
        // Grain, the vignette's shape and style, and calibration are settings here now.
        let effects = r#"<rdf:Description xmlns:crs="x" crs:PresetType="Normal" crs:GrainAmount="30" crs:GrainSize="40" crs:PostCropVignetteAmount="-25" crs:PostCropVignetteStyle="1" crs:PostCropVignetteFeather="70" crs:RedHue="+12"/>"#;
        let Imported { preset: made, ignored } = from_lightroom(effects, "x").unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!(made.vignette_style, Some(VignetteStyle::HighlightPriority));
        assert_eq!(
            made.values,
            [(Param::Vignette, -25.0), (Param::VignetteFeather, 70.0), (Param::GrainAmount, 30.0), (Param::GrainSize, 40.0), (Param::CalRedHue, 12.0)]
        );
        // Profile corrections and chromatic aberration are settings here now, as Lightroom's
        // usual import preset has them; the fields that only describe them aren't reported.
        let lens = r#"<rdf:Description xmlns:crs="x" crs:PresetType="Normal" crs:LensProfileEnable="1" crs:AutoLateralCA="1" crs:LensProfileSetup="LensDefaults" crs:LensProfileDistortionScale="100" crs:PerspectiveUpright="0" crs:PerspectiveVertical="-12" crs:CropConstrainToWarp="1"/>"#;
        let Imported { preset: corrected, ignored } = from_lightroom(lens, "x").unwrap();
        assert!(ignored.is_empty(), "{ignored:?}");
        let found = corrected.lens.expect("lens corrections");
        assert!(found.profile && found.remove_ca && found.lens == 0 && found.purple_hue == (30.0, 70.0));
        assert_eq!(corrected.values, [(Param::LensProfileDistortion, 100.0), (Param::PerspVertical, -12.0)]);
        // Applied, they leave the panel's switch and the photo's Upright as they were.
        let mut base = Settings::default();
        base.lens.on = false;
        base.transform.upright = crate::imaging::lens::UprightMode::Level;
        let out = corrected.apply(&base, None);
        assert!(out.lens.profile && out.lens.remove_ca && !out.lens.on);
        assert_eq!((out.get(Param::PerspVertical), out.transform), (-12.0, base.transform));
        // Sharpening is a setting here now: a preset of nothing else is a preset.
        let sharpen = r#"<rdf:Description xmlns:crs="x" crs:PresetType="Normal" crs:Sharpness="60" crs:SharpenRadius="+1.3"/>"#;
        assert_eq!(from_lightroom(sharpen, "x").unwrap().preset.values, [(Param::SharpenAmount, 60.0), (Param::SharpenRadius, 1.3)]);
        // A preset of nothing but the parametric curve is a preset now.
        let curve_only = r#"<rdf:Description xmlns:crs="x" crs:PresetType="Normal" crs:ParametricDarks="-20"/>"#;
        assert_eq!(from_lightroom(curve_only, "x").unwrap().preset.values, [(Param::CurveDarks, -20.0)]);
        // A sidecar for a photo (no preset type, but settings) still reads as settings.
        let named = r#"<rdf:Description xmlns:crs="x" crs:Exposure2012="+1.00" crs:ToneCurveName2012="Linear"/>"#;
        let Imported { preset, ignored } = from_lightroom(named, "From file").unwrap();
        assert_eq!((preset.name.as_str(), preset.folder.as_str(), ignored.len()), ("From file", IMPORTED_FOLDER, 0));
    }
}
