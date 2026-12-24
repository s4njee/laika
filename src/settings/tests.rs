use std::{collections::HashSet, fs, path::Path};

use serde_json::{Map, Value, json};

use super::*;

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn write(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn sample(definition: &Definition) -> Value {
    let default = (definition.default_json)();
    match definition.kind {
        Kind::Switch => json!(!default.as_bool().unwrap_or(false)),
        Kind::Unsigned { min, max } => json!(if default == json!(min) { max } else { min }),
        Kind::Decimal { min, .. } => json!(min as f64 + 0.25),
        Kind::MonitorPreferences => json!({
            "display-uuid": { "profile": { "mode": "srgb" }, "hdr_preview": true }
        }),
        Kind::DevelopDefaults => {
            let mut value = crate::develop_defaults::DevelopDefaults::default().encode();
            value["global"]["profile"] = json!("neutral");
            value
        }
        Kind::InfoLines => json!(["lens", "metadata.copyright", "none"]),
        Kind::Choice(choices) => json!(choices.iter().find(|id| default != json!(id)).unwrap()),
        Kind::Path => json!("/examples/folder"),
        Kind::Paths => json!(["/examples/catalog.laika", "/examples/recent.laika"]),
        Kind::Text if definition.id == "develop.annotation_colour" => json!("#376BA4"),
        Kind::Text => json!("v9.0.0"),
        Kind::TileUrl => json!("https://maps.example/{z}/{x}/{y}.png"),
        Kind::Object { fields, .. } if fields.contains(&"notes") => {
            json!({"tag": "v9.0.0", "version": "9.0.0", "notes": "Release notes", "asset": null})
        }
        Kind::Object { fields, .. } if fields.contains(&"section") => {
            json!({"width": 925, "height": 680, "section": "performance"})
        }
        Kind::Object { choices, .. } if choices.contains(&"specific") => {
            json!({"mode": "specific", "path": "/examples/catalog.laika"})
        }
        Kind::Object { choices, .. } if choices.contains(&"profile") => {
            json!({"mode": "profile", "path": "/examples/Display.icc"})
        }
        Kind::Object { choices, .. } if choices.contains(&"custom") => {
            json!({"mode": "custom", "prefix": "Winter"})
        }
        Kind::Object { fields, .. } if fields.contains(&"folders") => json!({
            "paused": true,
            "folders": [{
                "path": "/examples/watch", "recursive": true, "develop": null, "metadata": null
            }]
        }),
        Kind::Object { fields, .. } if fields.contains(&"destinations") => json!({
            "destinations": [{
                "id": "3ed2ddfa-59a8-4875-9626-7ca0f1e75349", "name": "Delivery",
                "target": {"kind": "folder", "folder": "/examples/delivery"}, "approval": null
            }]
        }),
        Kind::Object { fields, .. } if fields.contains(&"follow") => json!({
            "folder": "/examples/session", "prefix": "Studio", "develop": null, "follow": true
        }),
        Kind::Object { .. } if definition.id == "library.actions" => json!({
            "entries": [{
                "id": "3ed2ddfa-59a8-4875-9626-7ca0f1e75349",
                "name": "Review",
                "steps": [{"command": "keyword", "keyword": "Review"}]
            }]
        }),
        Kind::Object { .. } if definition.id == "library.action_hooks" => json!({
            "after_import": "3ed2ddfa-59a8-4875-9626-7ca0f1e75349", "after_export": null
        }),
        Kind::Object { .. } if definition.id == "privacy.plugin_approvals" => json!({
            "entries": [{
                "manifest": {"api": 1, "id": "example.review", "name": "Review", "permission": {"kind": "catalog"}},
                "sha256": "a".repeat(64),
                "enabled": false
            }]
        }),
        Kind::Object { .. } if definition.id == "privacy.plugin_last_use" => {
            json!({"at": 123, "host": "example.org"})
        }
        Kind::Object { .. } => json!({"what": "copy", "sixteen_bit": false, "space": "p3"}),
        Kind::EditorPresets => json!([{
            "id": 1, "name": "Studio", "application": "/example/editor", "format": "tiff",
            "sixteen_bit": true, "space": "p3", "long_edge": 2048, "suffix": "-Studio",
            "stack": true, "shortcut": null
        }]),
        Kind::ShortcutSets => json!({"active": "My keys", "sets": {"My keys": {"base": "laika", "bindings": {"TogglePick": [{"macos": "alt-p", "linux": "alt-p"}]}}}}),
        Kind::LabelNames => json!(["Select", "Review", "Approved", "Delivered", "Archive"]),
        Kind::Presets => json!({"Rights": {"copyright": "Copyright Laika"}}),
    }
}

#[test]
fn settings_registry_round_trips_every_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    let defaults = Prefs::default();
    let mut ids = HashSet::new();
    let mut legacy = HashSet::new();
    let mut examples = Map::new();
    for definition in REGISTRY {
        assert!(ids.insert(definition.id), "duplicate id {}", definition.id);
        assert!(
            legacy.insert(definition.legacy),
            "duplicate path {}",
            definition.legacy
        );
        assert!(definition.id.contains('.'));
        assert!(
            !definition.label.is_empty()
                && !definition.help.is_empty()
                && !definition.keywords.is_empty()
        );
        assert!(!definition.platforms.is_empty());
        assert_ne!(definition.scope, Scope::Workspace);
        if definition.apply == Apply::Restart {
            assert!(matches!(
                definition.section,
                Section::General | Section::Performance | Section::Advanced | Section::Internal
            ));
        }
        assert_eq!((definition.default_json)(), (definition.read)(&defaults));
        if definition.experiment() {
            assert_eq!(definition.section, Section::Advanced);
            assert_eq!(definition.scope, Scope::App);
            assert_eq!(definition.kind, Kind::Switch);
            assert_eq!((definition.default_json)(), json!(false));
            assert!(!definition.help.contains('\n'));
        }
        let mut decoded = Prefs::default();
        let value = sample(definition);
        assert!(
            (definition.decode)(&mut decoded, &value),
            "sample for {}",
            definition.id
        );
        assert_eq!(
            (definition.read)(&decoded),
            value,
            "codec for {}",
            definition.id
        );
        if definition.optional {
            assert!((definition.decode)(&mut decoded, &Value::Null));
            assert_eq!((definition.read)(&decoded), Value::Null);
        }
        examples.insert(definition.id.into(), value);
    }
    write(&path, &json!({"version": 1, "settings": examples}));
    let (loaded, issues) = Prefs::load_for_app(&path);
    assert!(issues.is_empty());
    let (saved, issues) = Prefs::modify(&path, |prefs| {
        for def in REGISTRY {
            prefs.edited.insert(def.id);
        }
    })
    .unwrap();
    assert!(issues.is_empty());
    assert_eq!(loaded, saved);
    assert_eq!(read(&path)["settings"], json!(examples));
    assert_eq!(
        read(&dir.path().join("preferences.recovery.json"))["good"],
        json!(examples)
    );
}

