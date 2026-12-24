//! JSON codecs for the types declared in the settings registry.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Appearance, DisplayPreference, Kind, LaunchCatalog};
use crate::{
    external::{Options, What},
    imaging::output::ColorSpace,
    ingest::Naming,
    photo_metadata::{self, Presets},
    save::BackupSchedule,
};

pub(super) trait Stored: Sized {
    const OPTIONAL: bool = false;
    fn decode(value: &Value, kind: Kind) -> Option<Self>;
    fn encode(&self) -> Value;
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::tether::Options {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let settings: Self = serde_json::from_value(value.clone()).ok()?;
        settings.capture.validate().ok()?;
        Some(settings)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::publish::Destinations {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone()).ok().filter(Self::valid)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::plugins::Registry {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::network::LastUse {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

impl Stored for crate::folders::WatchSettings {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let mut paths = std::collections::HashSet::new();
        let folders = value.get("folders")?.as_array()?.iter().map(|row| {
            let path = PathBuf::from(row.get("path")?.as_str()?);
            if !path.is_absolute() || !paths.insert(path.clone()) {
                return None;
            }
            let text = |key: &str| Option::<String>::decode(row.get(key).unwrap_or(&Value::Null), Kind::Text)
                .map(|value| value.filter(|text| !text.is_empty()));
            Some(crate::folders::WatchFolder {
                path,
                recursive: row.get("recursive")?.as_bool()?,
                develop: text("develop")?,
                metadata: text("metadata")?,
            })
        }).collect::<Option<Vec<_>>>()?;
        Some(Self { paused: value.get("paused")?.as_bool()?, folders })
    }

    fn encode(&self) -> Value {
        let folders: Vec<_> = self.folders.iter().map(|folder| json!({
            "path": folder.path.to_string_lossy(),
            "recursive": folder.recursive,
            "develop": folder.develop,
            "metadata": folder.metadata,
        })).collect();
        json!({"paused": self.paused, "folders": folders})
    }
}

impl<T: Stored> Stored for Option<T> {
    const OPTIONAL: bool = true;

    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        if value.is_null() {
            Some(None)
        } else {
            T::decode(value, kind).map(Some)
        }
    }

    fn encode(&self) -> Value {
        self.as_ref().map_or(Value::Null, Stored::encode)
    }
}

impl Stored for bool {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        value.as_bool()
    }
    fn encode(&self) -> Value {
        json!(self)
    }
}

macro_rules! string_choices {
    ($($choice:ty),+ $(,)?) => {$(
        impl Stored for $choice {
            fn decode(value: &Value, kind: Kind) -> Option<Self> {
                let Kind::Choice(choices) = kind else { return None };
                let id = value.as_str().filter(|id| choices.contains(id))?;
                Self::from_id(id)
            }
            fn encode(&self) -> Value {
                json!(self.id())
            }
        }
    )+};
}

use crate::{appearance::{AccessMode, Accent, Density, GridCells, InfoField, Surround}, region::{Altitude, DateOrder, Distance, TimeFormat, UiLanguage, WeekStart, Welcome}};
use crate::{app::{LibraryView, Sort}, library_behavior::{Advance, DayBoundary, DeleteConfirmation, OpenPhoto}};
use crate::{before_after::Mode as ComparisonMode, crop::Guides, develop_defaults::{DevelopDefaults, FineDrag, OverlayColor, ZoomTarget}};
use crate::metadata_policy::{KeywordStyle, Placement};
string_choices!(KeywordStyle, Placement, Welcome, UiLanguage, DateOrder, TimeFormat, WeekStart, Distance, Altitude,
    AccessMode, Accent, Density, GridCells, Surround, LibraryView, Sort, Advance,
    DayBoundary, DeleteConfirmation, OpenPhoto, ComparisonMode, Guides, FineDrag, OverlayColor, ZoomTarget,
    crate::imaging::proof::Intent, crate::imaging::retouch::Fill, crate::imaging::merge::Projection, crate::view_aids::Scope,
    crate::export::DragPhotoAs, crate::imaging::lettering::FontSource);

impl Stored for crate::imaging::annotation::Ink {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        Self::parse(value.as_str()?)
    }

    fn encode(&self) -> Value {
        json!(self.hex())
    }
}

impl Stored for DevelopDefaults {
    fn decode(value: &Value, _: Kind) -> Option<Self> { DevelopDefaults::decode(value) }
    fn encode(&self) -> Value { DevelopDefaults::encode(self) }
}

impl Stored for f64 {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        let Kind::Decimal { min, max } = kind else { return None };
        value.as_f64().filter(|number| (min as f64..=max as f64).contains(number))
    }

    fn encode(&self) -> Value {
        if self.fract() == 0.0 && *self >= 0.0 && *self <= u64::MAX as f64 {
            json!(*self as u64)
        } else {
            json!(self)
        }
    }
}

