//! The catalog kept in memory, where there is no SQLite to keep it in a file. It answers as
//! [`super::sqlite`]'s `Db` does.
//!
//! Memory lasts as long as the app runs. For whoever can keep things longer (a browser page,
//! in the browser's storage: webasm/plan.md), the catalog can be taken as one JSON document
//! ([`Db::take_snapshot`]) and started again from one ([`remember`], then [`Db::open`]). The
//! coverage maps its masks name are not in the document: they go on [`crate::shelf`], one
//! PNG each, beside the smart previews.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::catalog::{Flag, Origin, PhotoId, ProofSetup};
use crate::imaging::masks::{MapId, Packed};
use crate::smart::Smart;

/// The document's layout, for a later version to know an earlier one by.
const VERSION: u64 = 1;

/// Catalogs kept from an earlier run, by the path each is opened at.
static KEPT: Mutex<Option<HashMap<PathBuf, Vec<u8>>>> = Mutex::new(None);

/// Hand over the catalog kept from an earlier run (what [`Db::take_snapshot`] gave), for
/// [`Db::open`] at `path` to start from.
pub fn remember(path: &Path, snapshot: Vec<u8>) {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), snapshot);
}

pub struct Db {
    path: PathBuf,
    /// The catalog's own state, once a catalog has been written.
    catalog: Option<CatalogMeta>,
    photos: BTreeMap<PhotoId, Photo>,
    ui: Option<Value>,
    /// What the app keeps by name beside the catalog (see [`Db::set_meta`]).
    notes: Mutex<HashMap<String, String>>,
    /// What has been found in which source, by the map it was found as (see `masks::learn`).
    found: BTreeMap<(String, String), String>,
    /// How many of the run's maps and findings have been taken into this catalog.
    put: usize,
    learned: usize,
    /// The number the map store knows this catalog's reader by.
    loader: Option<u64>,
    /// Something has been written since the last snapshot was taken.
    changed: AtomicBool,
}

impl Drop for Db {
    fn drop(&mut self) {
        if let Some(number) = self.loader.take() {
            masks::close_loader(number);
        }
    }
}

/// Where a catalog's coverage maps are shelved: one PNG each, named by the map's id.
fn maps_folder(catalog: &Path) -> PathBuf {
    catalog.with_extension("maps")
}

/// A shelved map as the store takes it. A PNG says its own size, in its first chunk.
fn packed(png: std::sync::Arc<Vec<u8>>) -> Option<Packed> {
    let size = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    Some(Packed { width: size(16)?, height: size(20)?, png })
}

impl Db {
    /// The catalog at `path`: the one kept from an earlier run if one was handed over
    /// ([`remember`]), or else an empty one. There is no file behind it.
    pub fn open(path: &Path) -> Result<Self, String> {
        let (put, learned) = masks::mark();
        let mut db = Self {
            path: path.to_path_buf(),
            catalog: None,
            photos: BTreeMap::new(),
            ui: None,
            notes: Mutex::default(),
            found: BTreeMap::new(),
            put,
            learned,
            loader: None,
            changed: AtomicBool::new(false),
        };
        // The map store reads this catalog's maps off the shelf, one when it is asked for.
        let folder = maps_folder(path);
        db.loader = Some(masks::open_loader(std::sync::Arc::new(move |id| packed(crate::shelf::get(&folder.join(format!("{}.png", id.to_hex())))?))));
        let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|kept| kept.remove(path));
        if let Some(snapshot) = kept {
            db.read(&snapshot)?;
        }
        Ok(db)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Create a new, empty catalog at `path`.
    pub fn create(path: &Path, name: &str) -> Result<(Self, Catalog), String> {
        let mut db = Self::open(path)?;
        let catalog = Catalog::new(name, Vec::new(), Vec::new(), 1);
        db.save_all(&catalog)?;
        Ok((db, catalog))
    }

    /// App state that should survive a relaunch (selection, view, source…), as JSON.
    pub fn load_ui(&self) -> Option<Value> {
        self.ui.clone()
    }

