//! Versioned settings persistence and recovery. The preference lock covers both files.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{io, path::Path};

use super::{
    Definition, Kind, Prefs, REGISTRY, UPDATE_AUTOMATIC, UPDATE_CHECKED_AT, UPDATE_LATEST_TAG,
};

const VERSION: u64 = 1;
const RECOVERY_EXTENSION: &str = "recovery.json";

pub(crate) struct Rejected {
    id: &'static str,
    label: &'static str,
    reason: String,
    fingerprint: String,
}

impl Rejected {
    fn setting(entry: &Definition, raw: &Value, restored: bool) -> Self {
        let expected = entry.kind.expected();
        let fallback = if restored {
            "the last valid value"
        } else {
            "the default"
        };
        Self {
            id: entry.id,
            label: entry.label,
            reason: format!("Expected {expected}. Laika used {fallback}."),
            fingerprint: format!("{:x}", Sha256::digest(raw.to_string())),
        }
    }

    fn document(error: &io::Error, restored: bool, bytes: &[u8]) -> Self {
        let fallback = if restored {
            " last valid settings"
        } else {
            " defaults"
        };
        Self {
            id: "preferences.json",
            label: "Preferences file",
            reason: format!(
                "Couldn’t read the preferences document. Laika used{fallback}. {error}"
            ),
            fingerprint: format!("{:x}", Sha256::digest(bytes)),
        }
    }
}

fn read_json(path: &Path) -> io::Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn object(value: &Value) -> io::Result<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| io::Error::other("Expected a JSON object."))
}

fn version(document: &Value) -> io::Result<u64> {
    object(document)?;
    document.get("version").map_or(Ok(0), |raw| {
        raw.as_u64()
            .ok_or_else(|| io::Error::other("Expected a whole-number settings version."))
    })
}

fn remove_pointer(document: &mut Value, pointer: &str) {
    let (parent, key) = pointer.rsplit_once('/').expect("settings legacy path");
    if let Some(object) = document.pointer_mut(parent).and_then(Value::as_object_mut) {
        object.remove(key);
    }
}

/// Copy each registered flat value into its stable id and leave unknown legacy keys in place.
fn migrate_flat(document: &mut Value) {
    let mut fields = Map::new();
    for entry in REGISTRY {
        if let Some(value) = document.pointer(entry.legacy).cloned() {
            fields.insert(entry.id.into(), value);
            remove_pointer(document, entry.legacy);
        }
    }
    // A legacy updates object already superseded the separate update file, even if empty.
    if document.get("updates").is_some() {
        fields
            .entry(UPDATE_AUTOMATIC.definition.id)
            .or_insert(json!(false));
    }
    for key in ["import", "updates"] {
        if document
            .get(key)
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            document
                .as_object_mut()
                .expect("settings object")
                .remove(key);
        }
    }
    if let Some(settings) = document.get_mut("settings") {
        if let Some(existing) = settings.as_object_mut() {
            for (id, value) in fields {
                existing.entry(id).or_insert(value);
            }
        }
    } else {
        document["settings"] = Value::Object(fields);
    }
}

const MIGRATIONS: [fn(&mut Value); VERSION as usize] = [migrate_flat];

fn materialize(document: &mut Value, path: &Path) -> io::Result<u64> {
    let version = version(document)?;
    if document
        .get("settings")
        .is_some_and(|value| !value.is_object())
    {
        return Err(io::Error::other("Expected a settings object."));
    }
    if version > VERSION && document.get("settings").is_none() {
        return Err(io::Error::other(
            "This newer preferences file has no recognized settings object.",
        ));
    }
    for (index, migration) in MIGRATIONS
        .iter()
        .enumerate()
        .skip(version.min(VERSION) as usize)
    {
        migration(document);
        document["version"] = json!(index + 1);
    }
    if version > VERSION {
        return Ok(version);
    }
    let fields = document
        .as_object_mut()
        .expect("settings object")
        .entry("settings")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .expect("settings fields");
    let updates = [
        UPDATE_AUTOMATIC.definition,
        UPDATE_CHECKED_AT.definition,
        UPDATE_LATEST_TAG.definition,
    ];
    if !fields
        .keys()
        .any(|id| updates.iter().any(|entry| entry.id == id))
        && let Ok(Some(legacy)) = read_json(&path.with_file_name("update-preferences.json"))
    {
        for entry in updates {
            let key = entry
                .legacy
                .rsplit('/')
                .next()
                .expect("legacy update field");
            if let Some(value) = legacy.get(key) {
                fields.insert(entry.id.into(), value.clone());
            }
        }
    }
    Ok(version)
}

