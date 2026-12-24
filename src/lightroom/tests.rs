use super::*;
use crate::db::Db;
use crate::imaging::{Param, curve::Channel};

fn fixture(dir: &Path) -> PathBuf {
    let shoot = dir.join("Originals/Shoot");
    fs::create_dir_all(&shoot).unwrap();
    fs::create_dir(dir.join("Originals/Empty")).unwrap();
    image::RgbImage::from_pixel(48, 32, image::Rgb([32, 80, 120]))
        .save(shoot.join("beach.png"))
        .unwrap();
    let source = dir.join("Lightroom #1 % test.lrcat");
    let db = Connection::open(&source).unwrap();
    db.execute_batch(include_str!("../../tests/fixtures/catalogs/lightroom.sql"))
        .unwrap();
    // Even a read-only SQLite connection can create sidecars without immutable mode.
    assert_eq!(
        db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)).unwrap(),
        "wal"
    );
    source
}

fn read(path: &Path) -> Migration {
    Migration::read(path, &AtomicBool::new(false)).unwrap()
}

#[test]
fn reviews_and_migrates_a_lightroom_catalog_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let source = fixture(temp.path());
    let before = fs::read(&source).unwrap();
    let original = temp.path().join("Originals/Shoot/beach.png").canonicalize().unwrap();
    let pixels = fs::read(&original).unwrap();
    let migration = read(&source);
    assert_eq!(migration.summary.missing, 1);
    assert_eq!(migration.summary.skipped, 1);
    assert_eq!(migration.summary.smart, 1);
    assert_eq!(migration.summary.unread_develop, 1);
    assert!(migration.summary.omitted_develop.contains("Local adjustments"));

    let destination = temp.path().join("Laika.sqlite");
    let mut db = Db::open(&destination).unwrap();
    let catalog = Catalog::new("Destination", vec![], vec![], 1);
    let plan = migration.plan(&catalog, Links::new());
    assert_eq!((plan.originals, plan.copies, plan.existing), (2, 1, 0));
    assert!(db.meta(IMPORT_LINKS).is_none());
    assert!(db.load().unwrap().is_none());
    db.write_lightroom_import(&plan.batch, &serde_json::to_string(&plan.links).unwrap())
        .unwrap();

    let loaded = db.load().unwrap().unwrap();
    let master = loaded
        .photos()
        .iter()
        .find(|p| p.name == "beach.png" && p.copy_of.is_none())
        .unwrap();
    let copy = loaded.photos().iter().find(|p| p.copy_of.is_some()).unwrap();
    assert_eq!(copy.copy_of, Some(master.id));
    assert_eq!(copy.copy_name, "High Contrast");
    assert!(matches!(&copy.origin, Origin::File { path } if *path == original));
    assert_eq!((master.rating, master.flag, master.label.as_str()), (5, Flag::Picked, "Red"));
    assert_eq!((copy.rating, copy.flag, copy.label.as_str()), (3, Flag::Rejected, "Review"));
    assert_eq!(master.keywords, ["coast"]);
    assert_eq!(copy.keywords, ["monochrome"]);
    assert_eq!(master.title, "By the water");
    assert_eq!(master.caption, "North shore at dusk");
    assert_eq!(master.captured_at, 1743607600);
    assert_eq!(master.settings.get(Param::Exposure), 0.75);
    assert_eq!(copy.settings.get(Param::Exposure), -1.25);
    assert!(copy.settings.bw);
    assert!((master.settings.crop.left - 0.1).abs() < 0.001);
    assert!(master.settings.curve.point(Channel::Rgb).eval(0.5) > 0.57);
    assert_eq!(master.history[0].settings, master.settings);
    let empty = temp.path().join("Originals/Empty").canonicalize().unwrap();
    assert!(loaded.shown_folders.contains(empty.to_str().unwrap()));
    let trip = loaded.collections.iter().find(|a| a.name == "Trips").unwrap();
    assert!(trip.set);
    let selects = loaded.collections.iter().find(|a| a.name == "Beach selects").unwrap();
    assert_eq!(selects.parent.as_deref(), Some(trip.id.as_str()));
    assert!(selects.members.contains(&master.id));
    assert!(!selects.members.contains(&copy.id));
    let copies = loaded.collections.iter().find(|a| a.name == "Virtual edits").unwrap();
    assert_eq!(copies.members, HashSet::from([copy.id]));
    assert!(loaded.collections.iter().all(|a| a.name != "Five stars"));

    let links = serde_json::from_str(&db.meta(IMPORT_LINKS).unwrap()).unwrap();
    let repeat = read(&source).plan(&loaded, links);
    assert_eq!((repeat.originals, repeat.copies, repeat.existing), (0, 0, 3));
    assert_eq!(repeat.batch.meta.unwrap().collections.len(), loaded.collections.len());
    assert_eq!(fs::read(&source).unwrap(), before);
    assert_eq!(fs::read(&original).unwrap(), pixels);
    assert!(!companion(&source, "-wal").exists());
    assert!(!companion(&source, "-shm").exists());
}

#[test]
fn preserves_an_existing_original_and_links_the_imported_copy_to_it() {
    let temp = tempfile::tempdir().unwrap();
    let migration = read(&fixture(temp.path()));
    let mut original = migration.images[&20].photo.clone();
    original.id = 42;
    original.rating = 1;
    let catalog = Catalog::new("Destination", vec![original], vec![], 1);
    let plan = migration.plan(&catalog, Links::new());
    assert_eq!((plan.originals, plan.copies, plan.existing), (1, 1, 1));
    assert_eq!(catalog.photo(42).rating, 1);
    let copy = plan.batch.photos.iter().find(|p| p.copy_of.is_some()).unwrap();
    assert_eq!(copy.copy_of, Some(42));
    let selects = plan
        .batch
        .meta
        .unwrap()
        .collections
        .into_iter()
        .find(|a| a.name == "Beach selects")
        .unwrap();
    assert!(selects.members.contains(&42));
}