    /// Load the catalog, or `None` if this database has never held one.
    pub fn load(&self) -> Result<Option<Catalog>, String> {
        let Some(meta) = &self.catalog else { return Ok(None) };
        let mut catalog = Catalog::new(
            super::catalog_title(&meta.name),
            self.photos.values().cloned().collect(),
            meta.collections.clone(),
            meta.next_batch,
        );
        catalog.next_collection_id = catalog.next_collection_id.max(meta.next_collection_id);
        catalog.label_names = meta.label_names.clone();
        catalog.settings = meta.settings.clone();
        catalog.target = meta.target.clone();
        catalog.shown_folders = meta.shown_folders.iter().cloned().collect();
        catalog.subfolders = meta.subfolders;
        catalog.follows = meta.follows.clone();
        catalog.stacks = meta.stacks.clone();
        catalog.timeline_events = meta.timeline_events.clone();
        catalog.saved_places = meta.saved_places.clone();
        catalog.keyword_book = meta.keyword_book.clone();
        catalog.albums = meta.albums.clone();
        catalog.stacks.keep(|id| self.photos.contains_key(&id));
        catalog.timeline_events.keep(|id| self.photos.contains_key(&id));
        catalog.reconcile_albums();
        Ok(Some(catalog))
    }

    /// Write the whole catalog. Used when a catalog is created.
    pub fn save_all(&mut self, catalog: &Catalog) -> Result<(), String> {
        self.write(&WriteBatch { photos: catalog.photos().to_vec(), meta: Some(CatalogMeta::of(catalog)), ..Default::default() })
    }

