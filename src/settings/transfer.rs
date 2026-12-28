//! Versioned, selective Settings archives. An import is planned before any store is changed.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use gpui_pre::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{reset::Change, *};
use crate::{
    album::output,
    app::Laika,
    export::{self, ExportSettings, Watermark},
    presets::{DevelopPreset, PresetStore},
};

const ENTRY: &str = "settings.json";
const LIMIT: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_ARCHIVE_BYTES: u64 = LIMIT + 65_536;
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    App,
    Shortcuts,
    Export,
    Develop,
    Metadata,
    Keywords,
    Editors,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::App,
        Self::Shortcuts,
        Self::Export,
        Self::Develop,
        Self::Metadata,
        Self::Keywords,
        Self::Editors,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::App => "App settings",
            Self::Shortcuts => "Shortcuts",
            Self::Export => "Export presets",
            Self::Develop => "Develop presets and profiles",
            Self::Metadata => "Metadata presets",
            Self::Keywords => "Keyword sets",
            Self::Editors => "External editor presets",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Shortcuts => "shortcuts",
            Self::Export => "export",
            Self::Develop => "develop",
            Self::Metadata => "metadata",
            Self::Keywords => "keywords",
            Self::Editors => "editors",
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Archive {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    local: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortcuts: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    export: Option<Vec<ExportRecord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    develop: Option<Develop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keywords: Option<BTreeMap<String, Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    editors: Option<BTreeMap<String, Value>>,
}

#[derive(Serialize, Deserialize)]
struct Develop {
    presets: Vec<Value>,
    folders: Vec<String>,
    favourites: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    creative_profiles: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    favourite_profiles: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ExportRecord {
    #[serde(default)]
    album: bool,
    name: String,
    settings: Value,
}

impl ExportRecord {
    fn from_disk(raw: &Value) -> Option<Self> {
        let album = match raw.get("kind").and_then(Value::as_str) {
            Some("album") => true,
            None => false,
            _ => return None,
        };
        let name = raw["name"].as_str()?.to_owned();
        let raw = raw["settings"].as_object()?;
        let raw = Value::Object(raw.clone());
        let settings = if album {
            output::Settings::from_json(&raw).to_json()
        } else {
            ExportSettings::from_json(&raw).to_json()
        };
        Some(Self {
            album,
            name,
            settings,
        })
    }

    fn to_disk(&self) -> Value {
        if self.album {
            json!({ "kind": "album", "name": self.name, "settings": self.settings })
        } else {
            json!({ "name": self.name, "settings": self.settings })
        }
    }

    fn key(&self) -> (bool, &str) {
        (self.album, &self.name)
    }
}

// An allowlist is intentional. New registry entries, credentials and connection parameters
// do not silently become transferable when their feature is added.
const APP: &[&Definition] = &[
    ACTIONS.definition,
    LAUNCH_CATALOG.definition,
    BACKUP_SCHEDULE.definition,
    BACKUP_FOLDER.definition,
    BACKUPS_TO_KEEP.definition,
    BACKUP_RETENTION.definition,
    BACKUP_KEEP_DAYS.definition,
    AUTO_WRITE_XMP.definition,
    XMP_DEVELOP.definition,
    XMP_RATINGS.definition,
    XMP_KEYWORDS.definition,
    XMP_LOCATION.definition,
    XMP_JPEG.definition,
    XMP_TIFF.definition,
    XMP_PNG.definition,
    XMP_DNG.definition,
    XMP_EMBED_CAPTURE.definition,
    XMP_READ_AUTO.definition,
    XMP_KEYWORD_STYLE.definition,
    XMP_PARENT_KEYWORDS.definition,
    XMP_SYNONYMS.definition,
    IMPORT_CREATOR.definition,
    IMPORT_COPYRIGHT.definition,
    EXPORT_STRIP_LOCATION.definition,

    APPEARANCE.definition,
    UI_SCALE.definition,
    TEXT_SCALE.definition,
    DENSITY.definition,
    ACCENT.definition,
    REDUCE_MOTION.definition,
    INCREASE_CONTRAST.definition,
    LOUPE_SURROUND.definition,
    DEVELOP_SURROUND.definition,
    PROOF_SURROUND.definition,
    GRID_CELLS.definition,
    GRID_NAME.definition,
    GRID_RATING.definition,
    GRID_LABEL.definition,
    GRID_FLAG.definition,
    GRID_DIMENSIONS.definition,
    GRID_STACK.definition,
    GRID_EDITED.definition,
    GRID_KEYWORDS.definition,
    GRID_STATUS.definition,
    GRID_TINT.definition,
    FILMSTRIP_RATING.definition,
    FILMSTRIP_BADGES.definition,
    FILMSTRIP_STACK.definition,
    INFO_ONE.definition,
    INFO_TWO.definition,
    THUMBNAIL_CACHE_MB.definition,
    MAP_ARCHIVE.definition,
    MAP_CACHE_MB.definition,
    ACCEPT_PLACE_NAMES.definition,
    MEMORY_THUMBNAILS.definition,
    STACK_RAW_JPEG.definition,
    IMPORT_DESTINATION.definition,
    IMPORT_NAMING.definition,
    IMPORT_SKIP_DUPLICATES.definition,
    IMPORT_MODE.definition,
    IMPORT_DATE_PATTERN.definition,
    IMPORT_DEVELOP_PRESET.definition,
    IMPORT_METADATA_PRESET.definition,
    IMPORT_KEYWORDS.definition,
    IMPORT_SMART_PREVIEWS.definition,
    IMPORT_PAIR.definition,
    IMPORT_JPEG_ON_TOP.definition,
    IMPORT_PATTERNS.definition,
    IMPORT_MINIMUM_KB.definition,
    IMPORT_HIDE_FOLDERS.definition,
    IMPORT_INCLUDE_VIDEO.definition,
    IMPORT_OPEN_CARD.definition,
    IMPORT_EJECT.definition,
    IMPORT_SECOND_COPY.definition,
    IMPORT_SECOND_FOLDER.definition,
    IMPORT_VERIFY.definition,

    AUTO_ADVANCE.definition,
    REPEAT_RATING_CLEARS.definition,
    RETURN_OPENS.definition,
    DOUBLE_CLICK_OPENS.definition,
    LOUPE_BATCH.definition,
    DEFAULT_SORT.definition,
    DEFAULT_COLUMNS.definition,
    DEFAULT_LIBRARY_VIEW.definition,
    COLLAPSE_IMPORT_STACKS.definition,
    RATE_FLAG_STACK.definition,
    TIMELINE_DAY_BOUNDARY.definition,
    DELETE_CONFIRMATION.definition,
    DELETE_THRESHOLD.definition,
    LABEL_NAMES.definition,
    DEVELOP_DEFAULTS.definition,
    AUTO_TONE_IMPORT.definition,
    MATCH_IMPORT_LENS.definition,
    SLIDER_WHEEL.definition,
    SLIDER_FINE.definition,
    SLIDER_DOUBLE_RESET.definition,
    CLICK_ZOOM.definition,
    SPACE_ZOOM.definition,
    SHADOW_CLIP_COLOR.definition,
    GAMUT_WARNING_COLOR.definition,
    PROOF_DEFAULT_INTENT.definition,
    PROOF_DEFAULT_BPC.definition,
    EXPORT_COLOR_SPACE.definition,
    EDITOR_COLOR_SPACE.definition,
    HIGHLIGHT_CLIP_COLOR.definition,
    AID_PEAKING_COLOR.definition,
    AID_PEAKING_THRESHOLD.definition,
    AID_ZEBRA_LEVEL.definition,
    AID_SCOPE.definition,
    MASK_COLOR.definition,
    MASK_OPACITY.definition,
    CROP_GUIDE.definition,
    COMPARISON_MODE.definition,
    HISTORY_LIMIT.definition,
    UPDATE_AUTOMATIC.definition,
    UPDATE_CHANNEL.definition,
];
const EDITOR_PREFS: &[&Definition] = &[
    EDITOR.definition,
    EDITORS.definition,
    EDIT_OPTIONS.definition,
    EDITOR_PRESETS.definition,
];
const LOCAL: &[&Definition] = &[
    DISPLAY.definition,
    DISPLAY_OVERRIDES.definition,
    PROOF_DEFAULT_PROFILE.definition,
    GPU.definition,
    MAP_TILE_URL.definition,
    MAP_ATTRIBUTION.definition,
    MAP_ONLINE.definition,
    MAP_CONSENTED_SOURCE.definition,
];

fn prefs_values(prefs: &Prefs, defs: &[&Definition]) -> BTreeMap<String, Value> {
    defs.iter()
        .filter(|def| def.available())
        .map(|def| (def.id.into(), (def.read)(prefs)))
        .collect()
}

impl Archive {
    pub(crate) fn capture(app: &Laika, groups: &[Group]) -> Result<Self, String> {
        let prefs = transfer_prefs(app);
        Self::capture_from(&prefs, &app.presets, app.db.is_some().then_some(app.catalog.keyword_book.sets()), groups)
    }