#[test]
fn refuses_an_open_or_uncheckpointed_source_without_touching_it() {
    let temp = tempfile::tempdir().unwrap();
    let source = fixture(temp.path());
    let lock = companion(&source, ".lock");
    fs::write(&lock, b"Lightroom").unwrap();
    let read = || Migration::read(&source, &AtomicBool::new(false));
    assert!(read().is_err());
    assert_eq!(fs::read(&lock).unwrap(), b"Lightroom");
    fs::remove_file(lock).unwrap();

    let db = Connection::open(&source).unwrap();
    db.execute("UPDATE Adobe_images SET rating=2 WHERE id_local=20", []).unwrap();
    let wal = companion(&source, "-wal");
    let before = fs::read(&wal).unwrap();
    assert!(!before.is_empty());
    assert!(read().is_err());
    assert_eq!(fs::read(wal).unwrap(), before);
}

#[test]
fn reviews_cloud_library_against_locally_available_originals() {
    use rusqlite::params;
    use serde_json::{Value, json};

    fn pack(value: &Value, out: &mut Vec<u8>) {
        match value {
            Value::String(text) => {
                out.push(0xd9);
                out.push(u8::try_from(text.len()).unwrap());
                out.extend(text.as_bytes());
            }
            Value::Number(number) => {
                out.push(0xcf);
                out.extend(number.as_u64().unwrap().to_be_bytes());
            }
            Value::Object(fields) => {
                out.push(0x80 | u8::try_from(fields.len()).unwrap());
                for (key, value) in fields {
                    pack(&json!(key), out);
                    pack(value, out);
                }
            }
            _ => panic!("unexpected fixture value"),
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("Cloud.lrlibrary");
    let library = package.join("user-catalog");
    let originals = temp.path().join("Exported Lightroom Originals");
    fs::create_dir_all(library.join("settings")).unwrap();
    fs::create_dir(&originals).unwrap();
    let original = originals.join("Renamed photo.png");
    image::RgbImage::from_pixel(48, 32, image::Rgb([30, 90, 120])).save(&original).unwrap();
    let bytes = fs::read(&original).unwrap();
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let settings = include_bytes!("../../tests/fixtures/catalogs/lightroom-sidecar.xmp");
    let settings_sha = format!("{:x}", Sha256::digest(settings));
    fs::write(library.join("settings").join(&settings_sha), settings).unwrap();
    let catalog_file = library.join("Managed Catalog.mcat");
    let connection = Connection::open(&catalog_file).unwrap();
    connection.execute_batch(
        "CREATE TABLE docs(fullDocId TEXT, type TEXT, subtype TEXT, winningRevSequence INT, deleted INT);
         CREATE TABLE revs(sequence INTEGER PRIMARY KEY, content BLOB, deleted INT);",
    ).unwrap();
    let asset = |rating| json!({
        "importSource": {"fileName": "Before rename.png", "fileSize": bytes.len(), "sha256": sha},
        "ratings": {"user": {"rating": rating}},
        "reviews": {"user": {"flag": "pick"}},
        "captureDate": "2025-03-02T11:12:13Z",
        "xmp": {"dc": {"title": {"x-default": "Coast"}, "subject": "shore"}},
        "develop": {"xmpCameraRaw": {"sha256": settings_sha}},
        "copy": {"copy_id": "photo-group"},
    });
    for (index, (id, kind, subtype, doc)) in [
        ("library", "catalog", "", json!({})),
        ("first", "asset", "image", asset(4)),
        ("second", "asset", "image", asset(2)),
        ("missing", "asset", "image", json!({"importSource": {"sha256": "f".repeat(64), "fileSize": 1}})),
        ("album", "album", "collection", json!({"name": "Favorites"})),
        ("membership", "album_asset", "", json!({"album": {"id": "album"}, "asset": {"id": "first"}})),
    ].into_iter().enumerate() {
        let mut encoded = Vec::new();
        pack(&doc, &mut encoded);
        connection.execute("INSERT INTO docs VALUES (?1, ?2, ?3, ?4, 0)", params![id, kind, subtype, index as i64]).unwrap();
        connection.execute("INSERT INTO revs VALUES (?1, ?2, 0)", params![index as i64, encoded]).unwrap();
    }
    drop(connection);
    let before = fs::read(&catalog_file).unwrap();
    assert_eq!(read(&package).summary.unavailable_cloud, 3);
    let migration = cloud::read(&package, Some(&originals), &AtomicBool::new(false)).unwrap();
    assert_eq!(migration.summary.unavailable_cloud, 1);
    assert_eq!(migration.summary.unread_develop, 0);
    let catalog = Catalog::new("Destination", vec![], vec![], 1);
    let plan = migration.plan(&catalog, Links::new());
    assert_eq!((plan.originals, plan.copies, plan.existing), (1, 1, 0));
    let master = plan.batch.photos.iter().find(|photo| photo.copy_of.is_none()).unwrap();
    assert_eq!((master.name.as_str(), master.rating, master.title.as_str()), ("Renamed photo.png", 4, "Coast"));
    assert_eq!(master.flag, Flag::Picked);
    assert_eq!(master.keywords, ["shore"]);
    assert!(plan.batch.meta.unwrap().collections.iter().any(|album| album.name == "Favorites" && album.members.contains(&master.id)));
    assert_eq!(fs::read(catalog_file).unwrap(), before);
    assert_eq!(fs::read(original).unwrap(), bytes);
}
