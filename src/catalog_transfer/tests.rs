use super::*;
use crate::catalog::Collection;
use crate::geo::{Gps, Location, Provenance};
use crate::imaging::{Param, masks};

fn staged_export(root: &Path) {
    fs::create_dir_all(root).unwrap();
    let base = root.join("Main.laika");
    let (mut db, _) = Db::create(&base, "Main").unwrap();
    let sample = Catalog::sample();
    let mut catalog = Catalog::new(
        "Main",
        sample.photos()[0..3].to_vec(),
        vec![Collection::manual("shoot", "Shoot", [0, 1, 2])],
        2,
    );
    for id in [0, 1] {
        let path = root.join(format!("Original {id}.png"));
        image::RgbImage::from_pixel(64, 40, image::Rgb([id as u8 * 40, 80, 120]))
            .save(&path)
            .unwrap();
        move_origin(catalog.photo_mut(id), path);
    }
    catalog.stacks.stack_edit(0, 1);
    db.save_all(&catalog).unwrap();
    let alias = root.join("Export folder alias");
    std::os::unix::fs::symlink(root, &alias).unwrap();
    let count = export(
        &base,
        &alias.join("Outbound"),
        HashSet::from([0, 1]),
        Some("shoot".into()),
        ExportOptions {
            originals: true,
            previews: true,
            ..Default::default()
        },
        &Proxies::portable(&base),
    )
    .unwrap();
    assert_eq!(count, 2);
    let again = export(
        &base,
        &root.join("Outbound"),
        HashSet::from([2]),
        None,
        ExportOptions {
            originals: false,
            previews: false,
            ..Default::default()
        },
        &Proxies::portable(&base),
    );
    assert!(
        again.is_err(),
        "An export never replaces an existing directory"
    );
}

fn staged_edit(folder: &Path) {
    let path = folder.join(PACKAGE_CATALOG);
    let mut db = Db::open(&path).unwrap();
    let mut catalog = db.load().unwrap().unwrap();
    let photo = catalog.photo_mut(0);
    let original = photo.origin.path().unwrap();
    assert!(original.starts_with(folder) && original.is_file());
    let previews = Proxies::portable(&path);
    assert!(previews.has(&photo.origin));
    photo.set_param(Param::Exposure, 1.25);
    photo.set_param(Param::Contrast, 24.0);
    photo.add_snapshot("On the road", photo.settings);
    photo.title = "Sunrise on the road".into();
    photo.keywords = vec!["Travel|Sunrise".into()];
    let gps = Gps::new(51.44, -0.18).unwrap();
    photo.location_edit = Some(Location {
        gps: Some(gps),
        source: Provenance::User,
    });
    // Keep a raster-backed mask in history as well as the current settings.
    use crate::imaging::detect::Detect;
    use masks::{Blend, Component, Local, MaskSet, Masks, Shape};
    let map = masks::put_map(masks::tests::map_of(64, 40, |x, y| (x * 2 + y) as u8));
    photo.settings.masks = MaskSet::of(Masks {
        masks: vec![masks::tests::mask(
            "Travel mask",
            vec![Component {
                shape: Shape::Detected {
                    what: Detect::Sky,
                    map: Some(map),
                    of: "travel photo".into(),
                },
                blend: Blend::Add,
                invert: false,
            }],
            &[(Local::Exposure, -0.5)],
        )],
    });
    photo.record("travel-mask", "Travel mask", "");
    catalog.saved_places.push(crate::places::SavedPlace {
        name: "Shoot location".into(),
        at: gps,
        radius: 1.0,
        private: false,
    });
    catalog.rename_collection("shoot", "Trip shoot").unwrap();
    catalog.remove_from_collection("shoot", &[1]);
    let set = catalog.create_collection("Trip", None, true, None);
    let picks = catalog.create_collection("Picks", Some(&set), false, None);
    catalog.add_to_collection(&picks, &[0]);
    db.save_all(&catalog).unwrap();
}