    pub(crate) fn capture_from(
        prefs: &Prefs,
        develop: &PresetStore,
        keywords: Option<&BTreeMap<String, Vec<String>>>,
        groups: &[Group],
    ) -> Result<Self, String> {
        let export = if groups.contains(&Group::Export) {
            Some(export_records(&export::presets_path())?)
        } else {
            None
        };
        Ok(Self::from_stores(prefs, develop, keywords, export, groups))
    }

    fn from_stores(
        prefs: &Prefs,
        develop: &PresetStore,
        keywords: Option<&BTreeMap<String, Vec<String>>>,
        export: Option<Vec<ExportRecord>>,
        groups: &[Group],
    ) -> Self {
        let includes = |group| groups.contains(&group);
        Self {
            version: VERSION,
            app: includes(Group::App).then(|| prefs_values(prefs, APP)),
            local: if includes(Group::App) {
                LOCAL
                    .iter()
                    .filter(|def| def.changed(prefs))
                    .map(|def| def.id.to_string())
                    .collect()
            } else {
                Vec::new()
            },
            shortcuts: includes(Group::Shortcuts).then(|| json!({ "sets": prefs.get(&SHORTCUTS) })),
            export,
            develop: includes(Group::Develop).then(|| Develop {
                presets: develop.user.iter().map(DevelopPreset::to_json).collect(),
                folders: develop.folders.clone(),
                favourites: develop.favourites.clone(),
                creative_profiles: develop.creative_profiles.iter().map(crate::imaging::profile::CreativeProfile::to_json).collect(),
                favourite_profiles: develop.favourite_profiles.clone(),
            }),
            metadata: includes(Group::Metadata).then(|| {
                crate::photo_metadata::presets_to_json(prefs.get(&METADATA_PRESETS))
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            }),
            keywords: keywords.cloned().filter(|_| includes(Group::Keywords)),
            editors: includes(Group::Editors).then(|| prefs_values(prefs, EDITOR_PREFS)),
        }
    }

    pub(crate) fn write(&self, target: &Path) -> Result<(), String> {
        let result = (|| -> Result<_, Box<dyn std::error::Error>> {
            let bytes = serde_json::to_vec(self)?;
            if bytes.len() as u64 > LIMIT {
                return Err("Settings exceed the archive size limit.".into());
            }
            let dir = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            let mut zip = zip::ZipWriter::new(file.as_file_mut());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .unix_permissions(0o600);
            zip.start_file(ENTRY, options)?;
            zip.write_all(&bytes)?;
            zip.finish()?;
            file.as_file().sync_all()?;
            file.persist_noclobber(target)
                .map_err(|error| error.error)?;
            Ok(())
        })();
        result.map_err(|e| e.to_string())
    }

    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let result = (|| -> Result<_, Box<dyn std::error::Error>> {
            let file = File::open(path)?;
            if file.metadata()?.len() > MAX_ARCHIVE_BYTES {
                return Err("The settings archive exceeds the size limit.".into());
            }
            let mut archive = zip::ZipArchive::new(file)?;
            if archive.len() != 1 {
                return Err("A settings archive must contain one settings document.".into());
            }
            let entry = archive.by_name(ENTRY)?;
            if entry.size() > LIMIT {
                return Err("The settings document exceeds the size limit.".into());
            }
            let mut data = Vec::new();
            entry.take(LIMIT + 1).read_to_end(&mut data)?;
            if data.len() as u64 > LIMIT {
                return Err("The settings document exceeds the size limit.".into());
            }
            let manifest: Value = serde_json::from_slice(&data)?;
            if manifest["version"].as_u64() != Some(u64::from(VERSION)) {
                return Err("This version of Laika does not support the archive’s format.".into());
            }
            Ok(serde_json::from_value(manifest)?)
        })();
        result.map_err(|e| e.to_string())
    }

