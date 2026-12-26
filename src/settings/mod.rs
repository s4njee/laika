//! Typed app defaults and catalog overrides. Workspace state has its own storage.

mod catalog;
mod registry;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod reset;
mod store;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod transfer;
mod value;

pub(crate) use catalog::{CatalogSettings, META_KEY as CATALOG_META_KEY};
pub(crate) use registry::*;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LaunchCatalog {
    #[default]
    LastUsed,
    Default,
    Specific(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
    Editing,
}

impl Appearance {
    pub(crate) const ALL: [(Self, &'static str); 4] = [
        (Self::System, "System"),
        (Self::Light, "Light"),
        (Self::Dark, "Dark"),
        (Self::Editing, "Editing"),
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Editing => "editing",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportDefaults {
    destination: Option<PathBuf>,
    naming: Option<crate::ingest::Naming>,
    skip_duplicates: Option<bool>,
    additional: Vec<(&'static str, Value)>,
}

impl ImportDefaults {
    /// Effective defaults replace these fields in the catalog’s last-used import options.
    pub(crate) fn apply(&self, saved: Option<Value>) -> Option<Value> {
        if *self == Self::default() {
            return saved;
        }
        let mut options = saved
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        if let Some(path) = &self.destination {
            options.insert("destination".into(), json!(path.to_string_lossy()));
        }
        if let Some(naming) = &self.naming {
            options.insert("naming".into(), json!(naming.id()));
            options.insert("custom_name".into(), json!(naming.prefix()));
            if let crate::ingest::Naming::Template { pattern, .. } = naming {
                options.insert("name_template".into(), json!(pattern));
            } else {
                options.remove("name_template");
            }
        }
        if let Some(skip) = self.skip_duplicates {
            options.insert("skip_duplicates".into(), json!(skip));
        }
        for (key, value) in &self.additional {
            options.insert((*key).into(), value.clone());
        }
        Some(Value::Object(options))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DisplayPreference {
    #[default]
    System,
    Srgb,
    Profile(PathBuf),
}

/// Preferences keyed by stable platform display identifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MonitorPreference {
    pub profile: Option<DisplayPreference>,
    pub hdr_preview: bool,
}

pub(crate) type MonitorPreferences = std::collections::BTreeMap<String, MonitorPreference>;

const RECENT_LIMIT: usize = 8;

impl Prefs {
    pub(crate) fn launch_path(&self) -> Option<&Path> {
        match self.get(&LAUNCH_CATALOG) {
            LaunchCatalog::LastUsed => self.get(&CATALOG).as_deref().filter(|path| path.is_file()),
            LaunchCatalog::Default => None,
            LaunchCatalog::Specific(path) => Some(path),
        }
    }

    pub(crate) fn opened(&mut self, catalog: &Path) {
        let recent = self.edit(&RECENT);
        recent.retain(|path| path != catalog);
        recent.insert(0, catalog.to_path_buf());
        recent.truncate(RECENT_LIMIT);
        self.set(&CATALOG, Some(catalog.to_path_buf()));
    }

    pub(crate) fn import_defaults(&self) -> ImportDefaults {
        ImportDefaults {
            destination: self.get(&IMPORT_DESTINATION).clone(),
            naming: self.get(&IMPORT_NAMING).clone(),
            skip_duplicates: self.value(&IMPORT_SKIP_DUPLICATES),
            additional: [
                ("mode", (IMPORT_MODE.definition.read)(self)),
                ("date_pattern", (IMPORT_DATE_PATTERN.definition.read)(self)),
                ("preset", (IMPORT_DEVELOP_PRESET.definition.read)(self)),
                ("metadata_preset", (IMPORT_METADATA_PRESET.definition.read)(self)),
                ("keywords", (IMPORT_KEYWORDS.definition.read)(self)),
                ("smart_previews", (IMPORT_SMART_PREVIEWS.definition.read)(self)),
                ("pair_raw_jpeg", (IMPORT_PAIR.definition.read)(self)),
                ("jpeg_on_top", (IMPORT_JPEG_ON_TOP.definition.read)(self)),
                ("ignore_patterns", (IMPORT_PATTERNS.definition.read)(self)),
                ("minimum_kb", (IMPORT_MINIMUM_KB.definition.read)(self)),
                ("hide_folders", (IMPORT_HIDE_FOLDERS.definition.read)(self)),
                ("include_video", (IMPORT_INCLUDE_VIDEO.definition.read)(self)),
                ("open_card", (IMPORT_OPEN_CARD.definition.read)(self)),
                ("eject_card", (IMPORT_EJECT.definition.read)(self)),
                ("second_copy", (IMPORT_SECOND_COPY.definition.read)(self)),
                ("second_folder", (IMPORT_SECOND_FOLDER.definition.read)(self)),
                ("verify_copies", (IMPORT_VERIFY.definition.read)(self)),
            ].into_iter().filter(|(_, value)| !value.is_null()).collect(),
        }
    }
}

pub(crate) use store::report_rejected;

#[cfg(all(test, not(target_family = "wasm")))]
mod tests;
