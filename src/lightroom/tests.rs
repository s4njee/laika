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