impl Stored for [InfoField; 3] {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let fields = value.as_array()?;
        let [first, second, third] = fields.as_slice() else { return None };
        let field = |line: &Value| InfoField::from_id(line.as_str()?);
        Some([field(first)?, field(second)?, field(third)?])
    }

    fn encode(&self) -> Value {
        json!(self.map(InfoField::id))
    }
}

macro_rules! unsigned {
    ($($ty:ty),+) => {$(
        impl Stored for $ty {
            fn decode(value: &Value, kind: Kind) -> Option<Self> {
                let Kind::Unsigned { min, max } = kind else { return None };
                let n = value.as_u64().filter(|n| (min..=max).contains(n))?;
                Self::try_from(n).ok()
            }
            fn encode(&self) -> Value { json!(self) }
        }
    )+};
}

unsigned!(u8, u32, usize, u64);

impl Stored for String {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        let text = value.as_str()?;
        if kind == Kind::TileUrl && !crate::tiles_net::valid_template(text) {
            return None;
        }
        if let Kind::Choice(ids) = kind && !ids.contains(&text) {
            return None;
        }
        Some(text.to_owned())
    }
    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::updates::Release {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone()).ok().filter(Self::valid)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

impl Stored for PathBuf {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        value
            .as_str()
            .filter(|path| !path.is_empty())
            .map(Into::into)
    }

    fn encode(&self) -> Value {
        json!(self.to_string_lossy())
    }
}

impl Stored for Vec<PathBuf> {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        value
            .as_array()?
            .iter()
            .map(|entry| PathBuf::decode(entry, kind))
            .collect()
    }

    fn encode(&self) -> Value {
        Value::Array(self.iter().map(Stored::encode).collect())
    }
}

impl Stored for LaunchCatalog {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        Some(match value.get("mode")?.as_str()? {
            "last_used" => Self::LastUsed,
            "default" => Self::Default,
            "specific" => Self::Specific(PathBuf::decode(value.get("path")?, kind)?),
            _ => return None,
        })
    }

    fn encode(&self) -> Value {
        match self {
            Self::LastUsed => json!({"mode": "last_used"}),
            Self::Default => json!({"mode": "default"}),
            Self::Specific(path) => json!({"mode": "specific", "path": path.encode()}),
        }
    }
}

impl Stored for DisplayPreference {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        Some(match value.get("mode")?.as_str()? {
            "system" => Self::System,
            "srgb" => Self::Srgb,
            "profile" => Self::Profile(PathBuf::decode(value.get("path")?, kind)?),
            _ => return None,
        })
    }

    fn encode(&self) -> Value {
        match self {
            Self::System => json!({"mode": "system"}),
            Self::Srgb => json!({"mode": "srgb"}),
            Self::Profile(path) => json!({"mode": "profile", "path": path.encode()}),
        }
    }
}

impl Stored for ColorSpace {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let id = value.as_str()?;
        Self::ALL.into_iter().find(|space| space.id() == id)
    }

    fn encode(&self) -> Value {
        json!(self.id())
    }
}

impl Stored for super::MonitorPreferences {
    fn decode(value: &Value, kind: Kind) -> Option<Self> {
        value.as_object()?.iter().map(|(id, value)| {
            if id.trim().is_empty() || id.chars().any(char::is_control) {
                return None;
            }
            let profile = value.get("profile").map_or(Some(None), |profile| {
                <Option<DisplayPreference>>::decode(profile, kind)
            })?;
            let hdr_preview = value.get("hdr_preview").map_or(Some(false), Value::as_bool)?;
            Some((id.clone(), super::MonitorPreference { profile, hdr_preview }))
        }).collect()
    }

    fn encode(&self) -> Value {
        Value::Object(self.iter().map(|(id, choice)| {
            (id.clone(), json!({
                "profile": choice.profile.encode(),
                "hdr_preview": choice.hdr_preview
            }))
        }).collect())
    }
}

impl Stored for Appearance {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let id = value.as_str()?;
        Self::ALL
            .into_iter()
            .map(|(choice, _)| choice)
            .find(|choice| choice.id() == id)
    }

    fn encode(&self) -> Value {
        json!(self.id())
    }
}

impl Stored for BackupSchedule {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let id = value.as_str()?;
        Self::ALL.into_iter().find(|choice| choice.id() == id)
    }

    fn encode(&self) -> Value {
        json!(self.id())
    }
}