fn commit(db: &mut Db, review: &Review, merge: Merge) {
    db.write_transfer(&merge.batch, &merge.transfer, &review.source_db)
        .unwrap();
    if let Some(assets) = merge.assets {
        let _ = assets.keep();
    }
    assert_eq!(install_previews(&merge.previews), 0);
}

fn staged_merge(root: &Path, returned: &Path) {
    let path = root.join("Main.laika");
    let mut db = Db::open(&path).unwrap();
    let target = db.load().unwrap().unwrap();
    let review = Review::read(returned.to_owned(), &path).unwrap();
    assert_eq!(
        review
            .rows
            .iter()
            .map(|row| &row.status)
            .collect::<Vec<_>>(),
        [
            &Status::Changed {
                target: 0,
                default: Choice::Replace
            },
            &Status::Unchanged(1),
        ]
    );
    let merge = review
        .prepare(
            &target,
            &path,
            &Proxies::portable(&path),
            &HashMap::new(),
            target.next_id(),
        )
        .unwrap();
    assert_eq!((merge.statistics.added, merge.statistics.replaced), (0, 1));
    commit(&mut db, &review, merge);
    let merged = db.load().unwrap().unwrap();
    assert_eq!(merged.photos().len(), 3);
    let photo = merged.photo(0);
    assert_eq!(revision(photo), revision(review.catalog.photo(0)));
    assert_eq!(photo.settings.get(Param::Exposure), 1.25);
    assert_eq!(photo.title, "Sunrise on the road");
    assert_eq!(photo.keywords, ["Travel|Sunrise"]);
    assert_eq!(photo.snapshots[0].name, "On the road");
    let mask = photo.settings.masks.get();
    let map = mask.maps()[0];
    let conn = rusqlite::Connection::open(&path).unwrap();
    let bytes: i64 = conn
        .query_row(
            "SELECT length(png) FROM mask_maps WHERE id = ?1",
            [map.to_hex()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(bytes > 0);
    assert_eq!(merged.saved_places[0].name, "Shoot location");
    assert_eq!(merged.stacks.containing(0).unwrap().members, [0, 1]);
    let set = merged
        .collections
        .iter()
        .find(|collection| collection.name == "Trip")
        .unwrap();
    let picks = merged
        .collections
        .iter()
        .find(|collection| collection.name == "Picks")
        .unwrap();
    assert_eq!(picks.parent.as_deref(), Some(set.id.as_str()));
    assert_eq!(picks.members, HashSet::from([0]));
    let shoot = merged.collection("shoot").unwrap();
    assert_eq!(shoot.name, "Trip shoot");
    assert_eq!(shoot.members, HashSet::from([0, 2]));
    let second = Review::read(returned.to_owned(), &path).unwrap();
    assert!(
        second
            .rows
            .iter()
            .all(|row| matches!(row.status, Status::Unchanged(_)))
    );
    let merge = second
        .prepare(
            &merged,
            &path,
            &Proxies::portable(&path),
            &HashMap::new(),
            merged.next_id(),
        )
        .unwrap();
    assert!(merge.batch.photos.is_empty());
    commit(&mut db, &second, merge);
    assert_eq!(db.load().unwrap().unwrap().collections.len(), 3);
}

#[test]
fn catalog_transfer_round_trip_preserves_edits_and_identity() {
    let root = tempfile::tempdir().unwrap();
    staged_export(root.path());
    let remote = root.path().join("Returned");
    fs::rename(root.path().join("Outbound"), &remote).unwrap();
    staged_edit(&remote);
    staged_merge(root.path(), &remote);
}

#[test]
#[ignore = "run the export, edit and merge phases on their respective computers"]
fn catalog_transfer_across_computers() {
    let root = PathBuf::from(
        std::env::var_os("LAIKA_TEST_TRANSFER_ROOT").expect("catalog transfer test directory"),
    );
    match std::env::var("LAIKA_TEST_TRANSFER_PHASE").as_deref() {
        Ok("export") => staged_export(&root),
        Ok("edit") => staged_edit(&root.join("Received")),
        Ok("merge") => staged_merge(&root, &root.join("Returned")),
        _ => panic!("Choose the export, edit or merge test phase"),
    }
}

#[test]
fn catalog_transfer_conflicts_allow_skip_replace_and_keep_both() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("Main.laika");
    let source = root.path().join("Branch");
    let proxy = Proxies::portable(&base);
    let (mut db, _) = Db::create(&base, "Main").unwrap();
    let mut catalog = Catalog::sample();
    let old_one = catalog.photo(1).clone();
    db.save_all(&catalog).unwrap();
    export(
        &base,
        &source,
        HashSet::from([0, 1, 2, 3]),
        None,
        ExportOptions {
            originals: false,
            previews: false,
            ..Default::default()
        },
        &proxy,
    )
    .unwrap();
    let mut branch = Db::open(&source.join(PACKAGE_CATALOG)).unwrap();
    let mut branched = branch.load().unwrap().unwrap();
    for id in [0, 1, 2] {
        branched.photo_mut(id).set_param(Param::Exposure, 1.5);
        catalog.photo_mut(id).set_param(Param::Exposure, -1.5);
    }
    catalog.photo_mut(3).title = "Only edited in Main".into();
    branch.save_all(&branched).unwrap();
    db.save_all(&catalog).unwrap();
    let review = Review::read(source.clone(), &base).unwrap();
    assert!(review.rows.iter().take(3).all(|row| matches!(
        row.status,
        Status::Changed {
            default: Choice::Skip,
            ..
        }
    )));
    assert_eq!(review.rows[3].status, Status::Unchanged(3));
    let choices = HashMap::from([
        (0, Choice::KeepBoth),
        (1, Choice::Replace),
        (2, Choice::Skip),
    ]);
    let merged = review
        .prepare(&catalog, &base, &proxy, &choices, catalog.next_id())
        .unwrap();
    assert_eq!(
        (
            merged.statistics.copies,
            merged.statistics.replaced,
            merged.statistics.skipped
        ),
        (1, 1, 1)
    );
    commit(&mut db, &review, merged);
    let catalog = db.load().unwrap().unwrap();
    assert_eq!(catalog.photos().len(), 21);
    assert_eq!(catalog.photo(20).copy_of, Some(0));
    assert_eq!(catalog.photo(20).settings.get(Param::Exposure), 1.5);
    assert_eq!(catalog.photo(0).settings.get(Param::Exposure), -1.5);
    assert_eq!(catalog.photo(1).settings.get(Param::Exposure), 1.5);
    assert_ne!(revision(catalog.photo(1)), revision(&old_one));
    assert_eq!(catalog.photo(2).settings.get(Param::Exposure), -1.5);
    assert_eq!(catalog.photo(3).title, "Only edited in Main");
    let repeat = Review::read(source, &base).unwrap();
    assert_eq!(repeat.rows[0].status, Status::Unchanged(20));
    let merge = repeat
        .prepare(&catalog, &base, &proxy, &choices, catalog.next_id())
        .unwrap();
    assert_eq!(merge.statistics.copies, 0);
}

#[test]
fn catalog_transfer_new_originals_and_copies_survive_removal_of_package() {
    let root = tempfile::tempdir().unwrap();
    staged_export(root.path());
    let source = root.path().join("Outbound");
    let path = source.join(PACKAGE_CATALOG);
    let mut branch = Db::open(&path).unwrap();
    let mut catalog = branch.load().unwrap().unwrap();
    let copy = catalog.virtual_copy(0);
    branch.save_all(&catalog).unwrap();
    drop(branch);

    let other = root.path().join("Other.laika");
    let proxy = Proxies::portable(&other);
    let (mut db, target) = Db::create(&other, "Other").unwrap();
    let review = Review::read(source.clone(), &other).unwrap();
    assert!(review.rows.iter().all(|row| row.status == Status::New));
    let merge = review
        .prepare(&target, &other, &proxy, &HashMap::new(), target.next_id())
        .unwrap();
    assert_eq!(merge.statistics.added, 3);
    commit(&mut db, &review, merge);
    let repeat = Review::read(source.clone(), &other).unwrap();
    assert!(
        repeat
            .rows
            .iter()
            .all(|row| matches!(row.status, Status::Unchanged(_)))
    );
    fs::remove_dir_all(source).unwrap();
    let catalog = db.load().unwrap().unwrap();
    assert!(catalog.photo(0).origin.path().unwrap().is_file());
    assert!(proxy.has(&catalog.photo(0).origin));
    assert_eq!(catalog.photo(copy).copy_of, Some(0));
    assert!(catalog.photo(0).origin == catalog.photo(copy).origin);
}

#[test]
fn catalog_transfer_preview_only_works_with_original_offline() {
    let root = tempfile::tempdir().unwrap();
    staged_export(root.path());
    let main = root.path().join("Main.laika");
    let package = root.path().join("Previews Only");
    export(
        &main,
        &package,
        HashSet::from([0]),
        None,
        ExportOptions {
            originals: false,
            previews: true,
            ..Default::default()
        },
        &Proxies::portable(&main),
    )
    .unwrap();
    fs::remove_file(root.path().join("Original 0.png")).unwrap();
    let path = package.join(PACKAGE_CATALOG);
    let (_, catalog) = Db::open_transfer(&path).unwrap();
    let photo = catalog.photo(0);
    assert!(!photo.origin.path().unwrap().exists());
    let proxy = Proxies::portable(&path);
    assert!(proxy.has(&photo.origin));
    assert!(
        crate::catalog::load_source_with_proxies(&photo.origin, None, Some(&proxy))
            .unwrap()
            .1
    );
}

#[test]
fn portable_package_has_verified_sidecars_csv_and_rendered_jpegs() {
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("Original.jpg");
    image::RgbImage::from_pixel(64, 40, image::Rgb([20, 80, 160])).save(&source).unwrap();
    let before = fs::read(&source).unwrap();
    let db_path = temp.path().join("Main.laika");
    let (mut db, _) = Db::create(&db_path, "Main").unwrap();
    let sample = Catalog::sample();
    let mut catalog = Catalog::new("Main", vec![sample.photos()[0].clone()], vec![], 1);
    let id = catalog.photos()[0].id;
    move_origin(catalog.photo_mut(id), source.clone());
    catalog.photo_mut(id).title = "Wind, \"rain\"".into();
    catalog.photo_mut(id).rating = 4;
    let copy = catalog.virtual_copy(id);
    catalog.photo_mut(copy).rating = 2;
    db.save_all(&catalog).unwrap();
    let bundle = temp.path().join("Exit Bundle");
    export(
        &db_path, &bundle, HashSet::from([id, copy]), None,
        ExportOptions { originals: true, portable: true, rendered_jpegs: true, ..Default::default() },
        &Proxies::portable(&db_path),
    ).unwrap();
    let bytes = fs::read(bundle.join("manifest.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let files = manifest["files"].as_object().unwrap();
    assert!(files.contains_key(PACKAGE_CATALOG) && files.contains_key("metadata.csv"));
    for (name, entry) in files {
        let bytes = fs::read(bundle.join(name)).unwrap();
        assert_eq!(entry["bytes"], bytes.len());
        assert_eq!(entry["sha256"], format!("{:x}", Sha256::digest(bytes)));
    }
    assert_eq!(
        fs::read_to_string(bundle.join("VERIFY.txt")).unwrap(),
        format!("{:x}  manifest.json\n", Sha256::digest(bytes)),
    );
    for row in manifest["photos"].as_array().unwrap() {
        let sidecar = fs::read(bundle.join(row["sidecar"].as_str().unwrap())).unwrap();
        let xmp = crate::imaging::xmp::Xmp::parse(&sidecar).unwrap();
        let rating = if row["id"] == id { "4" } else { "2" };
        assert_eq!(xmp.get("xmp:Rating").as_deref(), Some(rating));
        assert!(image::open(bundle.join(row["rendered_jpeg"].as_str().unwrap())).is_ok());
    }
    let csv = fs::read_to_string(bundle.join("metadata.csv")).unwrap();
    assert!(csv.contains("\"Wind, \"\"rain\"\"\""));
    assert_eq!(fs::read(source).unwrap(), before);
}