    /// Apply one batch.
    pub fn write(&mut self, batch: &WriteBatch) -> Result<(), String> {
        if !batch.deleted.is_empty() {
            self.delete_photos(&batch.deleted)?;
        }
        self.insert_photos(&batch.photos)?;
        if let Some(meta) = &batch.meta {
            self.catalog = Some(meta.clone());
        }
        if let Some(ui) = &batch.ui {
            self.ui = Some(ui.clone());
        }
        self.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.notes.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.notes.lock().unwrap_or_else(|e| e.into_inner()).insert(key.into(), value.into());
        self.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// A catalog that is in no file can't be copied to one.
    pub fn backup_to(&self, _target: &Path) -> Result<(), String> {
        Err("Backups aren't available here yet: this catalog isn't kept in a file.".into())
    }

    pub fn restore_from(&mut self, _source: &Path) -> Result<(), String> {
        Err("Backups aren't available here yet: this catalog isn't kept in a file.".into())
    }

    pub fn recover_to(_source: &Path, _destination: &Path) -> Result<(Self, Catalog), String> {
        Err("Catalog files can only be recovered in the desktop app.".into())
    }

    /// Delete photos and their collection memberships.
    pub fn delete_photos(&mut self, ids: &[PhotoId]) -> Result<(), String> {
        for id in ids {
            self.photos.remove(id);
        }
        for collection in self.catalog.iter_mut().flat_map(|meta| &mut meta.collections) {
            collection.members.retain(|member| !ids.contains(member));
        }
        self.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn insert_photos(&mut self, photos: &[Photo]) -> Result<(), String> {
        self.photos.extend(photos.iter().map(|photo| (photo.id, photo.clone())));
        self.changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// The catalog as it stands, as one JSON document, for whoever keeps it between runs.
    /// `None` when nothing has changed since the last one was taken. The maps and findings
    /// of this run so far are taken in first: the maps onto the shelf, each once.
    pub fn take_snapshot(&mut self) -> Option<Vec<u8>> {
        let (put, upto) = masks::put_since(self.put);
        self.put = upto;
        let folder = maps_folder(&self.path);
        for (id, map) in put {
            let path = folder.join(format!("{}.png", id.to_hex()));
            if !crate::shelf::has(&path) {
                crate::shelf::put(&path, map.png.to_vec());
            }
        }
        let (learned, upto) = masks::learned_since(self.learned);
        self.learned = upto;
        for (source, thing, map) in learned {
            match map {
                Some(id) => self.found.insert((source, thing), id.to_hex()),
                None => self.found.remove(&(source, thing)),
            };
            self.changed.store(true, Ordering::Relaxed);
        }
        self.changed.swap(false, Ordering::Relaxed).then(|| self.to_json().to_string().into_bytes())
    }

    fn to_json(&self) -> Value {
        let mut document = json!({
            "version": VERSION,
            "photos": self.photos.values().map(photo_to_json).collect::<Vec<_>>(),
            "ui": self.ui,
            "notes": *self.notes.lock().unwrap_or_else(|e| e.into_inner()),
            "found": self.found.iter().map(|((source, thing), map)| json!([source, thing, map])).collect::<Vec<_>>(),
        });
        if let Some(meta) = &self.catalog {
            document["catalog"] = json!({
                "name": meta.name,
                "next_collection_id": meta.next_collection_id,
                "next_batch": meta.next_batch,
                "label_names": meta.label_names,
                "settings": meta.settings.to_meta(),
                "target": meta.target,
                "shown_folders": meta.shown_folders,
                "subfolders": meta.subfolders,
                "stacks": meta.stacks.to_json(),
                "timeline_events": meta.timeline_events.to_json(),
                "saved_places": crate::places::save_list(&meta.saved_places),
                "keyword_book": meta.keyword_book.to_json(),
                "albums": meta.albums.to_json(),
                "photos_library": meta.follows.as_ref().map(followed_to_json),
                "collections": meta.collections.iter().map(collection_to_json).collect::<Vec<_>>(),
            });
        }
        document
    }

    /// Take in a document [`Self::take_snapshot`] gave. Anything in it that is malformed is
    /// left out; a document that is no catalog, or a later version's, is an error.
    fn read(&mut self, snapshot: &[u8]) -> Result<(), String> {
        let document: Value = serde_json::from_slice(snapshot).map_err(|e| format!("The catalog kept here can't be read: {e}"))?;
        match document["version"].as_u64() {
            Some(version) if version <= VERSION => {}
            Some(_) => return Err("The catalog kept here was made by a newer version of Laika.".into()),
            None => return Err("What is kept here is not a Laika catalog.".into()),
        }
        for (source, thing, map) in document["found"].as_array().into_iter().flatten().filter_map(|found| Some((found[0].as_str()?, found[1].as_str()?, found[2].as_str()?))) {
            if let Some(id) = MapId::from_hex(map) {
                masks::recall_map(source, thing, id);
                self.found.insert((source.into(), thing.into()), map.into());
            }
        }
        self.photos = document["photos"].as_array().into_iter().flatten().filter_map(photo_from_json).map(|photo| (photo.id, photo)).collect();
        self.ui = Some(document["ui"].clone()).filter(|ui| !ui.is_null());
        let notes = document["notes"].as_object().into_iter().flatten().filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())));
        *self.notes.lock().unwrap_or_else(|e| e.into_inner()) = notes.collect();
        let stored = &document["catalog"];
        self.catalog = stored.is_object().then(|| {
            let strings = |v: &Value| v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect::<Vec<_>>();
            CatalogMeta {
                name: stored["name"].as_str().unwrap_or("Laika Catalog").into(),
                next_collection_id: stored["next_collection_id"].as_u64().unwrap_or(1),
                next_batch: stored["next_batch"].as_u64().unwrap_or(1) as usize,
                collections: stored["collections"].as_array().into_iter().flatten().filter_map(collection_from_json).collect(),
                label_names: <[String; 5]>::try_from(strings(&stored["label_names"])).unwrap_or_else(|_| Catalog::new("", Vec::new(), Vec::new(), 1).label_names),
                settings: crate::settings::CatalogSettings::from_meta(stored["settings"].as_str().map(String::from)),
                target: stored["target"].as_str().map(String::from),
                shown_folders: strings(&stored["shown_folders"]),
                subfolders: stored["subfolders"].as_bool().unwrap_or(true),
                follows: followed_from_json(&stored["photos_library"]),
                stacks: crate::stacks::Stacks::from_json(&stored["stacks"], |id| self.photos.contains_key(&id)),
                timeline_events: crate::timeline::EventSettings::from_json(&stored["timeline_events"]),
                saved_places: crate::places::load_list(&stored["saved_places"]),
                keyword_book: crate::keywords::KeywordBook::from_json(&stored["keyword_book"]),
                albums: crate::album::Albums::from_json(&stored["albums"]),
            }
        });
        Ok(())
    }
}

