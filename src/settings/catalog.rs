//! Sparse catalog overrides, stored together in the catalog's settings metadata.

use serde_json::{Map, Value};

use super::{AUTO_WRITE_XMP, BACKUP_SCHEDULE, LABEL_NAMES, Prefs, REGISTRY, Scope, Setting};
use crate::{catalog::Catalog, db::Db, save::BackupSchedule};

pub(crate) const META_KEY: &str = "settings";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum CatalogSettings {
    #[default]
    Legacy,
    Overrides(Map<String, Value>),
    Unreadable(String),
}

impl CatalogSettings {
    pub(crate) fn from_meta(text: Option<String>) -> Self {
        match text {
            None => Self::Legacy,
            Some(text) => match serde_json::from_str(&text) {
                Ok(Value::Object(fields)) => Self::Overrides(fields),
                _ => Self::Unreadable(text),
            },
        }
    }

    pub(crate) fn to_meta(&self) -> Option<String> {
        match self {
            Self::Legacy => None,
            Self::Overrides(overrides) => serde_json::to_string(overrides).ok(),
            Self::Unreadable(text) => Some(text.clone()),
        }
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        matches!(self, Self::Overrides(fields) if fields.contains_key(id))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn reset_changes(
        &self,
        prefs: &Prefs,
        definitions: &[&'static super::Definition],
    ) -> Vec<super::reset::Change> {
        let Self::Overrides(fields) = self else {
            return Vec::new();
        };
        definitions
            .iter()
            .filter_map(|definition| {
                let before = fields.get(definition.id)?.clone();
                let after = (definition.read)(prefs);
                Some(super::reset::Change {
                    definition,
                    before,
                    after,
                })
            })
            .collect()
    }

    pub(crate) fn uses_override(&self, setting: &super::Definition) -> bool {
        matches!(self, Self::Overrides(fields) if fields.get(setting.id).is_some_and(
            |raw| (setting.decode)(&mut Prefs::default(), raw)
        ))
    }

    pub(crate) fn override_value<T>(&self, setting: &Setting<T>) -> Option<T> {
        let Self::Overrides(fields) = self else {
            return None;
        };
        (setting.decode)(fields.get(setting.definition.id)?)
    }

    pub(crate) fn value<T: Clone>(&self, prefs: &Prefs, setting: &Setting<T>) -> T {
        self.override_value(setting)
            .unwrap_or_else(|| prefs.get(setting).clone())
    }

    pub(crate) fn resolve(&self, prefs: &Prefs) -> Prefs {
        let mut effective = prefs.clone();
        if let Self::Overrides(fields) = self {
            for entry in REGISTRY
                .iter()
                .filter(|entry| entry.scope == Scope::Catalog)
            {
                if let Some(value) = fields.get(entry.id) {
                    (entry.decode)(&mut effective, value);
                }
            }
        }
        effective.edited.clear();
        effective
    }

    fn fields(&mut self) -> Result<&mut Map<String, Value>, String> {
        if matches!(self, Self::Legacy) {
            *self = Self::Overrides(Map::new());
        }
        match self {
            Self::Overrides(fields) => Ok(fields),
            _ => Err("The catalog’s settings could not be read.".into()),
        }
    }

    pub(crate) fn set<T>(&mut self, setting: &Setting<T>, value: T) -> Result<(), String> {
        if setting.definition.scope != Scope::Catalog {
            return Err("Only catalog settings can be overridden.".into());
        }
        self.fields()?
            .insert(setting.definition.id.into(), (setting.encode)(&value));
        Ok(())
    }

    pub(crate) fn clear(&mut self, id: &str) -> Result<(), String> {
        self.fields()?.remove(id);
        Ok(())
    }

    /// Validate all entries before installing the edited snapshot. Retain unknown keys,
    /// including newer fields inside an existing setting's object.
    pub(crate) fn edited(
        &self,
        defaults: &Prefs,
        edit: impl FnOnce(&mut Prefs),
    ) -> Result<Self, String> {
        let mut effective = self.resolve(defaults);
        edit(&mut effective);
        let mut next = self.clone();
        let fields = next.fields()?;
        for id in std::mem::take(&mut effective.edited) {
            let entry = REGISTRY
                .iter()
                .find(|entry| entry.id == id && entry.scope == Scope::Catalog)
                .ok_or("Only catalog settings can be overridden.")?;
            let raw = (entry.read)(&effective);
            if !(entry.decode)(&mut effective, &raw) {
                return Err(format!(
                    "{} expects {}.",
                    entry.label,
                    entry.kind.expected()
                ));
            }
            let mut value = (entry.read)(&effective);
            if let super::Kind::Object { fields: known, .. } = entry.kind
                && let (Some(old), Some(new)) = (
                    fields.get(id).and_then(Value::as_object),
                    value.as_object_mut(),
                )
            {
                for (key, value) in old.iter().filter(|(key, _)| !known.contains(&key.as_str())) {
                    new.insert(key.clone(), value.clone());
                }
            }
            fields.insert(id.into(), value);
        }
        Ok(next)
    }

    /// Preserve settings the previous build was actually using. An explicit V20 app
    /// preference already superseded the old catalog value, so don't revive that value.
    pub(crate) fn initialize(catalog: &mut Catalog, db: Option<&Db>, prefs: &Prefs) -> bool {
        if !matches!(catalog.settings, Self::Legacy) {
            return false;
        }
        let mut settings = Self::Overrides(Map::new());
        if prefs.value(&AUTO_WRITE_XMP).is_none()
            && let Some(on) = db
                .and_then(|db| db.meta("auto_write_xmp"))
                .and_then(|value| match value.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                })
        {
            settings
                .set(&AUTO_WRITE_XMP, Some(on))
                .expect("catalog setting");
        }
        if prefs.value(&BACKUP_SCHEDULE).is_none()
            && let Some(schedule) = db
                .and_then(|db| db.meta("backup_schedule"))
                .and_then(|value| {
                    BackupSchedule::ALL
                        .into_iter()
                        .find(|schedule| schedule.id() == value)
                })
        {
            settings
                .set(&BACKUP_SCHEDULE, Some(schedule))
                .expect("catalog setting");
        }
        if catalog.label_names != crate::catalog::default_label_names()
            && LABEL_NAMES.accepts(&catalog.label_names)
        {
            settings
                .set(&LABEL_NAMES, catalog.label_names.clone())
                .expect("catalog setting");
        }
        catalog.settings = settings;
        true
    }
}

impl crate::app::Laika {
    pub(crate) fn catalog_setting<T: Clone>(&self, setting: &Setting<T>) -> T {
        self.catalog.settings.value(&self.prefs, setting)
    }