impl Stored for Naming {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        Some(match value.get("mode")?.as_str()? {
            "original" => Self::Original,
            "date" => Self::DateAndOriginal,
            // Older builds could omit the prefix, which means an empty prefix.
            "custom" => Self::Custom(value.get("prefix").map_or(Some(""), Value::as_str)?.into()),
            "template" => {
                let pattern = value.get("pattern")?.as_str()?;
                if pattern.trim().is_empty() || !crate::filename::valid(pattern, crate::filename::FILE_TOKENS) {
                    return None;
                }
                Self::Template { pattern: pattern.into(), text: value.get("prefix").and_then(Value::as_str).unwrap_or_default().into() }
            }
            _ => return None,
        })
    }

    fn encode(&self) -> Value {
        match self {
            Self::Template { pattern, text } => json!({"mode": "template", "pattern": pattern, "prefix": text}),
            _ => json!({"mode": self.id(), "prefix": self.prefix()}),
        }
    }
}

impl Stored for Options {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let object = value.as_object()?;
        let default = Self::default();
        let what = object
            .get("what")
            .map_or(Some(default.what), |v| What::from_id(v.as_str()?))?;
        let sixteen_bit = object
            .get("sixteen_bit")
            .map_or(Some(default.sixteen_bit), Value::as_bool)?;
        let space = object.get("space").map_or(Some(default.space), |v| {
            let id = v.as_str()?;
            ColorSpace::ALL.into_iter().find(|space| space.id() == id)
        })?;
        Some(Self {
            what,
            sixteen_bit,
            space,
        })
    }

    fn encode(&self) -> Value {
        self.to_json()
    }
}

impl Stored for Presets {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let entries = value.as_object()?;
        let valid = entries.iter().all(|(name, fields)| {
            !name.trim().is_empty()
                && fields.as_object().is_some_and(|fields| {
                    !fields.is_empty()
                        && fields
                            .iter()
                            .all(|(key, value)| !known_metadata_field(key) || value.is_string())
                })
        });
        valid.then(|| photo_metadata::presets_from_json(value))
    }

    fn encode(&self) -> Value {
        photo_metadata::presets_to_json(self)
    }
}

fn known_metadata_field(key: &str) -> bool {
    photo_metadata::Field::ALL
        .iter()
        .any(|field| field.id() == key)
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn preserve_unknown_presets(next: &mut Value, old: &Value) {
    let (Some(next), Some(old)) = (next.as_object_mut(), old.as_object()) else {
        return;
    };
    for (name, saved_fields) in old {
        let Some(saved) = saved_fields.as_object() else {
            continue;
        };
        if let Some(updated) = next.get_mut(name).and_then(Value::as_object_mut) {
            for (field, value) in saved
                .iter()
                .filter(|(field, _)| !known_metadata_field(field))
            {
                updated.insert(field.clone(), value.clone());
            }
        } else if !saved.is_empty() && saved.keys().all(|field| !known_metadata_field(field)) {
            // A preset made entirely of newer fields was never exposed to this build.
            next.insert(name.clone(), saved_fields.clone());
        }
    }
}

impl Stored for super::WindowState {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let width = u32::try_from(value.get("width")?.as_u64()?).ok()?;
        let height = u32::try_from(value.get("height")?.as_u64()?).ok()?;
        let section = value.get("section")?.as_str()?;
        let section = super::Section::VISIBLE
            .into_iter()
            .find(|s| s.id() == section)?;
        Some(Self::new(width, height, section))
    }

    fn encode(&self) -> Value {
        json!({"width": self.width, "height": self.height, "section": self.section.id()})
    }
}

impl Stored for [String; 5] {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let names: [String; 5] = value
            .as_array()?
            .iter()
            .map(|name| name.as_str().map(|name| name.trim().to_owned()))
            .collect::<Option<Vec<_>>>()?
            .try_into()
            .ok()?;
        names
            .iter()
            .enumerate()
            .all(|(index, name)| {
                !name.is_empty()
                    && !names[..index]
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(name))
            })
            .then_some(names)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::shortcuts::Keymaps {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        Self::checked(value)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::actions::Library {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let library: Self = serde_json::from_value(value.clone()).ok()?;
        library.valid().then_some(library)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for crate::actions::Hooks {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let hooks: Self = serde_json::from_value(value.clone()).ok()?;
        hooks.after_import.iter().chain(&hooks.after_export)
            .all(|id| uuid::Uuid::parse_str(id).is_ok()).then_some(hooks)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Stored for Vec<crate::external::EditorPreset> {
    fn decode(value: &Value, _: Kind) -> Option<Self> {
        let presets: Self = serde_json::from_value(value.clone()).ok()?;
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut shortcuts: Vec<&crate::shortcuts::Binding> = Vec::new();
        for preset in &presets {
            if !preset.valid() || !ids.insert(preset.id) || !names.insert(preset.name.trim().to_lowercase()) {
                return None;
            }
            if let Some(key) = &preset.shortcut {
                if shortcuts.iter().any(|other| key.equivalent(other)) {
                    return None;
                }
                shortcuts.push(key);
            }
        }
        Some(presets)
    }

    fn encode(&self) -> Value {
        json!(self)
    }
}
