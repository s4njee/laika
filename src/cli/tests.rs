use std::ffi::OsStr;

use super::*;

fn call(config: &Path, command: &str, args: &[&OsStr]) -> Result<Output> {
    let args: Vec<_> = args.iter().map(|arg| arg.to_os_string()).collect();
    dispatch(command, &args, config)
}

fn seed(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let catalog_path = root.join("Studio.laika");
    let first = root.join("Keeper.png");
    let second = root.join("Alternate.png");
    image::RgbImage::from_pixel(60, 40, image::Rgb([236, 17, 38]))
        .save(&first)
        .unwrap();
    image::RgbImage::from_pixel(62, 42, image::Rgb([18, 212, 63]))
        .save(&second)
        .unwrap();
    let (db, _) = Db::create(&catalog_path, "Studio").unwrap();
    drop(db);
    (catalog_path, first, second)
}

fn add_collection(path: &Path) {
    let mut db = Db::open_existing(path).unwrap();
    let mut catalog = db.load().unwrap().unwrap();
    let id = catalog.photos()[0].id;
    catalog.photo_mut(id).rating = 5;
    catalog.create_collection(
        "Nightly picks",
        None,
        false,
        Some(crate::smart::Smart::five_stars()),
    );
    db.save(&catalog, &[id], true).unwrap();
}

#[test]
fn unattended_import_smart_collection_export_and_verified_backup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let prefs = root.join("preferences.json");
    let (catalog, first, second) = seed(root);
    let copy = root.join("Originals");
    let args = [OsStr::new("--catalog"), catalog.as_os_str()];
    let imported = call(
        &prefs,
        "import",
        &[
            args[0],
            args[1],
            OsStr::new("--copy-to"),
            copy.as_os_str(),
            first.as_os_str(),
            second.as_os_str(),
        ],
    )
    .unwrap();
    assert_eq!(imported.value["imported"], 2);
    assert!(first.is_file() && second.is_file());
    assert!(copy.join(first.file_name().unwrap()).is_file());
    let repeated = call(&prefs, "import", &[args[0], args[1], first.as_os_str()]).unwrap();
    assert_eq!(repeated.value["imported"], 0);
    assert_eq!(repeated.value["duplicates"], 1);
    add_collection(&catalog);

    let output = root.join("Daily delivery");
    let export_args = [
        args[0],
        args[1],
        OsStr::new("--collection"),
        OsStr::new("Nightly picks"),
        OsStr::new("--preset"),
        OsStr::new("Web 2048"),
        OsStr::new("--output"),
        output.as_os_str(),
    ];
    {
        let app_lock = Db::open(&catalog).unwrap();
        let err = call(&prefs, "export", &export_args).err().unwrap();
        assert!(matches!(err, Error::Operation(message) if message.contains("already open")));
        assert!(!output.exists());
        drop(app_lock);
    }
    let exported = call(&prefs, "export", &export_args).unwrap();
    assert!(!exported.partial);
    assert_eq!(exported.value["written"].as_array().unwrap().len(), 1);
    let path = Path::new(exported.value["written"][0].as_str().unwrap());
    assert!(
        path.canonicalize()
            .unwrap()
            .starts_with(output.canonicalize().unwrap())
    );
    assert!(image::image_dimensions(path).is_ok());

    let info = call(&prefs, "catalog", &[OsStr::new("info"), args[0], args[1]]).unwrap();
    assert_eq!(info.value["name"], "Studio");
    assert_eq!(info.value["photos"], 2);
    assert_eq!(info.value["collections"][0]["kind"], "smart");
    let backup = call(&prefs, "backup", &args).unwrap();
    assert_eq!(backup.value["verified"], true);
    let restored = root.join("Restored.laika");
    let (_, snapshot) =
        backup::recover(Path::new(backup.value["path"].as_str().unwrap()), &restored).unwrap();
    assert_eq!(snapshot.photos().len(), 2);
    assert_eq!(snapshot.collections[0].name, "Nightly picks");
}