    pub(crate) fn shortcut_set(maps: &crate::shortcuts::Keymaps) -> Self {
        Self { version: VERSION, shortcuts: Some(json!({ "sets": maps.active_only() })), ..Self::default() }
    }

    pub(crate) fn only_shortcuts(self) -> Result<Self, String> {
        if self.shortcuts.is_none() {
            return Err("This archive does not contain a shortcut set.".into());
        }
        Ok(Self { version: VERSION, shortcuts: self.shortcuts, ..Self::default() })
    }

    pub(crate) fn has_keywords(&self) -> bool {
        self.keywords.as_ref().is_some_and(|sets| !sets.is_empty())
    }

    pub(crate) fn plan(&self, app: &Laika) -> Result<Plan, String> {
        let prefs = transfer_prefs(app);
        let records = if self.export.is_some() {
            export_records(&export::presets_path())?
        } else {
            Vec::new()
        };
        Ok(self.plan_stores(
            &prefs,
            &app.presets,
            &records,
            app.db.is_some().then_some(app.catalog.keyword_book.sets()),
            app.generation,
        ))
    }

    fn plan_stores(
        &self,
        prefs: &Prefs,
        develop: &PresetStore,
        export: &[ExportRecord],
        keywords: Option<&BTreeMap<String, Vec<String>>>,
        generation: u64,
    ) -> Plan {
        let mut plan = Plan::default();
        for def in LOCAL {
            if self.local.iter().any(|id| id == def.id)
                || self
                    .app
                    .as_ref()
                    .is_some_and(|values| values.contains_key(def.id))
            {
                plan.skip(
                    Group::App,
                    def.label,
                    "This setting stays on the originating machine.",
                );
            }
        }
        if let Some(app) = &self.app {
            plan.preferences(Group::App, APP, prefs, app);
        }
        if let Some(editors) = &self.editors {
            plan.preferences(Group::Editors, EDITOR_PREFS, prefs, editors);
        }
        if let Some(shortcuts) = &self.shortcuts {
            plan.shortcuts(prefs, shortcuts);
        }
        if let Some(metadata) = &self.metadata {
            plan.metadata(prefs, metadata);
        }
        if let Some(presets) = &self.export {
            plan.exports(export, presets);
        }
        if let Some(presets) = &self.develop {
            plan.develop(develop, presets);
        }
        if let Some(sets) = &self.keywords {
            plan.keywords(keywords, sets, generation);
        }
        plan
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub group: Group,
    pub label: String,
    pub detail: String,
    pub skipped: bool,
}

struct ChangeSet<T> {
    before: T,
    after: T,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub rows: Vec<Row>,
    preferences: Vec<Change>,
    develop: Option<ChangeSet<PresetStore>>,
    export: Vec<(Option<ExportRecord>, ExportRecord)>,
    keywords: Option<(u64, ChangeSet<BTreeMap<String, Vec<String>>>)>,
}

fn usable_file(path: &Path) -> bool {
    path.is_absolute() && path.is_file()
}

fn usable_editor(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    if !path.is_absolute() {
        return false;
    }
    if cfg!(target_os = "macos")
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return path.is_dir();
    }
    path.metadata()
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

fn transfer_prefs(app: &Laika) -> Prefs {
    if app.prefs_enabled {
        Prefs::load(&crate::prefs::default_path())
    } else {
        app.prefs.clone()
    }
}

fn export_document(path: &Path) -> Result<Value, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let document: Value = serde_json::from_slice(&bytes)
                .map_err(|e| format!("Couldn’t read export presets. {e}"))?;
            if !document.is_object()
                || document
                    .get("presets")
                    .is_some_and(|records| !records.is_array())
            {
                return Err("The local export presets file has an invalid format.".into());
            }
            Ok(document)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("Couldn’t read export presets. {e}")),
    }
}