    pub(crate) fn initialize_catalog_settings(&mut self) {
        let db = self.db.as_ref().map(crate::save::lock);
        self.catalog_dirty |=
            CatalogSettings::initialize(&mut self.catalog, db.as_deref(), &self.prefs);
        drop(db);
        self.load_metadata_settings();
        self.catalog.history_limit = self.catalog_setting(&super::HISTORY_LIMIT) as usize;
        self.update_effective_labels();
        self.timeline_starts_at_four = self.catalog_setting(&super::TIMELINE_DAY_BOUNDARY).at_four();
    }

    pub(crate) fn change_catalog_preferences(
        &mut self,
        cx: &mut gpui_pre::Context<Self>,
        edit: impl FnOnce(&mut Prefs),
    ) -> bool {
        self.change_catalog_preferences_grouped(None, cx, edit)
    }

    pub(crate) fn change_catalog_preferences_grouped(
        &mut self,
        grouping: Option<crate::undo::Group>,
        cx: &mut gpui_pre::Context<Self>,
        edit: impl FnOnce(&mut Prefs),
    ) -> bool {
        let edited = self.catalog.settings.edited(&self.prefs, edit);
        self.install_catalog_preferences(edited, grouping, cx)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn reset_catalog_preferences(
        &mut self,
        changes: &[super::reset::Change],
        cx: &mut gpui_pre::Context<Self>,
    ) -> bool {
        let edited = (|| {
            let mut next = self.catalog.settings.clone();
            let fields = next.fields()?;
            for change in changes {
                let def = change.definition;
                if fields.get(def.id) != Some(&change.before)
                    || (def.read)(&self.prefs) != change.after
                {
                    return Err("Settings changed while the confirmation was open.".into());
                }
                fields.remove(def.id);
            }
            Ok(next)
        })();
        self.install_catalog_preferences(edited, None, cx)
    }

    fn install_catalog_preferences(
        &mut self,
        next: Result<CatalogSettings, String>,
        grouping: Option<crate::undo::Group>,
        cx: &mut gpui_pre::Context<Self>,
    ) -> bool {
        if self.prefs_enabled && self.db.is_none() {
            self.show_notice("Open a catalog before changing its settings.", cx);
            return false;
        }
        let next = match next {
            Ok(next) => next,
            Err(error) => {
                self.show_notice(error, cx);
                return false;
            }
        };
        if next == self.catalog.settings {
            return true;
        }
        self.record_label_names(
            self.catalog.settings.override_value(&LABEL_NAMES),
            next.override_value(&LABEL_NAMES),
            grouping,
        );
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let was_indexing_people = self.people_enabled();
        let previous = std::mem::replace(&mut self.catalog.settings, next);
        self.catalog_dirty = true;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if was_indexing_people && !self.people_enabled() {
            self.stop_people_scan();
            if let Err(error) = self.flush_blocking() {
                self.catalog.settings = previous;
                self.catalog_dirty = true;
                self.show_notice(format!("Couldn’t turn off People indexing: {error}"), cx);
                return false;
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = previous;
        self.catalog_preferences_changed(cx);
        cx.notify();
        true
    }

    pub(crate) fn update_effective_labels(&mut self) {
        let names = self.catalog_setting(&LABEL_NAMES);
        if names != self.catalog.label_names {
            self.dirty.extend(self.catalog.apply_label_names(names));
            self.catalog_dirty = true;
            self.gallery = None;
            self.timeline = None;
        }
    }

    pub(crate) fn catalog_preferences_changed(&mut self, cx: &mut gpui_pre::Context<Self>) {
        let was_writing = self.auto_write_xmp;
        self.refresh_smart_storage();
        self.load_metadata_settings();
        self.catalog.history_limit = self.catalog_setting(&super::HISTORY_LIMIT) as usize;
        self.update_effective_labels();
        self.apply_timeline_boundary(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.people_settings_changed(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.similarity_settings_changed(cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.refresh_folder_watches(cx);

        if !was_writing && self.auto_write_xmp && self.db.is_some() {
            // Persist the choice before it can cause any writes to original files.
            match self.flush_blocking() {
                Ok(()) => self.save_all_metadata(cx),
                Err(error) => {
                    self.show_notice(format!("Couldn’t save the XMP setting: {error}"), cx)
                }
            }
        }
        if self.catalog_dirty {
            self.save_now(cx);
        }
    }
}