struct Loaded {
    prefs: Prefs,
    document: Value,
    recovery: Value,
    original: Option<Value>,
    broken: Option<io::Error>,
    rejected: Vec<Rejected>,
}

impl Loaded {
    fn read(path: &Path) -> Self {
        let mut recovery = read_json(&path.with_extension(RECOVERY_EXTENSION))
            .ok()
            .flatten()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        if !recovery["good"].is_object() {
            recovery["good"] = json!({});
        }
        let mut document = json!({});
        let mut original = None;
        let broken = match read_json(path) {
            Ok(value) => {
                document = value.clone().unwrap_or_else(|| json!({}));
                original = value;
                materialize(&mut document, path).err()
            }
            Err(error) => Some(error),
        };
        let mut rejected = Vec::new();
        if let Some(error) = &broken {
            let bytes = std::fs::read(path).unwrap_or_default();
            rejected.push(Rejected::document(
                error,
                recovery["good"]
                    .as_object()
                    .is_some_and(|good| !good.is_empty()),
                &bytes,
            ));
        }
        let mut prefs = Prefs::default();
        for entry in REGISTRY {
            let current = broken
                .is_none()
                .then(|| document["settings"].get(entry.id))
                .flatten();
            match current {
                Some(raw) if (entry.decode)(&mut prefs, raw) => {
                    recovery["good"][entry.id] = raw.clone();
                }
                Some(raw) => {
                    let restored = recovery["good"]
                        .get(entry.id)
                        .is_some_and(|last| (entry.decode)(&mut prefs, last));
                    rejected.push(Rejected::setting(entry, raw, restored));
                }
                None if broken.is_some() => {
                    if let Some(last) = recovery["good"].get(entry.id) {
                        (entry.decode)(&mut prefs, last);
                    }
                }
                None => {
                    // A removed setting intentionally goes back to its declared default.
                    recovery["good"]
                        .as_object_mut()
                        .expect("recovery values")
                        .remove(entry.id);
                }
            }
        }
        Self {
            prefs,
            document,
            recovery,
            original,
            broken,
            rejected,
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn claim_rejections(&mut self) {
        if !self.recovery["reported"].is_object() {
            self.recovery["reported"] = json!({});
        }
        let sent = self.recovery["reported"]
            .as_object_mut()
            .expect("recovery reports");
        sent.retain(|id, _| self.rejected.iter().any(|issue| issue.id == id));
        self.rejected.retain(|issue| {
            sent.insert(issue.id.into(), json!(issue.fingerprint))
                .as_ref()
                .and_then(Value::as_str)
                != Some(issue.fingerprint.as_str())
        });
    }

    #[cfg(not(target_family = "wasm"))]
    fn commit_edits(&mut self) -> io::Result<()> {
        let edited = std::mem::take(&mut self.prefs.edited);
        for entry in REGISTRY.iter().filter(|entry| edited.contains(entry.id)) {
            let mut raw = (entry.read)(&self.prefs);
            if !(entry.decode)(&mut self.prefs, &raw) {
                return Err(io::Error::other(format!(
                    "{} expects {}.",
                    entry.label,
                    entry.kind.expected()
                )));
            }
            let current = &self.document["settings"][entry.id];
            if let Kind::Object { fields, .. } = entry.kind
                && let (Some(next), Some(old)) = (raw.as_object_mut(), current.as_object())
            {
                for (field, value) in old
                    .iter()
                    .filter(|(field, _)| !fields.contains(&field.as_str()))
                {
                    next.insert(field.clone(), value.clone());
                }
            }
            if entry.kind == Kind::Presets {
                super::value::preserve_unknown_presets(&mut raw, current);
            }
            self.document["settings"][entry.id] = raw.clone();
            self.recovery["good"][entry.id] = raw;
        }
        Ok(())
    }

    #[cfg(not(target_family = "wasm"))]
    fn save(self, path: &Path, write_settings: bool) -> io::Result<(Prefs, Vec<Rejected>)> {
        use crate::prefs::write_json;
        if write_settings && self.original.as_ref() != Some(&self.document) {
            write_json(path, &self.document)?;
        }
        let snapshot = path.with_extension(RECOVERY_EXTENSION);
        let current = read_json(&snapshot).ok().flatten();
        if current.as_ref() != Some(&self.recovery)
            && (current.is_some()
                || ["good", "reported"].iter().any(|key| {
                    self.recovery[key]
                        .as_object()
                        .is_some_and(|map| !map.is_empty())
                }))
            && let Err(error) = write_json(&snapshot, &self.recovery)
        {
            log::warn!("Couldn't update settings recovery: {error}");
        }
        Ok((self.prefs, self.rejected))
    }
}

impl Prefs {
    pub(crate) fn load(path: &Path) -> Self {
        Loaded::read(path).prefs
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn saved_reset_changes(
        path: &Path,
        definitions: &[&'static Definition],
    ) -> io::Result<Vec<super::reset::Change>> {
        let loaded = Loaded::read(path);
        if let Some(error) = loaded.broken {
            return Err(error);
        }
        Ok(definitions.iter().filter_map(|entry| super::reset::Change::app(
            entry, &loaded.prefs, loaded.document["settings"].get(entry.id),
        )).collect())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn reset_saved(
        path: &Path,
        changes: &[super::reset::Change],
    ) -> io::Result<Self> {
        Self::apply_confirmed(path, changes, true)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn apply_confirmed(
        path: &Path,
        changes: &[super::reset::Change],
        compare_stored: bool,
    ) -> io::Result<Self> {
        let _lock = crate::prefs::lock_json(path)?;
        let mut loaded = Loaded::read(path);
        if let Some(error) = loaded.broken.take() {
            return Err(error);
        }
        for change in changes {
            let def = change.definition;
            let before = compare_stored
                .then(|| loaded.document["settings"].get(def.id)).flatten().cloned()
                .unwrap_or_else(|| (def.read)(&loaded.prefs));
            if before != change.before {
                return Err(io::Error::other("Settings changed while the confirmation was open."));
            }
            change.apply(&mut loaded.prefs);
        }
        loaded.commit_edits()?;
        loaded.save(path, true).map(|(prefs, _)| prefs)
    }

    pub(crate) fn load_for_app(path: &Path) -> (Self, Vec<Rejected>) {
        #[cfg(not(target_family = "wasm"))]
        if let Ok(_lock) = crate::prefs::lock_json(path) {
            let mut loaded = Loaded::read(path);
            let migrate_existing = loaded.original.is_some() && loaded.broken.is_none();
            loaded.claim_rejections();
            if let Ok(result) = loaded.save(path, migrate_existing) {
                return result;
            }
        }
        let loaded = Loaded::read(path);
        (loaded.prefs, loaded.rejected)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn modify(
        path: &Path,
        edit: impl FnOnce(&mut Self),
    ) -> io::Result<(Self, Vec<Rejected>)> {
        Self::transaction(path, true, |prefs| {
            edit(prefs);
            true
        })
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn modify_when(
        path: &Path,
        edit: impl FnOnce(&mut Self) -> bool,
    ) -> io::Result<Self> {
        Self::transaction(path, false, edit).map(|(prefs, _)| prefs)
    }

    #[cfg(not(target_family = "wasm"))]
    fn transaction(
        path: &Path,
        report: bool,
        edit: impl FnOnce(&mut Self) -> bool,
    ) -> io::Result<(Self, Vec<Rejected>)> {
        let _lock = crate::prefs::lock_json(path)?;
        let mut loaded = Loaded::read(path);
        if let Some(error) = loaded.broken.take() {
            return Err(error);
        }
        let before = loaded.prefs.clone();
        let changed = edit(&mut loaded.prefs);
        if changed {
            loaded.commit_edits()?;
        } else {
            loaded.prefs = before;
        }
        if report {
            loaded.claim_rejections();
        }
        let write_settings = changed || loaded.original.is_some();
        loaded.save(path, write_settings)
    }
}

pub(crate) fn report_rejected(
    app: &mut crate::app::Laika,
    issues: Vec<Rejected>,
    cx: &mut gpui_pre::Context<crate::app::Laika>,
) {
    if issues.is_empty() {
        return;
    }
    let summary = if issues.len() == 1 {
        "Rejected one settings value".into()
    } else {
        format!("Rejected {} settings values", issues.len())
    };
    let failures = issues
        .into_iter()
        .map(|issue| {
            crate::activity::Failure::new(
                None,
                format!("{} ({})", issue.label, issue.id),
                issue.reason,
            )
        })
        .collect();
    let activity = app.start_activity("Settings validation", crate::activity::Meter::ReadOnly, cx);
    app.finish_activity(activity, summary, failures, None, cx);
}

impl crate::app::Laika {
    pub(crate) fn change_preferences(
        &mut self,
        cx: &mut gpui_pre::Context<Self>,
        edit: impl FnOnce(&mut Prefs),
    ) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let appearance = self.prefs.interface();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let develop_view = crate::develop_defaults::Viewing::new(&self.prefs);
        #[cfg(not(target_family = "wasm"))]
        if self.prefs_enabled {
            #[cfg(test)]
            let path = self.test_preferences_path.clone().unwrap_or_else(crate::prefs::default_path);
            #[cfg(not(test))]
            let path = crate::prefs::default_path();
            return match Prefs::modify(&path, edit) {
                Ok((prefs, rejected)) => {
                    self.prefs = prefs;
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    if appearance != self.prefs.interface() {
                        self.refresh_appearance(cx);
                    }
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    {
                        crate::storage::configure(&self.prefs);
                        self.check_video_tools(false, cx);
                        self.apply_network_preferences(cx);
                        self.refresh_shortcuts(cx);
                        self.refresh_develop_view(Some(develop_view), cx);
                    }
                    self.refresh_language(cx);
                    self.catalog_preferences_changed(cx);
                    report_rejected(self, rejected, cx);
                    cx.notify();
                    true
                }
                Err(error) => {
                    let (_, rejected) = Prefs::load_for_app(&path);
                    report_rejected(self, rejected, cx);
                    self.show_notice(format!("Couldn't save preferences: {error}"), cx);
                    false
                }
            };
        }
        let mut prefs = self.prefs.clone();
        edit(&mut prefs);
        for entry in REGISTRY
            .iter()
            .filter(|entry| prefs.edited.contains(entry.id))
        {
            let mut checked = Prefs::default();
            if !(entry.decode)(&mut checked, &(entry.read)(&prefs)) {
                self.show_notice(
                    format!("{} expects {}.", entry.label, entry.kind.expected()),
                    cx,
                );
                return false;
            }
        }
        prefs.edited.clear();
        self.prefs = prefs;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if appearance != self.prefs.interface() {
            self.refresh_appearance(cx);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            crate::storage::configure(&self.prefs);
            self.check_video_tools(false, cx);
            self.apply_network_preferences(cx);
            self.refresh_shortcuts(cx);
            self.refresh_develop_view(Some(develop_view), cx);
        }
        self.refresh_language(cx);
        self.catalog_preferences_changed(cx);
        cx.notify();
        true
    }
}