fn export_records(path: &Path) -> Result<Vec<ExportRecord>, String> {
    Ok(export_document(path)?["presets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(ExportRecord::from_disk)
        .collect())
}

impl Plan {
    pub fn has_changes(&self) -> bool {
        !self.preferences.is_empty()
            || !self.export.is_empty()
            || self.develop.is_some()
            || self.keywords.is_some()
    }

    pub fn skipped_count(&self) -> usize {
        self.rows.iter().filter(|row| row.skipped).count()
    }

    fn row(&mut self, group: Group, label: impl Into<String>, detail: impl Into<String>) {
        self.rows.push(Row {
            group,
            label: label.into(),
            detail: detail.into(),
            skipped: false,
        });
    }

    fn skip(&mut self, group: Group, label: impl Into<String>, detail: impl Into<String>) {
        self.rows.push(Row {
            group,
            label: label.into(),
            detail: detail.into(),
            skipped: true,
        });
    }

    fn preferences(
        &mut self,
        group: Group,
        defs: &[&'static Definition],
        prefs: &Prefs,
        values: &BTreeMap<String, Value>,
    ) {
        let mut incoming = Prefs::default();
        for def in defs {
            let Some(raw) = values.get(def.id) else {
                continue;
            };
            if !def.available() || !(def.decode)(&mut incoming, raw) {
                self.skip(group, def.label, "This value is unsupported.");
                continue;
            }
            if def.id == EDITORS.definition.id {
                let mut editors = prefs.get(&EDITORS).clone();
                for path in incoming.get(&EDITORS) {
                    if !usable_editor(path) {
                        self.skip(
                            group,
                            "External editor",
                            format!("Unavailable here · {}", path.display()),
                        );
                    } else if !editors.contains(path) {
                        editors.push(path.clone());
                    }
                }
                incoming.set(&EDITORS, editors);
            }
            if def.id == ACTIONS.definition.id {
                let mut actions = prefs.get(&ACTIONS).clone();
                actions.merge(incoming.get(&ACTIONS));
                incoming.set(&ACTIONS, actions);
            }
            let missing = match def.id {
                id if id == LAUNCH_CATALOG.definition.id => match incoming.get(&LAUNCH_CATALOG) {
                    LaunchCatalog::Specific(path)
                        if !usable_file(path)
                            || crate::db::Db::check_catalog_name(path).is_err() =>
                    {
                        Some(path)
                    }
                    _ => None,
                },
                id if id == BACKUP_FOLDER.definition.id => incoming
                    .get(&BACKUP_FOLDER)
                    .as_ref()
                    .filter(|p| !p.is_absolute() || !p.is_dir()),
                id if id == IMPORT_DESTINATION.definition.id => incoming
                    .get(&IMPORT_DESTINATION)
                    .as_ref()
                    .filter(|p| !p.is_absolute() || !p.is_dir()),
                id if id == IMPORT_SECOND_FOLDER.definition.id => incoming
                    .get(&IMPORT_SECOND_FOLDER).as_ref().filter(|p| !p.is_absolute() || !p.is_dir()),
                id if id == MAP_ARCHIVE.definition.id => incoming
                    .get(&MAP_ARCHIVE)
                    .as_ref()
                    .filter(|p| !usable_file(p)),
                id if id == EDITOR.definition.id => {
                    incoming.get(&EDITOR).as_ref().filter(|p| !usable_editor(p))
                }
                _ => None,
            };
            if let Some(path) = missing {
                self.skip(
                    group,
                    def.label,
                    format!("Unavailable here · {}", path.display()),
                );
                continue;
            }
            let before = (def.read)(prefs);
            let after = (def.read)(&incoming);
            if before != after {
                let change = Change {
                    definition: def,
                    before,
                    after,
                };
                self.row(group, def.label, change.values_description());
                self.preferences.push(change);
            }
        }
    }

    fn shortcuts(&mut self, prefs: &Prefs, value: &Value) {
        let incoming = if value == &crate::shortcuts::legacy_portable_set() {
            Some(crate::shortcuts::Keymaps::default())
        } else {
            value.get("sets").and_then(crate::shortcuts::Keymaps::checked)
        };
        let Some(incoming) = incoming else {
            self.skip(Group::Shortcuts, "Shortcut sets", "Invalid bindings or a shortcut conflict in the archive.");
            return;
        };
        let current = prefs.get(&SHORTCUTS);
        let mut merged = current.clone();
        let added = match merged.merge(&incoming) {
            Ok(added) => added,
            Err(error) => {
                self.skip(Group::Shortcuts, "Shortcut sets", error);
                return;
            }
        };
        for (name, destination) in added {
            self.row(Group::Shortcuts, name, format!("Add shortcut set · {destination}"));
        }
        if merged.active() != current.active() {
            self.row(Group::Shortcuts, "Active shortcut set", format!("{} → {}", current.active(), merged.active()));
        }
        if &merged == current {
            self.row(Group::Shortcuts, merged.active(), "These bindings are already available.");
        } else {
            self.preferences.push(Change {
                definition: SHORTCUTS.definition,
                before: json!(current),
                after: json!(merged),
            });
        }
    }

    fn metadata(&mut self, prefs: &Prefs, incoming: &BTreeMap<String, Value>) {
        let mut merged = prefs.get(&METADATA_PRESETS).clone();
        for (name, value) in incoming {
            if !valid_name(name) || !value.is_object() {
                self.skip(Group::Metadata, name, "Invalid preset.");
                continue;
            }
            let data = crate::photo_metadata::Values::from_json(value);
            if data.is_empty() || data.to_json() != *value {
                self.skip(
                    Group::Metadata,
                    name,
                    "Contains fields unsupported by this version.",
                );
                continue;
            }
            if merged.get(name) != Some(&data) {
                let replaced = merged.insert(name.clone(), data).is_some();
                self.row(Group::Metadata, name, preset_action(replaced));
            }
        }
        if &merged != prefs.get(&METADATA_PRESETS) {
            self.preferences.push(Change {
                definition: METADATA_PRESETS.definition,
                before: crate::photo_metadata::presets_to_json(prefs.get(&METADATA_PRESETS)),
                after: crate::photo_metadata::presets_to_json(&merged),
            });
        }
    }

    fn keywords(
        &mut self,
        current: Option<&BTreeMap<String, Vec<String>>>,
        incoming: &BTreeMap<String, Vec<String>>,
        generation: u64,
    ) {
        let Some(current) = current else {
            for name in incoming.keys() {
                self.skip(
                    Group::Keywords,
                    name,
                    "Open the destination catalog to import keyword sets.",
                );
            }
            return;
        };
        let mut merged = current.clone();
        for (name, words) in incoming {
            if !valid_name(name) || crate::keywords::unique(words.clone()) != *words {
                self.skip(Group::Keywords, name, "Invalid keyword set.");
                continue;
            }
            if merged.get(name) != Some(words) {
                let replaced = merged.insert(name.clone(), words.clone()).is_some();
                self.row(
                    Group::Keywords,
                    name,
                    format!("{} · {}", preset_action(replaced), words.join(", ")),
                );
            }
        }
        if &merged != current {
            self.keywords = Some((
                generation,
                ChangeSet {
                    before: current.clone(),
                    after: merged,
                },
            ));
        }
    }

    fn develop(&mut self, current: &PresetStore, incoming: &Develop) {
        use crate::imaging::profile::{self, CreativeProfile};

        let mut merged = current.clone();
        for raw in &incoming.creative_profiles {
            let label = raw["name"].as_str().unwrap_or("Creative LUT");
            let Some(profile) = CreativeProfile::from_json(raw).filter(|profile| profile.to_json() == *raw) else {
                self.skip(Group::Develop, label, "Invalid creative LUT.");
                continue;
            };
            if !merged.creative_profiles.contains(&profile) {
                self.row(Group::Develop, label, format!("Add creative LUT · {}", profile.space.label()));
                merged.creative_profiles.push(profile);
            }
        }
        for id in &incoming.favourite_profiles {
            let label = profile::find(id).map(|p| p.name).or_else(|| {
                merged.creative_profiles.iter().find(|p| p.key() == id).map(|p| p.name.as_str())
            });
            if let Some(label) = label && merged.favourite_profiles.insert(id.clone()) {
                self.row(Group::Develop, label, "Add profile to favourites.");
            }
        }
        let mut ids = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for raw in &incoming.presets {
            let label = raw["name"].as_str().unwrap_or("Develop preset");
            let Some(mut preset) = DevelopPreset::from_json(raw).filter(|p| {
                valid_name(&p.name)
                    && valid_name(&p.id)
                    && valid_name(&p.folder)
                    && p.values.iter().all(|(_, value)| value.is_finite())
            }) else {
                self.skip(Group::Develop, label, "Invalid preset.");
                continue;
            };
            if !seen.insert(preset.id.clone()) || preset.to_json() != *raw {
                self.skip(
                    Group::Develop,
                    label,
                    "Duplicate or unsupported preset data.",
                );
                continue;
            }
            let original = preset.id.clone();
            if let Some(existing) = merged.user.iter().find(|existing| {
                let mut comparable = preset.clone();
                comparable.id.clone_from(&existing.id);
                existing.to_json() == comparable.to_json()
            }) {
                ids.insert(original, existing.id.clone());
                continue;
            }
            if merged.get(&original).is_some() {
                preset.id.clear();
            }
            let name = preset.name.clone();
            let id = merged.add(preset);
            self.row(
                Group::Develop,
                name,
                if id == original {
                    "Add preset."
                } else {
                    "Add a separate preset because its original ID is already in use."
                },
            );
            ids.insert(original, id);
        }
        for folder in &incoming.folders {
            if valid_name(folder)
                && !merged.folders.contains(folder)
                && folder != crate::presets::USER_FOLDER
            {
                let previous = merged.folders.len();
                merged.add_folder(folder);
                if merged.folders.len() != previous {
                    self.row(Group::Develop, folder, "Add preset folder.");
                }
            }
        }
        let builtins = crate::presets::builtin_presets();
        for id in &incoming.favourites {
            let dest = ids
                .get(id)
                .or_else(|| builtins.iter().any(|p| p.id == *id).then_some(id));
            if let Some(dest) = dest
                && merged.favourites.insert(dest.clone())
                && let Some(preset) = merged.get(dest)
            {
                self.row(Group::Develop, preset.name, "Add to favourites.");
            }
        }
        if &merged != current {
            self.develop = Some(ChangeSet {
                before: current.clone(),
                after: merged,
            });
        }
    }

    fn exports(&mut self, current: &[ExportRecord], incoming: &[ExportRecord]) {
        let mut seen = BTreeSet::new();
        for preset in incoming {
            if !valid_name(&preset.name) || !preset.settings.is_object() {
                self.skip(Group::Export, &preset.name, "Invalid preset.");
                continue;
            }
            let reserved = if preset.album {
                output::builtin_presets()
                    .iter()
                    .any(|built| built.name == preset.name)
            } else {
                export::builtin_presets()
                    .iter()
                    .any(|built| built.name == preset.name)
            };
            let mut next = preset.clone();
            if reserved {
                next.name.push_str(" (copy)");
            }
            if !seen.insert((next.album, next.name.clone())) {
                self.skip(
                    Group::Export,
                    &next.name,
                    "Duplicate preset name in the archive.",
                );
                continue;
            }
            let before = current.iter().find(|old| old.key() == next.key());
            if next.album {
                let mut settings = output::Settings::from_json(&next.settings);
                let base = before
                    .map(|old| output::Settings::from_json(&old.settings))
                    .unwrap_or_default();
                self.export_paths(&next.name, &mut settings.export, &base.export, true);
                next.settings = settings.to_json();
            } else {
                let mut settings = ExportSettings::from_json(&next.settings);
                let base = before
                    .map(|old| ExportSettings::from_json(&old.settings))
                    .unwrap_or_default();
                self.export_paths(&next.name, &mut settings, &base, false);
                next.settings = settings.to_json();
            }
            if before != Some(&next) {
                let label = if next.album {
                    format!("{} (album)", next.name)
                } else {
                    next.name.clone()
                };
                self.row(Group::Export, label, preset_action(before.is_some()));
                self.export.push((before.cloned(), next));
            }
        }
    }

    fn export_paths(
        &mut self,
        name: &str,
        next: &mut ExportSettings,
        base: &ExportSettings,
        album: bool,
    ) {
        if !album && (!next.folder.is_absolute() || !next.folder.is_dir()) {
            self.skip(
                Group::Export,
                name,
                format!("Export folder unavailable here · {}", next.folder.display()),
            );
            next.folder = base.folder.clone();
        }
        if let Watermark::Image(path) = &next.watermark
            && !usable_file(path)
        {
            self.skip(
                Group::Export,
                name,
                format!("Watermark image unavailable here · {}", path.display()),
            );
            next.watermark = base.watermark.clone();
        }
        if !album
            && let Some(path) = &next.open_app
            && !usable_editor(path)
        {
            self.skip(
                Group::Export,
                name,
                format!("Post-export app unavailable here · {}", path.display()),
            );
            next.open_app = base.open_app.clone();
            next.after = base.after;
        }
    }

    pub(crate) fn apply(self, app: &mut Laika, cx: &mut Context<Laika>) -> Result<usize, String> {
        let path = export::presets_path();
        let prefs = transfer_prefs(app);
        let verify = || -> Result<(), String> {
            if self
                .preferences
                .iter()
                .any(|change| (change.definition.read)(&prefs) != change.before)
                || self
                    .develop
                    .as_ref()
                    .is_some_and(|change| change.before != app.presets)
                || self.keywords.as_ref().is_some_and(|(generation, change)| {
                    *generation != app.generation
                        || app.db.is_none()
                        || &change.before != app.catalog.keyword_book.sets()
                })
            {
                return Err("The destination settings changed. Open the archive again to review the import.".into());
            }
            if !self.export.is_empty() {
                check_export_edits(&export_records(&path)?, &self.export)?;
            }
            Ok(())
        };
        verify()?;
        let skipped = self.skipped_count();

        let mut completed = Vec::new();
        let result = (|| {
            if !self.preferences.is_empty() {
                let old_view = crate::develop_defaults::Viewing::new(&app.prefs);
                if app.prefs_enabled {
                    app.prefs = Prefs::apply_confirmed(
                        &crate::prefs::default_path(),
                        &self.preferences,
                        false,
                    )
                    .map_err(|e| format!("Couldn’t save app preferences. {e}"))?;
                } else {
                    for change in &self.preferences {
                        change.apply(&mut app.prefs);
                    }
                    app.prefs.clear_edits();
                }
                app.apply_preference_changes(&self.preferences, old_view, cx);
                completed.push("preferences");
            }
            if let Some(change) = self.develop {
                change
                    .after
                    .save_confirmed(&crate::presets::presets_path(), &change.before)?;
                let profiles_changed = change.after.creative_profiles != change.before.creative_profiles;
                app.presets = change.after;
                if profiles_changed {
                    app.refresh_creative_profiles(cx);
                }
                app.refresh_preset_controls(cx);
                completed.push("develop presets");
            }
            if !self.export.is_empty() {
                save_exports(&path, &self.export)?;
                completed.push("export presets");
            }
            if let Some((_, change)) = self.keywords {
                let before = app.catalog_before();
                app.catalog.keyword_book.replace_sets(change.after);
                app.catalog.invalidate_queries();
                app.catalog_dirty = true;
                if let Err(error) = app.flush_blocking() {
                    app.catalog.keyword_book.replace_sets(change.before);
                    app.catalog_dirty = true;
                    app.sync_failure_alert(cx);
                    return Err(format!("Couldn’t save keyword sets. {error}"));
                }
                app.record_catalog(before, "import keyword sets");
                app.refresh_keyword_suggestions(cx);
                completed.push("keyword sets");
            }
            cx.notify();
            Ok(skipped)
        })();
        result.map_err(|error| {
            if completed.is_empty() {
                error
            } else {
                format!("Imported {}. {error}", completed.join(", "))
            }
        })
    }
}

fn preset_action(replaced: bool) -> &'static str {
    if replaced {
        "Replace existing preset."
    } else {
        "Add preset."
    }
}

fn check_export_edits(
    current: &[ExportRecord],
    changes: &[(Option<ExportRecord>, ExportRecord)],
) -> Result<(), String> {
    if changes.iter().any(|(before, after)| {
        current.iter().find(|preset| preset.key() == after.key()) != before.as_ref()
    }) {
        return Err("Export presets changed. Open the archive again to review the import.".into());
    }
    Ok(())
}

fn save_exports(
    path: &Path,
    changes: &[(Option<ExportRecord>, ExportRecord)],
) -> Result<(), String> {
    let _lock = crate::prefs::lock_json(path).map_err(|e| e.to_string())?;
    let mut document = export_document(path)?;
    let mut raw = document["presets"].as_array().cloned().unwrap_or_default();
    let current: Vec<_> = raw.iter().filter_map(ExportRecord::from_disk).collect();
    check_export_edits(&current, changes)?;
    for (_, after) in changes {
        let index = raw.iter().position(|value| {
            ExportRecord::from_disk(value).is_some_and(|p| p.key() == after.key())
        });
        if let Some(index) = index {
            raw[index] = after.to_disk();
        } else {
            raw.push(after.to_disk());
        }
    }
    document["presets"] = Value::Array(raw);
    crate::prefs::write_json(path, &document).map_err(|e| e.to_string())
}

pub(crate) fn archive_path(mut path: PathBuf) -> PathBuf {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("laikasettings"))
        && let Some(name) = path.file_name()
    {
        let mut full = name.to_os_string();
        full.push(".laikasettings");
        path.set_file_name(full);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        external,
        imaging::Param,
        photo_metadata::{Field, Values},
    };

    fn fixture() -> Archive {
        let mut prefs = Prefs::default();
        prefs.set(&UI_SCALE, 117.0);
        prefs.set(&GPU, false);
        prefs.set(
            &DISPLAY,
            DisplayPreference::Profile("/Volumes/Test/Laptop.icc".into()),
        );
        prefs.set(
            &MAP_TILE_URL,
            Some("https://tiles.example/{z}/{x}/{y}.png?token=PRIVATE_FIXTURE".into()),
        );
        prefs.set(
            &MAP_CONSENTED_SOURCE,
            Some("https://tiles.example/{z}/{x}/{y}.png?token=PRIVATE_FIXTURE".into()),
        );
        prefs.set(
            &CATALOG,
            Some("/Volumes/Test/PRIVATE_SESSION.sqlite".into()),
        );
        prefs.set(&BACKUP_FOLDER, Some("/Volumes/Test/Backups".into()));
        prefs.set(
            &EDITOR,
            Some("/Applications/Missing-Laika-Test-Editor.app".into()),
        );
        prefs.set(
            &EDIT_OPTIONS,
            Some(external::Options {
                what: external::What::Copy,
                ..Default::default()
            }),
        );
        let mut rights = Values::default();
        rights.insert(Field::Copyright, "Studio copyright".into());
        prefs
            .edit(&METADATA_PRESETS)
            .insert("Studio rights".into(), rights);
        let mut develop = PresetStore::default();
        develop.add(DevelopPreset {
            id: "user-1".into(),
            name: "Soft highlights".into(),
            folder: "Studio".into(),
            builtin: false,
            values: vec![(Param::Exposure, 0.35)],
            white_balance: None,
            bw: None,
            point_colours: None,
            curve: None,
            lens: None,
            profile: None,
            vignette_style: None,
            adaptive_masks: Vec::new(),
        });
        develop.favourites.insert("user-1".into());
        let recipe = ExportSettings {
            quality: 73,
            folder: "/Volumes/Test/Exports".into(),
            watermark: Watermark::Image("/Volumes/Test/Watermark.png".into()),
            ..Default::default()
        };
        let exports = vec![
            ExportRecord {
                album: false,
                name: "Studio JPEG".into(),
                settings: recipe.to_json(),
            },
            ExportRecord {
                album: true,
                name: "Studio Album".into(),
                settings: output::Settings::default().to_json(),
            },
        ];
        let keywords = BTreeMap::from([(
            "Locations".into(),
            vec!["Travel|Kyoto".into(), "Travel|Osaka".into()],
        )]);
        Archive::from_stores(
            &prefs,
            &develop,
            Some(&keywords),
            Some(exports),
            &Group::ALL,
        )
    }

    #[test]
    fn settings_transfer_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let local = archive_path(dir.path().join("Studio"));
        let source = fixture();
        source.write(&local).unwrap();
        assert!(
            source.write(&local).is_err(),
            "an existing archive is preserved"
        );
        let mut zip = zip::ZipArchive::new(File::open(&local).unwrap()).unwrap();
        assert_eq!(zip.len(), 1);
        let mut text = String::new();
        zip.by_name(ENTRY)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        for private in ["PRIVATE_FIXTURE", "PRIVATE_SESSION", "Laptop.icc"] {
            assert!(!text.contains(private), "archive leaked {private}");
        }
        if let Some(path) = std::env::var_os("LAIKA_TEST_EXPORT_SETTINGS") {
            source.write(Path::new(&path)).unwrap();
        }
        let import = std::env::var_os("LAIKA_TEST_IMPORT_SETTINGS")
            .map(PathBuf::from)
            .unwrap_or(local);
        let loaded = Archive::read(&import).unwrap();

        let mut destination = Prefs::default();
        destination.set(&BACKUP_FOLDER, Some(dir.path().to_owned()));
        destination.set(&DISPLAY, DisplayPreference::Srgb);
        let path = dir.path().join("preferences.json");
        Prefs::modify(&path, |prefs| {
            prefs.set(&BACKUP_FOLDER, Some(dir.path().to_owned()));
            prefs.set(&DISPLAY, DisplayPreference::Srgb);
        })
        .unwrap();

        let mut local_develop = PresetStore::default();
        local_develop.add(DevelopPreset {
            id: "user-1".into(),
            name: "Local favourite".into(),
            folder: "Local".into(),
            builtin: false,
            values: vec![(Param::Exposure, 1.0)],
            white_balance: None,
            bw: None,
            point_colours: None,
            curve: None,
            lens: None,
            profile: None,
            vignette_style: None,
            adaptive_masks: Vec::new(),
        });
        let local_keywords = BTreeMap::from([("Locals".into(), vec!["Home".into()])]);
        let mut local_export = ExportSettings::default();
        local_export.folder = dir.path().to_owned();
        let existing = ExportRecord {
            name: "Studio JPEG".into(),
            album: false,
            settings: local_export.to_json(),
        };
        let plan = loaded.plan_stores(
            &destination,
            &local_develop,
            std::slice::from_ref(&existing),
            Some(&local_keywords),
            7,
        );
        assert!(
            plan.rows
                .iter()
                .any(|row| row.group == Group::Shortcuts && !row.skipped)
        );
        for label in [
            "Backup folder",
            "Display profile",
            "GPU acceleration",
            "Map tile source",
            "Default external editor",
        ] {
            assert!(
                plan.rows
                    .iter()
                    .any(|row| row.label == label && row.skipped),
                "{label}"
            );
        }
        let moved = Prefs::apply_confirmed(&path, &plan.preferences, false).unwrap();
        assert_eq!(moved.value(&UI_SCALE), 117.0);
        assert_eq!(moved.get(&BACKUP_FOLDER).as_deref(), Some(dir.path()));
        assert_eq!(moved.get(&DISPLAY), &DisplayPreference::Srgb);
        assert_eq!(
            moved.value(&EDIT_OPTIONS).unwrap().what,
            external::What::Copy
        );
        assert_eq!(
            moved.get(&METADATA_PRESETS)["Studio rights"].get(Field::Copyright),
            Some("Studio copyright")
        );

        let develop = plan.develop.unwrap().after;
        assert_eq!(develop.get("user-1").unwrap().name, "Local favourite");
        let received = develop
            .user
            .iter()
            .find(|preset| preset.name == "Soft highlights")
            .unwrap();
        assert_eq!(received.values, vec![(Param::Exposure, 0.35)]);
        assert!(develop.favourites.contains(&received.id));
        let develop_path = dir.path().join("develop-presets.json");
        local_develop.save(&develop_path).unwrap();
        let mut develop_document: Value =
            serde_json::from_slice(&std::fs::read(&develop_path).unwrap()).unwrap();
        develop_document["presets"][0]["future_adjustment"] = json!({"curve": 2});
        crate::prefs::write_json(&develop_path, &develop_document).unwrap();
        develop
            .save_confirmed(&develop_path, &local_develop)
            .unwrap();
        let develop_document: Value =
            serde_json::from_slice(&std::fs::read(&develop_path).unwrap()).unwrap();
        assert_eq!(
            develop_document["presets"][0]["future_adjustment"]["curve"],
            2
        );
        assert_eq!(PresetStore::load(&develop_path), develop);

        let export_path = dir.path().join("export-presets.json");
        let previous =
            json!({"presets":[existing.to_disk()], "previous":{"quality":55}, "future":true});
        crate::prefs::write_json(&export_path, &previous).unwrap();
        save_exports(&export_path, &plan.export).unwrap();
        let recipes = export_records(&export_path).unwrap();
        let photo = ExportSettings::from_json(&recipes.iter().find(|p| !p.album).unwrap().settings);
        assert_eq!(
            (photo.quality, photo.folder, photo.watermark),
            (73, dir.path().to_owned(), Watermark::None)
        );
        assert!(recipes.iter().any(|p| p.album && p.name == "Studio Album"));
        let document = export_document(&export_path).unwrap();
        assert_eq!(document["previous"], previous["previous"]);
        assert_eq!(document["future"], true);

        let (generation, keywords) = plan.keywords.unwrap();
        assert_eq!(generation, 7);
        assert_eq!(
            keywords.after["Locations"],
            ["Travel|Kyoto", "Travel|Osaka"]
        );
        assert_eq!(keywords.after["Locals"], ["Home"]);
        assert!(
            !loaded
                .plan_stores(&moved, &develop, &recipes, Some(&keywords.after), 7)
                .has_changes()
        );
    }

    #[test]
    fn keyboard_shortcut_archive_imports_a_portable_user_set() {
        use crate::shortcuts::{Binding, Command, Keymaps, Platform};
        use gpui_pre::Keystroke;

        let dir = tempfile::tempdir().unwrap();
        let mut source = Keymaps::default();
        source.duplicate("Studio keys").unwrap();
        let chord = if Platform::CURRENT == Platform::Mac { "cmd-shift-f8" } else { "ctrl-shift-f8" };
        let recorded = Binding::record(&Keystroke::parse(chord).unwrap(), Platform::CURRENT).unwrap();
        source.assign(Command::TogglePick, vec![recorded.clone()], false).unwrap();
        source.duplicate("Leave behind").unwrap();
        assert!(source.select("Studio keys"));

        let path = dir.path().join("Studio Keys.laikasettings");
        let archive = Archive::shortcut_set(&source);
        archive.write(&path).unwrap();
        if let Some(path) = std::env::var_os("LAIKA_TEST_EXPORT_KEYMAP") {
            archive.write(Path::new(&path)).unwrap();
        }
        let path = std::env::var_os("LAIKA_TEST_IMPORT_KEYMAP").map_or(path, PathBuf::from);
        let archive = Archive::read(&path).unwrap().only_shortcuts().unwrap();
        let plan = archive.plan_stores(&Prefs::default(), &PresetStore::default(), &[], None, 0);
        assert_eq!(plan.preferences.len(), 1);
        assert!(plan.rows.iter().all(|row| row.group == Group::Shortcuts && !row.skipped));
        let imported = Prefs::apply_confirmed(&dir.path().join("preferences.json"), &plan.preferences, false).unwrap();
        let maps = imported.get(&SHORTCUTS);
        assert_eq!(maps.active(), "Studio keys");
        assert!(!maps.names().any(|name| name == "Leave behind"));
        assert_eq!(maps.bindings(Command::TogglePick), vec![recorded]);
        assert!(maps.bindings(Command::TogglePick)[0].matches(&Keystroke::parse(chord).unwrap(), Platform::CURRENT));
    }

    #[test]
    fn creative_lut_and_using_preset_move_with_settings() {
        use crate::imaging::profile::{self, CreativeProfile, LutSpace};
        use crate::imaging::{Param, Settings};
        use crate::sync_settings;

        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("source-presets.json");
        let to = folder.path().join("destination-presets.json");
        let archive_path = folder.path().join("looks.laikasettings");
        let source_text = format!("# /Users/studio/private/look.cube\n{}", crate::imaging::creative_lut::tests::ONE_D);
        let lut = CreativeProfile::from_cube(&source_text, "Warm", LutSpace::LinearSrgb).unwrap();
        let id = lut.id();
        let mut source = PresetStore::default();
        source.favourite_profiles.insert(id.into());
        source.creative_profiles.push(lut.clone());
        let mut settings = Settings::default().with(&[(Param::ProfileAmount, 66.0)]);
        settings.profile = id;
        source.add(DevelopPreset::capture("Warm at 66", "LUTs", &settings, None, &[sync_settings::Group::Profile]));
        source.save(&from).unwrap();
        let source = PresetStore::load(&from);
        let archive = Archive::from_stores(&Prefs::default(), &source, None, None, &[Group::Develop]);
        assert!(!serde_json::to_string(&archive).unwrap().contains("/Users/studio"));
        archive.write(&archive_path).unwrap();
        let incoming = Archive::read(&archive_path).unwrap();
        let plan = incoming.plan_stores(&Prefs::default(), &PresetStore::default(), &[], None, 0);
        assert!(plan.has_changes());
        assert_eq!(plan.skipped_count(), 0);
        let change = plan.develop.unwrap();
        change.after.save_confirmed(&to, &change.before).unwrap();
        let restored = PresetStore::load(&to);
        assert_eq!(restored.creative_profiles, vec![lut]);
        assert!(restored.favourite_profiles.contains(id));
        let rendered = restored.user[0].apply(&Settings::default(), None);
        assert_eq!((rendered.profile, rendered.get(Param::ProfileAmount)), (id, 66.0));
        let table = profile::table(id).expect("the moved LUT can render");
        assert!(table.apply([0.5; 3], 1.0) != [0.5; 3]);
        assert!(!incoming.plan_stores(&Prefs::default(), &restored, &[], None, 0).has_changes());
    }

    #[test]
    fn settings_transfer_optional_groups_and_invalid_archives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shortcuts.laikasettings");
        let archive = Archive::from_stores(
            &Prefs::default(),
            &PresetStore::default(),
            None,
            None,
            &[Group::Shortcuts],
        );
        archive.write(&path).unwrap();
        let preview = Archive::read(&path).unwrap().plan_stores(
            &Prefs::default(),
            &PresetStore::default(),
            &[],
            None,
            0,
        );
        assert_eq!(preview.rows.len(), 1);
        assert_eq!(preview.rows[0].group, Group::Shortcuts);
        assert!(!preview.has_changes());
        std::fs::write(&path, "not a settings archive").unwrap();
        assert!(Archive::read(&path).is_err());
        let incompatible = Archive {
            version: VERSION + 1,
            ..Default::default()
        };
        let path = dir.path().join("future.laikasettings");
        incompatible.write(&path).unwrap();
        assert!(
            Archive::read(&path)
                .err()
                .is_some_and(|error| error.contains("format"))
        );
    }
}