/// A photo as the document has it: what [`super::sqlite`] keeps in a row, under the same
/// names.
fn photo_to_json(photo: &Photo) -> Value {
    let origin = match &photo.origin {
        Origin::Sample(index) => json!({ "kind": "sample", "sample": index }),
        Origin::File { path } => json!({ "kind": "file", "path": path.to_string_lossy() }),
        Origin::ApplePhotos { uuid, path } => json!({ "kind": "apple-photos", "path": path.to_string_lossy(), "uuid": uuid }),
    };
    json!({
        "id": photo.id,
        "name": photo.name,
        "folder": photo.folder,
        "captured": photo.captured,
        "captured_at": photo.captured_at,
        "capture_local": photo.capture_time.map(crate::capture_time::CaptureTime::local_seconds),
        "capture_offset": photo.capture_time.and_then(crate::capture_time::CaptureTime::offset_seconds),
        "origin": origin,
        "exif": exif_to_json(&photo.exif),
        "settings": photo_settings_to_json(photo),
        "rating": photo.rating,
        "picked": photo.picked(),
        "rejected": photo.rejected(),
        "label": photo.label,
        "quick_collection": photo.quick_collection,
        "keywords": photo.keywords,
        "title": photo.title,
        "caption": photo.caption,
        "descriptive_metadata": photo.catalog_metadata_json(),
        "history": history_to_json(&photo.history),
        "history_cursor": photo.history_cursor,
        "snapshots": snapshots_to_json(&photo.snapshots),
        "import_batch": photo.import_batch,
        "file_size": photo.file_size,
        "content_hash": photo.content_hash,
        "as_shot": photo.as_shot.map(|(kelvin, tint)| [kelvin, tint]),
        "xmp_digest": photo.xmp.digest,
        "xmp_stamp": photo.xmp.stamp,
        "capture_pending": photo.xmp.capture_pending,
        "location_pending": photo.xmp.location_pending,
        "location_edit": photo.location_edit.map(crate::geo::Location::to_json),
        "place_suggestion": photo.place_suggestion.as_ref().map(|names| names.to_json()),
        "copy_of": photo.copy_of,
        "copy_name": photo.copy_name,
        "edited_at": photo.edited_at,
        "proof": photo.proof.as_ref().map(|proof| proof.to_json()),
        "masks": masks_to_json(photo),
    })
}

fn photo_from_json(stored: &Value) -> Option<Photo> {
    // The photo's mask sets first: its settings, history and snapshots name them.
    if !stored["masks"].is_null() {
        masks::restore(&stored["masks"]);
    }
    let text = |key: &str| stored[key].as_str().unwrap_or_default().to_string();
    let path = || PathBuf::from(stored["origin"]["path"].as_str().unwrap_or_default());
    let origin = match stored["origin"]["kind"].as_str()? {
        "apple-photos" => Origin::ApplePhotos { uuid: stored["origin"]["uuid"].as_str().unwrap_or_default().into(), path: path() },
        "file" => Origin::File { path: path() },
        _ => Origin::Sample(stored["origin"]["sample"].as_u64().unwrap_or(0) as usize),
    };
    let history = history_from_json(&stored["history"].to_string());
    let captured_at = stored["captured_at"].as_i64().unwrap_or(0);
    let capture_local = stored.get("capture_local").map_or_else(|| (captured_at != 0).then_some(captured_at), Value::as_i64);
    let capture_offset = stored["capture_offset"].as_i64().and_then(|n| i32::try_from(n).ok());
    Some(Photo {
        id: stored["id"].as_u64()? as PhotoId,
        name: text("name"),
        folder: text("folder"),
        captured: text("captured"),
        captured_at,
        capture_time: capture_local.and_then(|seconds| crate::capture_time::CaptureTime::from_local_seconds(seconds, capture_offset)),
        exif: exif_from_json(&stored["exif"].to_string()),
        origin,
        settings: settings_from_json(&stored["settings"]),
        before_settings: before_settings_from_json(&stored["settings"]),
        rating: stored["rating"].as_u64().unwrap_or(0).min(5) as u8,
        flag: match (stored["picked"].as_bool(), stored["rejected"].as_bool()) {
            (_, Some(true)) => Flag::Rejected,
            (Some(true), _) => Flag::Picked,
            _ => Flag::Unflagged,
        },
        label: text("label"),
        quick_collection: stored["quick_collection"].as_bool().unwrap_or(false),
        keywords: stored["keywords"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(String::from)).collect(),
        title: text("title"),
        caption: text("caption"),
        details: crate::photo_metadata::Values::from_json(&stored["descriptive_metadata"]),
        plugin_fields: crate::photo_metadata::read_plugin_fields(&stored["descriptive_metadata"]),
        clip_edit: crate::video::Edit::from_json(&stored["descriptive_metadata"]["$clip"]),
        history_cursor: (stored["history_cursor"].as_u64().unwrap_or(0) as usize).min(history.len().saturating_sub(1)),
        history_limit: 0,
        history,
        snapshots: snapshots_from_json(&stored["snapshots"].to_string()),
        import_batch: stored["import_batch"].as_u64().unwrap_or(0) as usize,
        file_size: stored["file_size"].as_u64(),
        content_hash: stored["content_hash"].as_str().map(String::from),
        as_shot: stored["as_shot"].as_array().and_then(|white| Some((white.first()?.as_f64()? as f32, white.get(1)?.as_f64()? as f32))),
        people: Vec::new(),
        location_edit: crate::geo::Location::from_json(&stored["location_edit"]),
        place_suggestion: crate::places::Suggestion::from_json(&stored["place_suggestion"]).map(Box::new),
        xmp: crate::metadata::Sync {
            digest: stored["xmp_digest"].as_str().map(String::from),
            stamp: stored["xmp_stamp"].as_str().map(String::from),
            capture_pending: stored["capture_pending"].as_bool().unwrap_or(false),
            location_pending: stored["location_pending"].as_bool().unwrap_or(false),
            ..Default::default()
        },
        copy_of: stored["copy_of"].as_u64().map(|id| id as PhotoId),
        copy_name: text("copy_name"),
        edited_at: stored["edited_at"].as_i64(),
        proof: ProofSetup::from_json(&stored["proof"]),
    })
}