#[test]
fn catalog_settings_override_and_reset_every_catalog_setting() {
    let mut defaults = Prefs::default();
    let mut values = Map::new();
    for def in REGISTRY.iter().filter(|def| def.scope == Scope::Catalog) {
        let override_value = if def.optional {
            assert!((def.decode)(&mut defaults, &sample(def)));
            Value::Null
        } else {
            sample(def)
        };
        values.insert(def.id.into(), override_value);
    }
    let initial = json!({
        "import.naming": {"mode": "original", "future": true},
        "future.setting": [1, 2],
    });
    let initial = CatalogSettings::from_meta(Some(initial.to_string()));
    let mut settings = initial
        .edited(&defaults, |prefs| {
            for def in REGISTRY.iter().filter(|def| def.scope == Scope::Catalog) {
                assert!((def.decode)(prefs, &values[def.id]), "sample for {}", def.id);
                prefs.edited.insert(def.id);
            }
        })
        .unwrap();
    assert!(
        settings
            .edited(&defaults, |prefs| prefs.set(&GPU, false))
            .is_err()
    );
    let effective = settings.resolve(&defaults);
    for def in REGISTRY.iter().filter(|def| def.scope == Scope::Catalog) {
        assert!(settings.uses_override(def));
        assert_eq!((def.read)(&effective), values[def.id]);
        settings.clear(def.id).unwrap();
        assert!(!settings.uses_override(def));
        assert_eq!(
            (def.read)(&settings.resolve(&defaults)),
            (def.read)(&defaults)
        );
    }
    assert_eq!(settings.to_meta().unwrap(), r#"{"future.setting":[1,2]}"#);
    let future = initial
        .edited(&defaults, |prefs| {
            prefs.set(&IMPORT_NAMING, Some(crate::ingest::Naming::DateAndOriginal))
        })
        .unwrap();
    let raw: Value = serde_json::from_str(&future.to_meta().unwrap()).unwrap();
    assert_eq!(raw["import.naming"]["future"], true);
}

#[test]
fn catalog_settings_migrate_legacy_values_once() {
    use crate::{catalog::Catalog, db::Db, save::BackupSchedule};

    let dir = tempfile::tempdir().unwrap();
    let (db, mut catalog) = Db::create(&dir.path().join("Older.sqlite"), "Older catalog").unwrap();
    db.set_meta("auto_write_xmp", "off").unwrap();
    db.set_meta("backup_schedule", "daily").unwrap();
    catalog.label_names[0] = "Client pick".into();
    let defaults = Prefs::default();
    assert!(CatalogSettings::initialize(
        &mut catalog,
        Some(&db),
        &defaults
    ));
    assert_eq!(
        catalog.settings.override_value(&AUTO_WRITE_XMP),
        Some(Some(false))
    );
    assert_eq!(
        catalog.settings.override_value(&BACKUP_SCHEDULE),
        Some(Some(BackupSchedule::Daily))
    );
    assert_eq!(
        catalog.settings.override_value(&LABEL_NAMES).unwrap()[0],
        "Client pick"
    );
    catalog
        .settings
        .clear(AUTO_WRITE_XMP.definition.id)
        .unwrap();
    assert!(!CatalogSettings::initialize(
        &mut catalog,
        Some(&db),
        &defaults
    ));
    assert!(!catalog.settings.contains(AUTO_WRITE_XMP.definition.id));

    let mut newer_defaults = defaults;
    newer_defaults.set(&AUTO_WRITE_XMP, Some(true));
    let mut next = Catalog::new("Legacy", Vec::new(), Vec::new(), 1);
    assert!(CatalogSettings::initialize(
        &mut next,
        Some(&db),
        &newer_defaults
    ));
    assert_eq!(
        next.settings.value(&newer_defaults, &AUTO_WRITE_XMP),
        Some(true)
    );
    assert!(!next.settings.contains(AUTO_WRITE_XMP.definition.id));
}

#[test]
fn settings_migrate_earlier_preferences_shapes() {
    let examples = [
        (None, None, false, false),
        (
            Some(json!({})),
            Some(json!({"automatic": true, "checked_at": 7})),
            true,
            false,
        ),
        (
            Some(
                json!({"catalog": "/examples/last.laika", "gpu": false, "display": {"mode": "srgb"}}),
            ),
            None,
            false,
            false,
        ),
        (
            Some(json!({
                "version": 0, "updates": {"automatic": false, "checked_at": 12, "future_field": "keep"},
                "import": {"destination": "/examples/originals", "naming": {"mode": "custom"}, "skip_duplicates": false, "future_option": true},
                "future_root": [1, 2],
            })),
            Some(json!({"automatic": true, "checked_at": 7})),
            false,
            true,
        ),
    ];
    for (legacy, update_file, automatic, full) in examples {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        if let Some(value) = &legacy {
            write(&path, value);
        }
        if let Some(value) = &update_file {
            write(&dir.path().join("update-preferences.json"), value);
        }
        let (prefs, issues) = Prefs::load_for_app(&path);
        assert!(issues.is_empty());
        assert_eq!(prefs.value(&UPDATE_AUTOMATIC), automatic);
        if legacy.is_some() {
            assert_eq!(read(&path)["version"], 1);
        }
        if full {
            assert_eq!(prefs.value(&UPDATE_CHECKED_AT), Some(12));
            assert_eq!(
                prefs.get(&IMPORT_NAMING),
                &Some(crate::ingest::Naming::Custom(String::new()))
            );
            assert_eq!(prefs.value(&IMPORT_SKIP_DUPLICATES), Some(false));
            let migrated = read(&path);
            assert_eq!(migrated["import"]["future_option"], true);
            assert_eq!(migrated["updates"]["future_field"], "keep");
            assert_eq!(migrated["future_root"], json!([1, 2]));
        }
        if automatic {
            assert_eq!(prefs.value(&UPDATE_CHECKED_AT), Some(7));
        }
    }
}

#[test]
fn settings_reject_bad_values_once_and_keep_last_good_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    Prefs::modify(&path, |prefs| prefs.set(&THUMBNAIL_CACHE_MB, 7168)).unwrap();
    let mut document = read(&path);
    document["settings"][THUMBNAIL_CACHE_MB.definition.id] = json!("wrong type");
    document["settings"][MAP_CACHE_MB.definition.id] = json!(u32::MAX);
    write(&path, &document);
    let (prefs, issues) = Prefs::load_for_app(&path);
    assert_eq!(prefs.value(&THUMBNAIL_CACHE_MB), 7168);
    assert_eq!(prefs.value(&MAP_CACHE_MB), MAP_CACHE_MB.default_value());
    assert_eq!(issues.len(), 2);
    let (prefs, issues) = Prefs::modify(&path, |prefs| prefs.set(&UI_SCALE, 120.0)).unwrap();
    assert!(issues.is_empty());
    assert_eq!(prefs.value(&THUMBNAIL_CACHE_MB), 7168);
    assert_eq!(
        read(&path)["settings"][THUMBNAIL_CACHE_MB.definition.id],
        "wrong type"
    );
    assert!(Prefs::modify(&path, |prefs| prefs.set(&UI_SCALE, 0.0)).is_err());
    assert_eq!(Prefs::load(&path).value(&UI_SCALE), 120.0);

    let mut document = read(&path);
    document["settings"][THUMBNAIL_CACHE_MB.definition.id] = json!(-1);
    write(&path, &document);
    assert_eq!(Prefs::load_for_app(&path).1.len(), 1);
    assert!(Prefs::load_for_app(&path).1.is_empty());

    fs::write(&path, b"{broken document").unwrap();
    let (prefs, issues) = Prefs::load_for_app(&path);
    assert_eq!(issues.len(), 1);
    assert_eq!(prefs.value(&THUMBNAIL_CACHE_MB), 7168);
    assert_eq!(prefs.value(&UI_SCALE), 120.0);
    assert!(Prefs::load_for_app(&path).1.is_empty());
    assert!(Prefs::modify(&path, |prefs| prefs.set(&UI_SCALE, 130.0)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{broken document");
}

#[test]
fn settings_keep_newer_versions_and_unknown_data_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    let original = json!({
        "version": 42,
        "extra": ["another build"],
        "settings": {
            "appearance.theme": "unknown-theme",
            "newer.favorite": {"photo": 23},
            "display.profile": {"mode": "srgb", "calibration": {"revision": 3}},
            "session.recent_catalogs": ["/a.laika"],
            "files.metadata_presets": {
                "Rights": { "copyright": "Copyright", "newer_field": {"revision": 2} },
                "Newer preset": { "newer_field": {"revision": 3} },
            },
        }
    });
    write(&path, &original);
    let (_, issues) = Prefs::load_for_app(&path);
    assert_eq!(issues.len(), 1);
    assert_eq!(read(&path), original);
    let (_, issues) = Prefs::modify(&path, |prefs| {
        prefs.set(&DISPLAY, DisplayPreference::System);
        prefs.set(&GPU, false);
        prefs
            .edit(&METADATA_PRESETS)
            .get_mut("Rights")
            .unwrap()
            .insert(
                crate::photo_metadata::Field::Copyright,
                "Updated copyright".into(),
            );
    })
    .unwrap();
    assert!(issues.is_empty());
    let mut expected = original;
    expected["settings"]["display.profile"]["mode"] = json!("system");
    expected["settings"]["performance.gpu"] = json!(false);
    expected["settings"]["files.metadata_presets"]["Rights"]["copyright"] =
        json!("Updated copyright");
    assert_eq!(read(&path), expected);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn settings_reset_preserves_unknown_data_and_rechecks_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences.json");
    let original = json!({
        "version": 3,
        "future_root": true,
        "settings": {
            "display.profile": {"mode": "profile", "path": "/bad.icc", "future": 7},
            "appearance.ui_scale": "invalid",
            "newer.setting": [42],
        }
    });
    write(&path, &original);
    let definitions = [DISPLAY.definition, UI_SCALE.definition];
    let changes = Prefs::saved_reset_changes(&path, &definitions).unwrap();
    assert_eq!(changes.len(), 2);
    assert!(reset::summary(&changes).contains("/bad.icc"));
    assert_eq!(read(&path), original);
    let mut changed = original.clone();
    changed["settings"]["display.profile"]["path"] = json!("/different.icc");
    write(&path, &changed);
    assert!(Prefs::reset_saved(&path, &changes).is_err());
    assert_eq!(read(&path), changed);
    let latest = Prefs::saved_reset_changes(&path, &definitions).unwrap();
    let prefs = Prefs::reset_saved(&path, &latest).unwrap();
    assert_eq!(prefs.get(&DISPLAY), &DisplayPreference::System);
    assert_eq!(prefs.value(&UI_SCALE), 100.0);
    let saved = read(&path);
    assert_eq!(
        saved["settings"]["display.profile"],
        json!({"mode": "system", "future": 7})
    );
    assert_eq!(saved["settings"]["newer.setting"], json!([42]));
    assert_eq!(saved["future_root"], true);
    assert!(
        Prefs::saved_reset_changes(&path, &definitions)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn settings_import_and_recent_catalogs_keep_their_existing_behavior() {
    let mut prefs = Prefs::default();
    for id in 0..10 {
        prefs.opened(Path::new(&format!("/examples/{id}.laika")));
    }
    prefs.opened(Path::new("/examples/3.laika"));
    assert_eq!(prefs.get(&RECENT).len(), 8);
    assert_eq!(prefs.get(&RECENT)[0], Path::new("/examples/3.laika"));
    assert_eq!(prefs.get(&RECENT)[1], Path::new("/examples/9.laika"));

    let old = json!({"mode": "move", "destination": "/old", "naming": "original",
        "skip_duplicates": true, "dated_folders": false, "smart_previews": true});
    assert_eq!(
        prefs.import_defaults().apply(Some(old.clone())),
        Some(old.clone())
    );
    prefs.set(&IMPORT_DESTINATION, Some("/new".into()));
    prefs.set(
        &IMPORT_NAMING,
        Some(crate::ingest::Naming::Custom("Trip".into())),
    );
    prefs.set(&IMPORT_SKIP_DUPLICATES, Some(false));
    assert_eq!(
        prefs.import_defaults().apply(Some(old)),
        Some(json!({
            "mode": "move", "destination": "/new", "naming": "custom", "custom_name": "Trip",
            "skip_duplicates": false, "dated_folders": false, "smart_previews": true,
        }))
    );
}