#[test]
fn settings_preserve_scopes_and_cli_does_not_create_missing_catalogs() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("preferences.json");
    let path = dir.path().join("Missing.laika");
    let catalog_flag = OsStr::new("--catalog");
    let file = path.as_os_str();
    let err = call(
        &config,
        "catalog",
        &[OsStr::new("info"), catalog_flag, file],
    );
    assert!(matches!(err, Err(Error::Operation(_))));
    assert!(!path.exists());

    let app_id = OsStr::new("library.auto_advance");
    let set = OsStr::new("set");
    let get = OsStr::new("get");
    assert_eq!(
        call(&config, "settings", &[set, app_id, OsStr::new("always")])
            .unwrap()
            .value,
        "always"
    );
    let raw = std::fs::read(&config).unwrap();
    let invalid = call(&config, "settings", &[set, app_id, OsStr::new("invalid")]);
    assert!(matches!(invalid, Err(Error::Usage(_))));
    assert_eq!(std::fs::read(&config).unwrap(), raw);

    let (catalog, _, _) = seed(dir.path());
    let file = catalog.as_os_str();
    let catalog_id = OsStr::new("import.skip_duplicates");
    assert_eq!(
        call(&config, "settings", &[get, catalog_id, catalog_flag, file])
            .unwrap()
            .value,
        Value::Null
    );
    assert_eq!(
        call(
            &config,
            "settings",
            &[set, catalog_id, OsStr::new("false"), catalog_flag, file]
        )
        .unwrap()
        .value,
        false,
    );
    assert_eq!(
        call(&config, "settings", &[get, catalog_id, catalog_flag, file])
            .unwrap()
            .value,
        false
    );
    assert_eq!(
        call(&config, "settings", &[get, catalog_id]).unwrap().value,
        Value::Null
    );
    let entries = call(
        &config,
        "settings",
        &[OsStr::new("list"), catalog_flag, file],
    )
    .unwrap()
    .value;
    assert!(
        entries
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "import.skip_duplicates" && entry["value"] == false)
    );
    assert!(matches!(
        call(
            &config,
            "settings",
            &[set, app_id, OsStr::new("never"), catalog_flag, file]
        ),
        Err(Error::Usage(_))
    ));
}

#[test]
#[ignore = "creates an isolated catalog for testing the production executable"]
fn make_cli_smoke_fixture() {
    let Some(root) = std::env::var_os("LAIKA_CLI_FIXTURE_DIR").map(PathBuf::from) else {
        return;
    };
    let (catalog, first, second) = seed(&root);
    call(
        &root.join("preferences.json"),
        "import",
        &[
            OsStr::new("--catalog"),
            catalog.as_os_str(),
            first.as_os_str(),
            second.as_os_str(),
        ],
    )
    .unwrap();
    add_collection(&catalog);
}

#[test]
fn action_cli_and_import_export_hooks_share_the_workflow_runner() {
    use crate::{
        actions::{Hooks, Library, Step, Workflow},
        settings::{ACTION_HOOKS, ACTIONS},
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let prefs = root.join("preferences.json");
    let (catalog, first, _) = seed(root);
    let file = catalog.as_os_str();
    let keyword = |name: &str| Workflow {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.into(),
        steps: vec![Step::Keyword {
            keyword: name.into(),
        }],
        shortcut: None,
    };
    let imported = keyword("Imported");
    let exported = keyword("Exported");
    let manual = keyword("Reviewed");
    Prefs::modify(&prefs, |prefs| {
        prefs.set(
            &ACTION_HOOKS,
            Hooks {
                after_import: Some(imported.id.clone()),
                after_export: Some(exported.id.clone()),
            },
        );
        prefs.set(
            &ACTIONS,
            Library {
                entries: vec![imported, exported, manual],
            },
        );
    })
    .unwrap();
    let flag = OsStr::new("--catalog");
    let result = call(&prefs, "import", &[flag, file, first.as_os_str()]).unwrap();
    assert_eq!(result.value["action"]["name"], "Imported");
    let result = call(
        &prefs,
        "action",
        &[OsStr::new("run"), OsStr::new("Reviewed"), flag, file],
    )
    .unwrap();
    assert_eq!(result.value["catalog_committed"], true);
    let result = call(
        &prefs,
        "export",
        &[
            flag,
            file,
            OsStr::new("--preset"),
            OsStr::new("Web 2048"),
            OsStr::new("--output"),
            root.join("Export").as_os_str(),
        ],
    )
    .unwrap();
    assert_eq!(result.value["action"]["name"], "Exported");
    let db = Db::open_existing(&catalog).unwrap();
    assert_eq!(
        db.load().unwrap().unwrap().photos()[0].keywords,
        ["Imported", "Reviewed", "Exported"]
    );
}