fn collection_to_json(collection: &Collection) -> Value {
    let mut members: Vec<PhotoId> = collection.members.iter().copied().collect();
    members.sort_unstable();
    json!({
        "id": collection.id,
        "name": collection.name,
        "group": collection.group,
        "parent": collection.parent,
        "set": collection.set,
        "smart": collection.smart.as_ref().map(Smart::to_stored),
        "members": members,
    })
}

fn collection_from_json(stored: &Value) -> Option<Collection> {
    Some(Collection {
        id: stored["id"].as_str()?.into(),
        name: stored["name"].as_str()?.into(),
        group: stored["group"].as_str().map(String::from),
        parent: stored["parent"].as_str().map(String::from),
        set: stored["set"].as_bool().unwrap_or(false),
        smart: stored["smart"].as_str().and_then(Smart::from_stored),
        members: stored["members"].as_array().into_iter().flatten().filter_map(|id| Some(id.as_u64()? as PhotoId)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Flag;

    /// What the SQLite catalog's own first tests ask of it, asked of this one: a catalog
    /// written comes back as it was, a photo written alone replaces its row, a deleted one
    /// is gone from its collections too, and view state and notes are kept.
    #[test]
    fn a_catalog_written_is_the_catalog_loaded() {
        let mut db = Db::open(Path::new("memory")).unwrap();
        assert!(db.load().unwrap().is_none() && db.load_ui().is_none());
        let mut catalog = Catalog::sample();
        catalog.photo_mut(1).flag = Flag::Rejected;
        catalog.photo_mut(2).label = "Green".into();
        catalog.rename_label(4, "Client pick");
        catalog.follows = Some(crate::catalog::Followed { library: "/Pictures/Photos Library.photoslibrary".into(), left_out: ["A-1".to_string()].into() });
        db.save_all(&catalog).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!((loaded.name.as_str(), loaded.photos().len(), loaded.collections.len()), (catalog.name.as_str(), catalog.photos().len(), catalog.collections.len()));
        assert_eq!(loaded.photo(1).flag, Flag::Rejected);
        assert_eq!((loaded.photo(2).label.as_str(), loaded.label_names[4].as_str()), ("Green", "Client pick"));
        assert_eq!(loaded.photo(5).settings, catalog.photo(5).settings);

        // One photo, and the view, without the rest.
        let mut edited = catalog.photo(0).clone();
        edited.settings.set(Param::Exposure, 0.75);
        db.write(&WriteBatch { photos: vec![edited], ui: Some(json!({ "module": "develop" })), ..Default::default() }).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.photo(0).settings.get(Param::Exposure), 0.75);
        assert_eq!((loaded.photo(1).flag, loaded.photos().len()), (Flag::Rejected, catalog.photos().len()));
        assert_eq!(db.load_ui().unwrap()["module"], "develop");

        db.delete_photos(&[3]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert!(!loaded.contains(3) && loaded.collections.iter().all(|c| !c.members.contains(&3)));

        assert_eq!(db.meta("xmp"), None);
        db.set_meta("xmp", "on").unwrap();
        assert_eq!(db.meta("xmp").as_deref(), Some("on"));
        assert!(db.backup_to(Path::new("anywhere")).is_err());
    }

    #[test]
    fn a_new_catalog_is_empty_and_named() {
        let (db, catalog) = Db::create(Path::new("memory"), "Travels").unwrap();
        assert_eq!((catalog.name.as_str(), catalog.photos().len()), ("Travels", 0));
        assert_eq!(db.load().unwrap().unwrap().name, "Travels");
    }

    /// A catalog taken as a document and started again from it is the same catalog: its
    /// photos with their edits, history, snapshots, masks and marks, its collections, the
    /// view, the notes and what was found. Nothing changed, no document; and a map put in
    /// the run is shelved for the next.
    #[test]
    fn a_catalog_starts_again_from_its_snapshot() {
        use crate::imaging::detect::Map;
        use crate::imaging::masks::{MaskSet, tests::three};
        // The catalog's document is compared to the letter below, what was found with it.
        let _alone = masks::alone();
        let path = Path::new("/memory-test/kept.sqlite");
        let mut db = Db::open(path).unwrap();
        assert!(db.take_snapshot().is_none(), "nothing written, nothing to keep");
        let mut catalog = Catalog::sample();
        let masks = MaskSet::of(three());
        {
            let photo = catalog.photo_mut(1);
            photo.flag = Flag::Rejected;
            photo.rating = 4;
            photo.keywords = vec!["ice".into(), "dusk".into()];
            photo.title = "Lagoon".into();
            photo.settings.set(Param::Exposure, 0.75);
            photo.settings.masks = masks;
            photo.record("exposure", "Exposure", "+0.75");
            photo.add_snapshot("Before the crop", photo.settings);
            photo.origin = Origin::File { path: "handed/0123456789abcdef/lagoon.jpg".into() };
            photo.content_hash = Some("ab".repeat(32));
            photo.file_size = Some(123_456);
        }
        catalog.rename_label(4, "Client pick");
        db.save_all(&catalog).unwrap();
        db.write(&WriteBatch { ui: Some(json!({ "module": "develop", "selected": 1 })), ..Default::default() }).unwrap();
        db.set_meta("xmp", "on").unwrap();
        let map = masks::put_map(Map { width: 4, height: 3, data: vec![9; 12] });
        let snapshot = db.take_snapshot().expect("a catalog was written");
        assert!(db.take_snapshot().is_none(), "nothing has changed since");
        let shelved = crate::shelf::get(&maps_folder(path).join(format!("{}.png", map.to_hex()))).expect("the map put in this run is on the shelf");
        assert_eq!(packed(shelved).map(|map| (map.width, map.height)), Some((4, 3)));

        remember(path, snapshot);
        let mut again = Db::open(path).unwrap();
        let loaded = again.load().unwrap().expect("the catalog that was kept");
        assert_eq!(loaded.follows, catalog.follows);
        assert_eq!((loaded.name.as_str(), loaded.photos().len(), loaded.collections.len()), (catalog.name.as_str(), catalog.photos().len(), catalog.collections.len()));
        let (photo, was) = (loaded.photo(1), catalog.photo(1));
        assert_eq!((photo.flag, photo.rating, photo.title.as_str(), &photo.keywords), (Flag::Rejected, 4, "Lagoon", &was.keywords));
        assert!(photo.settings == was.settings && photo.settings.masks == masks && !masks.is_none());
        assert_eq!((photo.history.len(), photo.history_cursor, photo.snapshots.len()), (was.history.len(), was.history_cursor, 1));
        assert!(matches!(&photo.origin, Origin::File { path } if path.ends_with("lagoon.jpg")));
        assert_eq!((photo.content_hash.as_deref(), photo.file_size), (was.content_hash.as_deref(), Some(123_456)));
        assert_eq!(loaded.label_names[4], "Client pick");
        assert_eq!(loaded.collections.iter().map(|c| c.members.len()).sum::<usize>(), catalog.collections.iter().map(|c| c.members.len()).sum::<usize>());
        assert_eq!((again.load_ui().unwrap()["module"].as_str(), again.meta("xmp").as_deref()), (Some("develop"), Some("on")));
        // The same document again, to the letter: nothing was lost or made up on the way.
        again.changed.store(true, Ordering::Relaxed);
        assert_eq!(String::from_utf8(again.take_snapshot().unwrap()).unwrap(), db.to_json().to_string());

        // What is no catalog is refused, and one only is handed over for each open.
        remember(path, b"{\"photos\": []}".to_vec());
        assert!(Db::open(path).is_err());
        assert!(Db::open(path).unwrap().load().unwrap().is_none());
    }
}
