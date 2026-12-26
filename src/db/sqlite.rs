//! The catalog in a SQLite file.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OptionalExtension, Transaction, backup::{Backup, StepResult}, params};

use super::*;
use super::catalog_lock::{CatalogLock, canonical_catalog_path};
use crate::catalog::{Flag, Origin, PhotoId};
use crate::smart::Smart;
use crate::imaging::masks::MapId;
#[cfg(test)]
use crate::imaging::grading::{Part, Zone};
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "people.rs"]
mod people;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "similar.rs"]
mod similar;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "transfer.rs"]
mod transfer;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use transfer::{TransferCollection, TransferIndex, TransferPhoto, TransferWrite, revision};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use similar::{SimilarMatches, SimilarityReader};
#[cfg(test)]
use crate::imaging::mixer::{Band, Mix};

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    OpenOrCreate,
    Create,
    Existing,
}

/// Schema migrations in order; migration `n` (1-based) produces schema `n`. Each runs in its own
/// transaction together with the `user_version` bump. Never edit a released migration: add one.
const MIGRATIONS: &[&str] = &[
    // 1: the first catalog schema.
    "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
     CREATE TABLE photos (
         id INTEGER PRIMARY KEY,
         name TEXT NOT NULL,
         folder TEXT NOT NULL,
         captured TEXT NOT NULL,
         captured_at INTEGER NOT NULL,
         origin TEXT NOT NULL,
         sample_index INTEGER,
         path TEXT,
         apple_uuid TEXT UNIQUE,
         exif TEXT NOT NULL,
         settings TEXT NOT NULL,
         rating INTEGER NOT NULL,
         picked INTEGER NOT NULL,
         quick_collection INTEGER NOT NULL,
         keywords TEXT NOT NULL,
         title TEXT NOT NULL,
         caption TEXT NOT NULL,
         history TEXT NOT NULL,
         history_cursor INTEGER NOT NULL,
         import_batch INTEGER NOT NULL
     );
     CREATE TABLE collections (
         id TEXT PRIMARY KEY,
         name TEXT NOT NULL,
         grp TEXT,
         smart TEXT,
         position INTEGER NOT NULL
     );
     CREATE TABLE collection_members (
         collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
         photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
         PRIMARY KEY (collection_id, photo_id)
     );",
    // 2: file size and content hash, for duplicate checks on import.
    "ALTER TABLE photos ADD COLUMN file_size INTEGER;
     ALTER TABLE photos ADD COLUMN content_hash TEXT;
     CREATE INDEX photos_content_hash ON photos (content_hash);",
    // 3: the camera's As-shot white balance, for real Kelvin readouts on RAW files.
    "ALTER TABLE photos ADD COLUMN as_shot_kelvin REAL;
     ALTER TABLE photos ADD COLUMN as_shot_tint REAL;",
    // 4: where the photo's metadata stood against its file's XMP at the last sync.
    "ALTER TABLE photos ADD COLUMN xmp_digest TEXT;
     ALTER TABLE photos ADD COLUMN xmp_stamp TEXT;",
    // 5: the reject flag (beside `picked`) and the colour label's name.
    "ALTER TABLE photos ADD COLUMN rejected INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE photos ADD COLUMN label TEXT NOT NULL DEFAULT '';",
    // 6: named snapshots of a photo's develop settings.
    "ALTER TABLE photos ADD COLUMN snapshots TEXT NOT NULL DEFAULT '[]';",
    // 7: virtual copies: the master whose file a copy shares, and the copy's name.
    "ALTER TABLE photos ADD COLUMN copy_of INTEGER;
     ALTER TABLE photos ADD COLUMN copy_name TEXT NOT NULL DEFAULT '';",
    // 8: collection sets (a collection's parent, and whether it is a set), and when a photo
    // was last changed in Develop, for smart collections. `collections.smart` now holds rules
    // as JSON; the one value it held before ('five-stars') is still read.
    "ALTER TABLE collections ADD COLUMN parent TEXT;
     ALTER TABLE collections ADD COLUMN is_set INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE photos ADD COLUMN edited_at INTEGER;",
    // 9: a proof copy's output profile, rendering intent and paper simulation, as JSON.
    "ALTER TABLE photos ADD COLUMN proof TEXT;",
    // 10: the photo's masks (local adjustments), as JSON: every mask set its settings, history
    // and snapshots refer to, once. NULL for a photo without masks.
    "ALTER TABLE photos ADD COLUMN masks TEXT;",
    // 11: coverage maps for masks (what was found in a photo, and depth maps), each once by
    // the hash of its content, as a greyscale PNG; and what has been found in which source,
    // so nothing is looked for twice. A photo's masks name their maps by id.
    "CREATE TABLE mask_maps (id TEXT PRIMARY KEY, width INTEGER NOT NULL, height INTEGER NOT NULL, png BLOB NOT NULL);
     CREATE TABLE detections (source TEXT NOT NULL, thing TEXT NOT NULL, map TEXT NOT NULL, PRIMARY KEY (source, thing));",
    // 12: editable descriptive XMP and IPTC metadata.
    "ALTER TABLE photos ADD COLUMN descriptive_metadata TEXT NOT NULL DEFAULT '{}';",
    // 13: a local clock reading and its optional UTC offset. Older rows contain a numeric
    // date but lack reliable timezone or source information. Keep that number and never
    // derive data from the display label. Zero was the old sentinel for a missing date.
    "ALTER TABLE photos ADD COLUMN capture_local INTEGER;
     ALTER TABLE photos ADD COLUMN capture_offset INTEGER;
     UPDATE photos SET capture_local = captured_at WHERE captured_at != 0;",
    // 14: a capture-time change not yet written to its sidecar.
    "ALTER TABLE photos ADD COLUMN capture_pending INTEGER NOT NULL DEFAULT 0;",
    // 15: indexed effective GPS, with the unmodified camera reading retained in EXIF.
    "ALTER TABLE photos ADD COLUMN gps_lat REAL;
     ALTER TABLE photos ADD COLUMN gps_lon REAL;
     ALTER TABLE photos ADD COLUMN gps_alt REAL;
     ALTER TABLE photos ADD COLUMN gps_direction REAL;
     ALTER TABLE photos ADD COLUMN gps_origin TEXT;
     ALTER TABLE photos ADD COLUMN gps_pending INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE photos ADD COLUMN gps_overridden INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE photos ADD COLUMN place_suggestion TEXT;
     UPDATE photos SET gps_lat = json_extract(exif, '$.location[0]'),
       gps_lon = json_extract(exif, '$.location[1]'),
       gps_origin = 'file' WHERE json_valid(exif) AND json_type(exif, '$.location') = 'array';
     CREATE INDEX photos_gps ON photos(gps_lat, gps_lon) WHERE gps_lat IS NOT NULL;",
    // 16: each populated coordinate and optional reading exposes its provenance.
    // Location changes replace the fix together, so populated fields share its origin.
    "ALTER TABLE photos ADD COLUMN gps_lat_origin TEXT AS (CASE WHEN gps_lat IS NOT NULL THEN gps_origin END) VIRTUAL;
     ALTER TABLE photos ADD COLUMN gps_lon_origin TEXT AS (CASE WHEN gps_lon IS NOT NULL THEN gps_origin END) VIRTUAL;
     ALTER TABLE photos ADD COLUMN gps_alt_origin TEXT AS (CASE WHEN gps_alt IS NOT NULL THEN gps_origin END) VIRTUAL;
     ALTER TABLE photos ADD COLUMN gps_direction_origin TEXT AS (CASE WHEN gps_direction IS NOT NULL THEN gps_origin END) VIRTUAL;
     UPDATE photos SET gps_alt = json_extract(exif, '$.gps_altitude'), gps_direction = json_extract(exif, '$.gps_direction')
       WHERE gps_origin = 'file' AND gps_overridden = 0 AND json_valid(exif);",
    // 17: local People scans and confirmed names. Deleting a photo removes its faces.
    "CREATE TABLE people_scans (photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE);
     CREATE TABLE people_faces (
        photo INTEGER NOT NULL REFERENCES people_scans(photo) ON DELETE CASCADE,
        ordinal INTEGER NOT NULL, bounds TEXT NOT NULL, embedding BLOB NOT NULL,
        thumbnail BLOB NOT NULL, name TEXT,
        PRIMARY KEY (photo, ordinal)
     );",
    // 18: local similarity features of an original photo. Feature versions can be rebuilt.
    "CREATE TABLE similarity (
         photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
         version INTEGER NOT NULL, vector BLOB NOT NULL, norm REAL NOT NULL,
         horizontal INTEGER NOT NULL, vertical INTEGER NOT NULL, colour BLOB NOT NULL,
         aspect REAL NOT NULL, detail REAL NOT NULL
     );
     CREATE INDEX similarity_version ON similarity(version);
     CREATE TRIGGER similarity_originals_only AFTER UPDATE OF copy_of ON photos
       WHEN NEW.copy_of IS NOT NULL AND OLD.copy_of IS NULL
       BEGIN DELETE FROM similarity WHERE photo = NEW.id; END;",
    // 19: durable photo identities and merge ancestry for split catalogs.
    "CREATE TABLE transfer_photos (
         photo INTEGER PRIMARY KEY REFERENCES photos(id) ON DELETE CASCADE,
         uid TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
         baseline TEXT
     );
     INSERT INTO transfer_photos (photo) SELECT id FROM photos;
     CREATE TRIGGER transfer_photo_identity AFTER INSERT ON photos
       BEGIN INSERT INTO transfer_photos (photo) VALUES (NEW.id); END;
     CREATE TABLE transfer_links (
         uid TEXT PRIMARY KEY,
         photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE
     );
     CREATE TABLE transfer_versions (
         uid TEXT NOT NULL, revision TEXT NOT NULL,
         photo INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
         PRIMARY KEY (uid, revision)
     );
     INSERT INTO meta (key, value) VALUES ('transfer_catalog_uid', lower(hex(randomblob(16))));",
    // 20: incremental publishing records one row per successfully delivered output.
    "CREATE TABLE publish_outputs (
        namespace TEXT NOT NULL, path TEXT NOT NULL, inputs TEXT NOT NULL, sha256 TEXT NOT NULL,
        PRIMARY KEY (namespace, path)
     ) WITHOUT ROWID;",
];

const LOAD_PHOTOS: &str = "SELECT id, name, folder, captured, captured_at, origin, sample_index, path, apple_uuid,
    exif, settings, rating, picked, quick_collection, keywords, title, caption, history, history_cursor,
    import_batch, file_size, content_hash, as_shot_kelvin, as_shot_tint, xmp_digest, xmp_stamp,
    rejected, label, snapshots, copy_of, copy_name, edited_at, proof, masks, descriptive_metadata,
    capture_local, capture_offset, capture_pending, gps_lat, gps_lon, gps_alt, gps_direction, gps_origin, gps_pending, place_suggestion, gps_overridden FROM photos ORDER BY id";
const LOAD_COLLECTIONS: &str = "SELECT id, name, grp, smart, parent, is_set FROM collections ORDER BY position";
const MIGRATION_BACKUP_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct Db {
    conn: Connection,
    path: PathBuf,
    /// Where this catalog stands with the store of coverage maps.
    maps: MapLink,
    // Drop this last so the connection and its WAL have closed before a new writer enters.
    _lock: Option<CatalogLock>,
}

/// A catalog's side of the map store ([`masks::put_map`]): which maps the file holds, and
/// how far through this run's maps and findings its saves have got.
///
/// The rule for what a save writes: every map put and every finding learnt (or forgotten)
/// since this catalog was opened, whether or not a mask uses it yet; and any map the photos
/// being written refer to that the file doesn't hold. So a catalog opened later in a run
/// gets the maps put before it was opened only if its photos refer to them. Nothing is ever
/// taken out again: a map no mask uses any more stays in the file.
#[derive(Default)]
struct MapLink {
    /// The ids of the maps in the file.
    have: HashSet<MapId>,
    /// Mask sets whose maps are known to be in the file.
    settled: HashSet<MaskSet>,
    /// How many of the run's maps and findings have been written.
    put: usize,
    learned: usize,
    /// The number the store knows this catalog's reader by, while it is open.
    loader: Option<u64>,
    /// The maps the last save wrote.
    #[cfg(test)]
    wrote: Vec<MapId>,
}

impl Drop for MapLink {
    fn drop(&mut self) {
        if let Some(number) = self.loader.take() {
            masks::close_loader(number);
        }
    }
}

/// What a save has done about maps, to be noted once it has been committed.
#[derive(Default)]
struct MapsWritten {
    maps: Vec<MapId>,
    settled: Vec<MaskSet>,
    put: usize,
    learned: usize,
}

impl Db {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn check_catalog_name(path: &Path) -> Result<String, String> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        conn.query_row("SELECT value FROM meta WHERE key = 'name'", [], |r| r.get(0)).map_err(err)
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_path(path, OpenMode::OpenOrCreate)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn open_existing(path: &Path) -> Result<Self, String> {
        Self::open_path(path, OpenMode::Existing)
    }

    fn open_path(path: &Path, mode: OpenMode) -> Result<Self, String> {
        if mode == OpenMode::Existing && !path.is_file() {
            return Err(format!("No catalog file at {}.", path.display()));
        }
        if mode != OpenMode::Existing && let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        }
        let (path, lock) = if path.as_os_str() == ":memory:" {
            (path.to_path_buf(), None)
        } else {
            let path = canonical_catalog_path(path).map_err(|e| format!("Couldn't resolve {}: {e}", path.display()))?;
            let lock = CatalogLock::acquire(&path)?;
            (path, Some(lock))
        };
        if path.try_exists().map_err(err)? {
            if mode == OpenMode::Create {
                return Err(format!("There's already a file at {}. Choose a new catalog filename.", path.display()));
            }
            // Do not open a damaged file for writing. Even closing a writer can checkpoint
            // an existing WAL, which is undesirable when the user needs to preserve it.
            let readonly = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| format!("Couldn't read the catalog at {}: {e}", path.display()))?;
            readonly.busy_timeout(std::time::Duration::from_secs(2)).map_err(err)?;
            if mode == OpenMode::Existing {
                readonly.query_row("SELECT value FROM meta WHERE key = 'name'", [], |r| r.get::<_, String>(0))
                    .map_err(|e| format!("{} is not a Laika catalog. {e}", path.display()))?;
            }
            quick_check(&readonly).map_err(|e| format!("{} failed SQLite's catalog check: {e}. Laika didn't rewrite the catalog. Keep this file and open a copy of a known-good backup.", path.display()))?;
        }
        let flags = if mode == OpenMode::Existing {
            rusqlite::OpenFlags::default() - rusqlite::OpenFlags::SQLITE_OPEN_CREATE
        } else {
            rusqlite::OpenFlags::default()
        };
        let conn = Connection::open_with_flags(&path, flags)
            .map_err(|e| format!("Couldn't open the catalog at {}: {e}", path.display()))?;
        // Other SQLite readers may still hold locks even when we're the only Laika writer.
        conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(err)?;
        let mut db = Self { conn, path, maps: MapLink::default(), _lock: lock };
        db.migrate()?;
        db.check_schema()?;
        db.link_maps()?;
        let schema: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
        log::info!("Opened catalog schema {schema}");
        Ok(db)
    }

    /// Take stock of the maps this file holds, start counting the run's maps from here, and
    /// let the map store read from this file: one map at a time, when one is asked for that
    /// isn't in memory.
    fn link_maps(&mut self) -> Result<(), String> {
        self.maps.have = {
            let mut stmt = self.conn.prepare("SELECT id FROM mask_maps").map_err(err)?;
            let ids = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
            ids.filter_map(|id| MapId::from_hex(&id.ok()?)).collect()
        };
        self.maps.settled.clear();
        if self.maps.loader.is_some() || self.path.as_os_str() == ":memory:" {
            return Ok(());
        }
        (self.maps.put, self.maps.learned) = masks::mark();
        let file = self.path.clone();
        // A connection of its own each time, so nothing stays open on the file between reads
        // and any thread may ask.
        self.maps.loader = Some(masks::open_loader(std::sync::Arc::new(move |id| {
            let conn = Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
            conn.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
            conn.query_row("SELECT width, height, png FROM mask_maps WHERE id = ?1", [id.to_hex()], |r| {
                Ok(masks::Packed { width: r.get(0)?, height: r.get(1)?, png: std::sync::Arc::new(r.get(2)?) })
            })
            .ok()
        })));
        Ok(())
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        let mut db = Self { conn: Connection::open_in_memory().unwrap(), path: PathBuf::from(":memory:"), maps: MapLink::default(), _lock: None };
        db.migrate().unwrap();
        db
    }

    fn check_schema(&self) -> Result<(), String> {
        for sql in [
            "SELECT key, value FROM meta",
            LOAD_PHOTOS,
            LOAD_COLLECTIONS,
            "SELECT collection_id, photo_id FROM collection_members",
            "SELECT id, width, height, png FROM mask_maps",
            "SELECT source, thing, map FROM detections",
        ] {
            self.conn.prepare(sql).map_err(|error| format!("{} has an incomplete catalog schema: {error}", self.display_name()))?;
        }
        Ok(())
    }

    fn migrate(&mut self) -> Result<(), String> {
        self.migrate_with(MIGRATIONS)
    }

    fn migrate_with(&mut self, migrations: &[&str]) -> Result<(), String> {
        let latest = migrations.len() as i64;
        let version: i64 = self.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
        // Check before changing anything, so a newer or foreign file is left exactly as it was.
        if version > latest {
            return Err(format!(
                "{} was made by a newer Laika (schema {version}); this version reads up to schema {latest}.",
                self.display_name()
            ));
        }
        if version == 0 {
            let tables: i64 = self
                .conn
                .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |r| r.get(0))
                .map_err(err)?;
            if tables > 0 {
                return Err(format!("{} isn't a Laika catalog.", self.display_name()));
            }
        } else if version < 0 || !has_catalog_tables(&self.conn)? {
            return Err(format!("{} isn't a Laika catalog.", self.display_name()));
        }
        self.conn
            .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")
            .map_err(err)?;
        if version > 0 && version < latest {
            self.backup(version)?;
        }
        for (index, sql) in migrations.iter().enumerate().skip(version as usize) {
            let tx = self.conn.transaction().map_err(err)?;
            tx.execute_batch(sql).map_err(err)?;
            tx.pragma_update(None, "user_version", index as i64 + 1).map_err(err)?;
            tx.commit().map_err(err)?;
        }
        Ok(())
    }

    /// Copy the catalog aside before upgrading it: `<name>.schema-<version>.backup`.
    fn backup(&self, version: i64) -> Result<(), String> {
        if self.path.as_os_str() == ":memory:" {
            return Ok(());
        }
        let path = migration_backup_path(&self.path, version);
        let mut temp = path.clone().into_os_string();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        temp.push(format!(".tmp-{}-{nonce}", std::process::id()));
        let temp = PathBuf::from(temp);
        let file = std::fs::File::create_new(&temp).map_err(|e| format!("Couldn't reserve the migration backup: {e}"))?;
        drop(file);
        let result = (|| {
            // SQLite's snapshot sees committed WAL pages even when a reader prevents a
            // checkpoint. Only replace the previous backup after the new copy is complete.
            let mut snapshot = Connection::open(&temp).map_err(err)?;
            copy_catalog(&self.conn, &mut snapshot)?;
            quick_check(&snapshot)?;
            snapshot.close().map_err(|(_, e)| err(e))?;
            std::fs::OpenOptions::new().write(true).open(&temp).and_then(|file| file.sync_all()).map_err(err)?;
            std::fs::rename(&temp, &path).map_err(err)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(|e| format!("Couldn't back up the catalog before upgrading it: {e}"))
    }

    fn prune_migration_backups(&self, now: SystemTime) {
        // Only a desktop catalog opened for writing may retire its own backup files. Don't
        // affect anything in the manual Backups directory, another catalog, or a staged copy.
        if self._lock.is_none() {
            return;
        }
        for version in 1..MIGRATIONS.len() as i64 {
            let path = migration_backup_path(&self.path, version);
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let age = meta.modified().ok().and_then(|modified| now.duration_since(modified).ok());
            if !meta.file_type().is_file() || !age.is_some_and(|age| age >= MIGRATION_BACKUP_AGE) {
                continue;
            }
            // A same-named file replaced by the user is not necessarily our backup.
            let is_backup = (|| {
                let conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
                let schema = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).ok()?;
                let has_tables = has_catalog_tables(&conn).ok()?;
                Some(schema == version && has_tables)
            })() == Some(true);
            if is_backup
                && let Err(error) = std::fs::remove_file(&path)
            {
                log::warn!("Could not retire the old schema-{version} catalog backup: {error}");
            }
        }
    }

    fn display_name(&self) -> String {
        self.path.file_name().map_or_else(|| "The catalog".into(), |n| n.to_string_lossy().into_owned())
    }

    /// Create a new, empty catalog at `path`. Fails if a catalog already exists there.
    pub fn create(path: &Path, name: &str) -> Result<(Self, Catalog), String> {
        let mut db = Self::open_path(path, OpenMode::Create)?;
        let catalog = Catalog::new(name, Vec::new(), Vec::new(), 1);
        db.save_all(&catalog)?;
        Ok((db, catalog))
    }

    /// App state that should survive a relaunch (selection, view, source…), as JSON.
    pub fn load_ui(&self) -> Option<Value> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = 'ui'", [], |r| r.get::<_, String>(0))
            .ok()
            .map(|text| parse(&text))
    }


    /// Load the catalog, or `None` if this database has never held one.
    pub fn load(&self) -> Result<Option<Catalog>, String> {
        self.load_at(&self.path)
    }

    fn load_at(&self, catalog_path: &Path) -> Result<Option<Catalog>, String> {
        let name: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'name'", [], |r| r.get(0))
            .optional()
            .map_err(err)?;
        let Some(name) = name else { return Ok(None) };
        let next_batch: usize = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'next_batch'", [], |r| r.get::<_, String>(0))
            .optional()
            .map_err(err)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);

        // What has been found in which source: small, and wanted before any mask is made.
        {
            let mut stmt = self.conn.prepare("SELECT source, thing, map FROM detections").map_err(err)?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(err)?;
            for (source, thing, map) in rows.flatten() {
                if let Some(id) = MapId::from_hex(&map) {
                    masks::recall_map(&source, &thing, id);
                }
            }
        }

        let mut stmt = self.conn.prepare(LOAD_PHOTOS).map_err(err)?;
        let photos = stmt
            .query_map([], |r| {
                // The row's mask sets first: its settings, history and snapshots name them.
                if let Some(stored) = r.get::<_, Option<String>>(33)? {
                    masks::restore(&parse(&stored));
                }
                let origin_kind: String = r.get(5)?;
                let path: Option<String> = r.get(7)?;
                let origin = match origin_kind.as_str() {
                    "apple-photos" => Origin::ApplePhotos {
                        uuid: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                        path: super::resolve_original(catalog_path, path.unwrap_or_default()),
                    },
                    "file" => Origin::File { path: super::resolve_original(catalog_path, path.unwrap_or_default()) },
                    _ => Origin::Sample(r.get::<_, Option<i64>>(6)?.unwrap_or(0) as usize),
                };
                let settings = parse(&r.get::<_, String>(10)?);
                let capture_local: Option<i64> = r.get(35)?;
                let capture_offset: Option<i32> = r.get(36)?;
                let metadata = parse(&r.get::<_, String>(34)?);
                Ok(Photo {
                    id: r.get::<_, i64>(0)? as PhotoId,
                    name: r.get(1)?,
                    folder: r.get(2)?,
                    captured: r.get(3)?,
                    captured_at: r.get(4)?,
                    capture_time: capture_local.and_then(|seconds| crate::capture_time::CaptureTime::from_local_seconds(seconds, capture_offset)),
                    origin,
                    exif: exif_from_json(&r.get::<_, String>(9)?),
                    settings: settings_from_json(&settings),
                    before_settings: before_settings_from_json(&settings),
                    rating: r.get::<_, i64>(11)?.clamp(0, 5) as u8,
                    flag: match (r.get::<_, bool>(12)?, r.get::<_, bool>(26)?) {
                        (_, true) => Flag::Rejected,
                        (true, false) => Flag::Picked,
                        _ => Flag::Unflagged,
                    },
                    label: r.get(27)?,
                    quick_collection: r.get(13)?,
                    keywords: serde_json::from_str(&r.get::<_, String>(14)?).unwrap_or_default(),
                    title: r.get(15)?,
                    caption: r.get(16)?,
                    details: crate::photo_metadata::Values::from_json(&metadata),
                    plugin_fields: crate::photo_metadata::read_plugin_fields(&metadata),
                    clip_edit: crate::video::Edit::from_json(&metadata["$clip"]),
                    history: history_from_json(&r.get::<_, String>(17)?),
                    history_cursor: r.get::<_, i64>(18)? as usize,
                    history_limit: 0,
                    snapshots: snapshots_from_json(&r.get::<_, String>(28)?),
                    import_batch: r.get::<_, i64>(19)? as usize,
                    file_size: r.get::<_, Option<i64>>(20)?.map(|v| v as u64),
                    content_hash: r.get(21)?,
                    as_shot: match (r.get::<_, Option<f64>>(22)?, r.get::<_, Option<f64>>(23)?) {
                        (Some(k), Some(t)) => Some((k as f32, t as f32)),
                        // Sample scenes from before schema 3.
                        _ if origin_kind == "sample" => Some(crate::catalog::SAMPLE_WHITE),
                        _ => None,
                    },
                    place_suggestion: r.get::<_, Option<String>>(44)?.as_deref()
                        .and_then(|text| crate::places::Suggestion::from_json(&parse(text))).map(Box::new),
                    people: Vec::new(),
                    location_edit: {
                        let origin: Option<String> = r.get(42)?;
                        let lat: Option<f64> = r.get(38)?;
                        let lon: Option<f64> = r.get(39)?;
                        let altitude = r.get(40)?;
                        let direction = r.get(41)?;
                        let overridden: bool = r.get(45)?;
                        origin.as_deref().filter(|_| overridden).and_then(crate::geo::Provenance::parse)
                            .map(|source| crate::geo::Location {
                                gps: lat.zip(lon).and_then(|(lat, lon)| crate::geo::Gps::new(lat, lon))
                                    .map(|gps| gps.with_details(altitude, direction)),
                                source,
                            })
                    },
                    xmp: crate::metadata::Sync { digest: r.get(24)?, stamp: r.get(25)?, capture_pending: r.get(37)?, location_pending: r.get(43)?, ..Default::default() },
                    copy_of: r.get::<_, Option<i64>>(29)?.map(|id| id as PhotoId),
                    copy_name: r.get(30)?,
                    edited_at: r.get(31)?,
                    proof: r
                        .get::<_, Option<String>>(32)?
                        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                        .and_then(|stored| crate::catalog::ProofSetup::from_json(&stored)),
                })
            })
            .map_err(err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;

        let mut collections = Vec::new();
        let mut stmt = self
            .conn
            .prepare(LOAD_COLLECTIONS)
            .map_err(err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            })
            .map_err(err)?;
        for row in rows {
            let (id, name, group, smart, parent, set) = row.map_err(err)?;
            let mut members_stmt = self
                .conn
                .prepare_cached("SELECT photo_id FROM collection_members WHERE collection_id = ?1")
                .map_err(err)?;
            let members = members_stmt
                .query_map([&id], |r| Ok(r.get::<_, i64>(0)? as PhotoId))
                .map_err(err)?
                .collect::<Result<_, _>>()
                .map_err(err)?;
            collections.push(Collection {
                id,
                name,
                group,
                parent,
                set,
                smart: smart.as_deref().and_then(Smart::from_stored),
                members,
            });
        }

        let mut catalog = Catalog::new(super::catalog_title(&name), photos, collections, next_batch);
        if let Some(next) = self.meta("next_collection_id").and_then(|value| value.parse().ok()) {
            catalog.next_collection_id = catalog.next_collection_id.max(next);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.load_people_names(&mut catalog)?;
        // A set that has gone leaves its collections at the top; a target that has gone is forgotten.
        let ids: std::collections::HashSet<String> = catalog.collections.iter().filter(|c| c.set).map(|c| c.id.clone()).collect();
        for collection in &mut catalog.collections {
            if collection.parent.as_ref().is_some_and(|p| !ids.contains(p) || *p == collection.id) {
                collection.parent = None;
            }
        }
        catalog.target = self.meta("target_collection").filter(|id| catalog.collection(id).is_some_and(|c| c.takes_photos()));
        if let Some(folders) = self.meta("shown_folders").and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok()) {
            catalog.shown_folders = folders.into_iter().collect();
        }
        catalog.subfolders = self.meta("show_subfolders").as_deref() != Some("false");
        catalog.follows = self.meta("photos_library").and_then(|text| followed_from_json(&parse(&text)));
        if let Some(stored) = self.meta("keyword_book") {
            catalog.keyword_book = crate::keywords::KeywordBook::from_json(&parse(&stored));
        }
        if let Some(stored) = self.meta("stacks") {
            catalog.stacks = crate::stacks::Stacks::from_json(&parse(&stored), |id| catalog.contains(id));
        }
        if let Some(stored) = self.meta("saved_places") {
            catalog.saved_places = crate::places::load_list(&parse(&stored));
        }
        if let Some(stored) = self.meta("albums") {
            catalog.albums = crate::album::Albums::from_json(&parse(&stored));
        }
        if let Some(stored) = self.meta("timeline_events") {
            let mut events = crate::timeline::EventSettings::from_json(&parse(&stored));
            events.keep(|id| catalog.contains(id));
            catalog.timeline_events = events;
        }
        if let Some(names) = self.meta("label_names").and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
            && let Ok(names) = <[String; 5]>::try_from(names)
        {
            catalog.label_names = names;
        }
        catalog.settings = crate::settings::CatalogSettings::from_meta(
            self.meta(crate::settings::CATALOG_META_KEY),
        );
        // Clamp anything an older or damaged row could carry.
        let ids: Vec<PhotoId> = catalog.photos().iter().map(|p| p.id).collect();
        for id in ids {
            let photo = catalog.photo_mut(id);
            photo.history_cursor = photo.history_cursor.min(photo.history.len().saturating_sub(1));
            // A virtual copy uses its master's file (an Apple Photos copy is stored without
            // the library's id, which only one row may hold). One whose master is gone, or is
            // itself a copy, stands on its own.
            if let Some(master) = photo.copy_of {
                let origin = catalog.contains(master).then(|| catalog.photo(master)).filter(|m| m.copy_of.is_none()).map(|m| m.origin.clone());
                let photo = catalog.photo_mut(id);
                match origin {
                    Some(origin) => photo.origin = origin,
                    None => {
                        photo.copy_of = None;
                        photo.copy_name.clear();
                    }
                }
            }
        }
        // An album follows its collection, whose rows may have changed without it.
        catalog.reconcile_albums();
        self.prune_migration_backups(SystemTime::now());
        Ok(Some(catalog))
    }

    /// Write the whole catalog. Used when a catalog is created.
    pub fn save_all(&mut self, catalog: &Catalog) -> Result<(), String> {
        self.write(&WriteBatch {
            photos: catalog.photos().to_vec(),
            meta: Some(CatalogMeta::of(catalog)),
            ui: None,
            ..Default::default()
        })
    }

    /// Write the given photos, plus catalog-level state when `catalog_changed`.
    #[cfg(test)]
    pub fn save(&mut self, catalog: &Catalog, photos: &[PhotoId], catalog_changed: bool) -> Result<(), String> {
        self.write(&WriteBatch {
            photos: photos.iter().filter(|id| catalog.contains(**id)).map(|id| catalog.photo(*id).clone()).collect(),
            meta: catalog_changed.then(|| CatalogMeta::of(catalog)),
            ui: None,
            ..Default::default()
        })
    }

    /// Apply one batch in a single transaction: all of it lands, or none of it does.
    pub fn write(&mut self, batch: &WriteBatch) -> Result<(), String> {
        self.write_with(batch, |_| Ok(()))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn write_lightroom_import(&mut self, batch: &WriteBatch, links: &str) -> Result<(), String> {
        self.write_with(batch, |tx| {
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('lightroom_imports', ?1)", [links]).map_err(err)?;
            Ok(())
        })
    }

    fn write_with(&mut self, batch: &WriteBatch, extra: impl FnOnce(&Transaction) -> Result<(), String>) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        delete_photo_rows(&tx, &batch.deleted)?;
        write_photos(&tx, &batch.photos, &self.path)?;
        if let Some(meta) = &batch.meta {
            write_meta(&tx, &meta.name, meta.next_batch, &meta.label_names)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('next_collection_id', ?1)",
                [meta.next_collection_id.to_string()]).map_err(err)?;
            if let Some(settings) = meta.settings.to_meta() {
                tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                    params![crate::settings::CATALOG_META_KEY, settings]).map_err(err)?;
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if meta.settings.override_value(&crate::settings::PEOPLE_ENABLED) != Some(true) {
                people::clear(&tx)?;
            }
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('shown_folders', ?1)", [Value::from(meta.shown_folders.clone()).to_string()])
                .map_err(err)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('show_subfolders', ?1)", [meta.subfolders.to_string()]).map_err(err)?;
            match &meta.follows {
                Some(followed) => tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('photos_library', ?1)", [followed_to_json(followed).to_string()]).map_err(err)?,
                None => tx.execute("DELETE FROM meta WHERE key = 'photos_library'", []).map_err(err)?,
            };
            match &meta.target {
                Some(id) => tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('target_collection', ?1)", [id]).map_err(err)?,
                None => tx.execute("DELETE FROM meta WHERE key = 'target_collection'", []).map_err(err)?,
            };
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('stacks', ?1)", [meta.stacks.to_json().to_string()]).map_err(err)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('saved_places', ?1)",
                [crate::places::save_list(&meta.saved_places).to_string()]).map_err(err)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('timeline_events', ?1)",
                [meta.timeline_events.to_json().to_string()]).map_err(err)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('keyword_book', ?1)", [meta.keyword_book.to_json().to_string()]).map_err(err)?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('albums', ?1)", [meta.albums.to_json().to_string()]).map_err(err)?;
            write_collections(&tx, &meta.collections)?;
        }
        if let Some(ui) = &batch.ui {
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('ui', ?1)", [ui.to_string()]).map_err(err)?;
        }
        extra(&tx)?;
        let written = write_maps(&tx, &batch.photos, &self.maps)?;
        tx.commit().map_err(err)?;
        self.maps.note(written);
        Ok(())
    }

    /// IDs in a latitude/longitude rectangle, including rectangles crossing the antimeridian.
    #[allow(dead_code)]
    pub(crate) fn photos_in_bounds(&self, south: f64, west: f64, north: f64, east: f64) -> Result<Vec<PhotoId>, String> {
        let mut query = self.conn.prepare_cached(
            "SELECT id FROM photos WHERE gps_lat BETWEEN ?1 AND ?3 AND
             ((?2 <= ?4 AND gps_lon BETWEEN ?2 AND ?4) OR (?2 > ?4 AND (gps_lon >= ?2 OR gps_lon <= ?4)))
             ORDER BY id",
        ).map_err(err)?;
        query.query_map(params![south, west, north, east], |row| row.get::<_, i64>(0).map(|id| id as PhotoId))
            .map_err(err)?.collect::<Result<_, _>>().map_err(err)
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
    }

    pub(crate) fn schema_version(&self) -> Option<i64> {
        self.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).ok()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", [key, value])
            .map(|_| ())
            .map_err(err)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn meta_or_insert(&self, key: &str, value: &str) -> Result<String, String> {
        self.conn.execute("INSERT OR IGNORE INTO meta (key, value) VALUES (?1, ?2)", [key, value])
            .map_err(err)?;
        self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get(0))
            .map_err(err)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn publish_outputs(&self, namespace: &str) -> Result<Vec<(String, String, String)>, String> {
        let mut query = self.conn.prepare_cached(
            "SELECT path, inputs, sha256 FROM publish_outputs WHERE namespace = ?1"
        ).map_err(err)?;
        query.query_map([namespace], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(err)?.collect::<Result<_, _>>().map_err(err)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn record_publish(&self, namespace: &str, path: &str, inputs: &str, sha256: &str) -> Result<(), String> {
        self.conn.execute(
            "INSERT OR REPLACE INTO publish_outputs (namespace, path, inputs, sha256) VALUES (?1, ?2, ?3, ?4)",
            params![namespace, path, inputs, sha256],
        ).map(|_| ()).map_err(err)
    }

    /// Write a consistent, compacted copy of the catalog to `target` (which must not exist).
    pub fn backup_to(&self, target: &Path) -> Result<(), String> {
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        }
        self.conn
            .execute("VACUUM INTO ?1", [target.to_string_lossy()])
            .map(|_| ())
            .map_err(|e| format!("Backup failed: {e}"))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn backup_photo_count(path: &Path, verify: bool) -> Result<u64, String> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        if verify {
            let check: String = db.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0)).map_err(err)?;
            if check != "ok" {
                return Err(format!("The backup failed SQLite integrity_check. {check}"));
            }
        }
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(err)?;
        let has_name: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key = 'name')", [], |row| row.get(0)).map_err(err)?;
        if version <= 0 || version > MIGRATIONS.len() as i64 || !has_catalog_tables(&db)? || !has_name {
            return Err("That file isn't a catalog backup this version of Laika can open.".into());
        }
        let count: i64 = db.query_row("SELECT count(*) FROM photos", [], |row| row.get(0)).map_err(err)?;
        u64::try_from(count).map_err(err)
    }

    /// Replace this catalog's contents with the backup at `source`, through the open connection,
    /// then bring an older backup up to the current schema.
    pub fn restore_from(&mut self, source: &Path) -> Result<(), String> {
        let staged = Self::staged_backup(source)?;
        copy_catalog(&staged.conn, &mut self.conn).map_err(|e| format!("Restore failed: {e}"))?;
        // The file now holds the backup's maps, not the ones it held a moment ago.
        self.link_maps()
    }

    /// Recover to a new file instead of overwriting an unavailable or damaged catalog.
    pub fn recover_to(source: &Path, destination: &Path) -> Result<(Self, Catalog), String> {
        let staged = Self::staged_backup(source)?;
        let path = canonical_catalog_path(destination).map_err(err)?;
        let ownership = CatalogLock::acquire(&path)?;
        let file = std::fs::File::create_new(&path)
            .map_err(|e| format!("Couldn't create a new recovery catalog at {}: {e}", path.display()))?;
        drop(file);
        let result = (|| {
            let conn = Connection::open(&path).map_err(err)?;
            conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(err)?;
            let mut db = Self { conn, path: path.clone(), maps: MapLink::default(), _lock: None };
            copy_catalog(&staged.conn, &mut db.conn)?;
            db.migrate()?;
            db.link_maps()?;
            let catalog = db.load()?.ok_or_else(|| "The recovery copy doesn't contain a catalog.".to_owned())?;
            Ok((db, catalog))
        })();
        match result {
            Ok((mut db, catalog)) => {
                db._lock = Some(ownership);
                Ok((db, catalog))
            }
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                Err(error)
            }
        }
    }

    fn staged_backup(source: &Path) -> Result<Self, String> {
        let input = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("Couldn't read the backup: {e}"))?;
        // Stage the exact snapshot we'll restore in an SQLite-managed temporary database.
        // A malformed backup or a failed old-schema migration never overwrites the live file.
        let mut staged = Self { conn: Connection::open("").map_err(err)?, path: ":memory:".into(), maps: MapLink::default(), _lock: None };
        copy_catalog(&input, &mut staged.conn).map_err(|e| format!("Couldn't read the backup: {e}"))?;
        quick_check(&staged.conn).map_err(|e| format!("The backup failed SQLite's catalog check: {e}"))?;
        let version: i64 = staged.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
        if version <= 0 || version > MIGRATIONS.len() as i64 || !has_catalog_tables(&staged.conn)? || staged.meta("name").is_none() {
            return Err("That file isn't a backup this version of Laika can restore.".into());
        }
        staged.migrate()?;
        staged.check_schema()?;
        Ok(staged)
    }

    /// Insert new photos in one transaction (used by imports, off the main thread).
    /// Delete photos and their collection memberships, in one transaction.
    #[cfg(test)]
    pub fn delete_photos(&mut self, ids: &[PhotoId]) -> Result<(), String> {
        self.write(&WriteBatch { deleted: ids.to_vec(), ..Default::default() })
    }

    pub fn insert_photos(&mut self, photos: &[Photo]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        write_photos(&tx, photos, &self.path)?;
        let written = write_maps(&tx, photos, &self.maps)?;
        tx.commit().map_err(err)?;
        self.maps.note(written);
        Ok(())
    }

    /// The Apple Photos asset UUIDs already in the catalog.
    #[cfg(test)]
    pub fn apple_uuids(&self) -> Result<std::collections::HashSet<String>, String> {
        let mut stmt = self.conn.prepare("SELECT apple_uuid FROM photos WHERE apple_uuid IS NOT NULL").map_err(err)?;
        let uuids = stmt.query_map([], |r| r.get(0)).map_err(err)?.collect::<Result<_, _>>().map_err(err)?;
        Ok(uuids)
    }
}

fn delete_photo_rows(tx: &rusqlite::Transaction<'_>, ids: &[PhotoId]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut members = tx.prepare("DELETE FROM collection_members WHERE photo_id = ?1").map_err(err)?;
    let mut photos = tx.prepare("DELETE FROM photos WHERE id = ?1").map_err(err)?;
    for &id in ids {
        members.execute([id as i64]).map_err(err)?;
        photos.execute([id as i64]).map_err(err)?;
    }
    Ok(())
}

fn quick_check(conn: &Connection) -> Result<(), String> {
    let check: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0)).map_err(err)?;
    if check == "ok" { Ok(()) } else { Err(check) }
}

fn has_catalog_tables(conn: &Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT count(*) = 4 FROM sqlite_master WHERE type = 'table'
         AND name IN ('meta', 'photos', 'collections', 'collection_members')",
        [],
        |row| row.get(0),
    ).map_err(err)
}

fn migration_backup_path(catalog: &Path, version: i64) -> PathBuf {
    let mut path = catalog.as_os_str().to_os_string();
    path.push(format!(".schema-{version}.backup"));
    PathBuf::from(path)
}

/// Read and write a complete SQLite snapshot in a single step. Busy is a recoverable error
/// for the caller, not an unbounded wait or a partially applied destination.
fn copy_catalog(source: &Connection, destination: &mut Connection) -> Result<(), String> {
    let copy = Backup::new(source, destination).map_err(err)?;
    match copy.step(-1).map_err(err)? {
        StepResult::Done => Ok(()),
        _ => Err("The catalog was busy while copying it. Try again when the other operation finishes.".into()),
    }
}

fn write_meta(tx: &Transaction, name: &str, next_batch: usize, label_names: &[String; 5]) -> Result<(), String> {
    let mut stmt = tx.prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)").map_err(err)?;
    stmt.execute(params!["name", name]).map_err(err)?;
    stmt.execute(params!["label_names", Value::from(label_names.to_vec()).to_string()]).map_err(err)?;
    stmt.execute(params!["next_batch", next_batch.to_string()]).map_err(err)?;
    Ok(())
}

/// Write photo rows, virtual copies first: when a copy and its master swap places, the old
/// master gives up the Photos library id (one row may hold it) before the new one takes it.
fn write_photos(tx: &Transaction, photos: &[Photo], catalog_path: &Path) -> Result<(), String> {
    let (copies, masters): (Vec<&Photo>, Vec<&Photo>) = photos.iter().partition(|p| p.copy_of.is_some());
    for photo in copies.into_iter().chain(masters) {
        write_photo(tx, photo, catalog_path)?;
    }
    Ok(())
}

/// Insert a photo's row, or update it in place. Never `INSERT OR REPLACE`: that deletes the old
/// row first, and the delete cascades to the photo's collection memberships.
fn write_photo(tx: &Transaction, photo: &Photo, catalog_path: &Path) -> Result<(), String> {
    let stored = |path: &Path| super::relative_original(catalog_path, path).to_string_lossy().into_owned();
    let (kind, sample, path, uuid) = match &photo.origin {
        Origin::Sample(i) => ("sample", Some(*i as i64), None, None),
        Origin::File { path } => ("file", None, Some(stored(path)), None),
        Origin::ApplePhotos { uuid, path } => {
            ("apple-photos", None, Some(stored(path)), Some(uuid.clone()))
        }
    };
    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO photos (
                 id, name, folder, captured, captured_at, origin, sample_index, path, apple_uuid,
                 exif, settings, rating, picked, quick_collection, keywords, title, caption,
                 history, history_cursor, import_batch, file_size, content_hash, as_shot_kelvin, as_shot_tint,
                 xmp_digest, xmp_stamp, rejected, label, snapshots, copy_of, copy_name, edited_at, proof, masks, descriptive_metadata,
                 capture_local, capture_offset, capture_pending, gps_lat, gps_lon, gps_alt, gps_direction, gps_origin, gps_pending, place_suggestion, gps_overridden)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                     ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41, ?42, ?43, ?44, ?45, ?46)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name, folder = excluded.folder, captured = excluded.captured,
                 captured_at = excluded.captured_at, origin = excluded.origin,
                 sample_index = excluded.sample_index, path = excluded.path, apple_uuid = excluded.apple_uuid,
                 exif = excluded.exif, settings = excluded.settings, rating = excluded.rating,
                 picked = excluded.picked, quick_collection = excluded.quick_collection,
                 keywords = excluded.keywords, title = excluded.title, caption = excluded.caption,
                 history = excluded.history, history_cursor = excluded.history_cursor,
                 import_batch = excluded.import_batch, file_size = excluded.file_size,
                 content_hash = excluded.content_hash, as_shot_kelvin = excluded.as_shot_kelvin,
                 as_shot_tint = excluded.as_shot_tint, xmp_digest = excluded.xmp_digest,
                 xmp_stamp = excluded.xmp_stamp, rejected = excluded.rejected, label = excluded.label,
                 snapshots = excluded.snapshots, copy_of = excluded.copy_of, copy_name = excluded.copy_name,
                 edited_at = excluded.edited_at, proof = excluded.proof, masks = excluded.masks,
                 descriptive_metadata = excluded.descriptive_metadata, capture_local = excluded.capture_local,
                 capture_offset = excluded.capture_offset, capture_pending = excluded.capture_pending,
                 gps_lat = excluded.gps_lat, gps_lon = excluded.gps_lon, gps_alt = excluded.gps_alt,
                 gps_direction = excluded.gps_direction, gps_origin = excluded.gps_origin, gps_pending = excluded.gps_pending,
                 place_suggestion = excluded.place_suggestion, gps_overridden = excluded.gps_overridden",
        )
        .map_err(err)?;
    let gps = photo.gps();
    stmt.execute(params![
        photo.id as i64,
        photo.name,
        photo.folder,
        photo.captured,
        photo.captured_at,
        kind,
        sample,
        path,
        // The Photos library id is unique per row: a virtual copy takes its master's on load.
        // A row loaded without one has none to claim.
        if photo.copy_of.is_some() { None } else { uuid.filter(|u| !u.is_empty()) },
        exif_to_json(&photo.exif).to_string(),
        photo_settings_to_json(photo).to_string(),
        photo.rating as i64,
        photo.picked(),
        photo.quick_collection,
        Value::from(photo.keywords.clone()).to_string(),
        photo.title,
        photo.caption,
        history_to_json(&photo.history).to_string(),
        photo.history_cursor as i64,
        photo.import_batch as i64,
        photo.file_size.map(|v| v as i64),
        photo.content_hash,
        photo.as_shot.map(|w| w.0 as f64),
        photo.as_shot.map(|w| w.1 as f64),
        photo.xmp.digest,
        photo.xmp.stamp,
        photo.rejected(),
        photo.label,
        snapshots_to_json(&photo.snapshots).to_string(),
        photo.copy_of.map(|id| id as i64),
        photo.copy_name,
        photo.edited_at,
        photo.proof.as_ref().map(|proof| proof.to_json().to_string()),
        masks_to_json(photo).map(|stored| stored.to_string()),
        photo.catalog_metadata_json().to_string(),
        photo.capture_time.map(crate::capture_time::CaptureTime::local_seconds),
        photo.capture_time.and_then(crate::capture_time::CaptureTime::offset_seconds),
        photo.xmp.capture_pending,
        gps.map(|at| at.lat),
        gps.map(|at| at.lon),
        gps.and_then(|at| at.altitude),
        gps.and_then(|at| at.direction),
        photo.location_edit.map(|edit| edit.source.id()).or(gps.map(|_| "file")),
        photo.xmp.location_pending,
        photo.place_suggestion.as_ref().map(|names| names.to_json().to_string()),
        photo.location_edit.is_some(),
    ])
    .map_err(err)?;
    Ok(())
}

impl MapLink {
    /// A save has been committed: the file holds what it wrote.
    fn note(&mut self, written: MapsWritten) {
        if self.loader.is_none() {
            return;
        }
        self.have.extend(&written.maps);
        self.settled.extend(written.settled);
        (self.put, self.learned) = (written.put, written.learned);
        #[cfg(test)]
        {
            self.wrote = written.maps;
        }
    }
}

/// The maps and findings a save owes the file (see [`MapLink`] for the rule). A catalog
/// that is only in memory keeps none: the map store is its memory.
fn write_maps(tx: &Transaction, photos: &[Photo], link: &MapLink) -> Result<MapsWritten, String> {
    let mut written = MapsWritten { put: link.put, learned: link.learned, ..Default::default() };
    if link.loader.is_none() {
        return Ok(written);
    }
    let mut insert = tx.prepare_cached("INSERT OR IGNORE INTO mask_maps (id, width, height, png) VALUES (?1, ?2, ?3, ?4)").map_err(err)?;
    let mut write = |id: MapId, packed: Option<masks::Packed>, written: &mut MapsWritten| -> Result<bool, String> {
        if link.have.contains(&id) || written.maps.contains(&id) {
            return Ok(true);
        }
        // A map nobody has any more can't be written; the mask that names it weighs nothing.
        let Some(packed) = packed.or_else(|| masks::packed_outside(id, link.loader)) else { return Ok(false) };
        insert.execute(params![id.to_hex(), packed.width, packed.height, &packed.png[..]]).map_err(err)?;
        written.maps.push(id);
        Ok(true)
    };
    // The maps put in this run since the last save.
    let (put, upto) = masks::put_since(link.put);
    written.put = upto;
    for (id, packed) in put {
        write(id, Some(packed), &mut written)?;
    }
    // The maps these photos' masks refer to, wherever they are from.
    for photo in photos {
        for set in photo_mask_sets(photo) {
            if set.is_none() || link.settled.contains(&set) || written.settled.contains(&set) {
                continue;
            }
            let mut all = true;
            for id in set.get().maps() {
                all &= write(id, None, &mut written)?;
            }
            if all {
                written.settled.push(set);
            }
        }
    }
    // What was found, and what was forgotten, in the order it happened.
    let (learned, upto) = masks::learned_since(link.learned);
    written.learned = upto;
    for (source, thing, map) in learned {
        match map {
            Some(id) => {
                write(id, None, &mut written)?;
                tx.execute("INSERT OR REPLACE INTO detections (source, thing, map) VALUES (?1, ?2, ?3)", params![source, thing, id.to_hex()]).map_err(err)?;
            }
            None => {
                tx.execute("DELETE FROM detections WHERE source = ?1 AND thing = ?2", params![source, thing]).map_err(err)?;
            }
        }
    }
    Ok(written)
}

fn write_collections(tx: &Transaction, collections: &[Collection]) -> Result<(), String> {
    tx.execute("DELETE FROM collection_members", []).map_err(err)?;
    tx.execute("DELETE FROM collections", []).map_err(err)?;
    let mut insert = tx
        .prepare_cached("INSERT INTO collections (id, name, grp, smart, position, parent, is_set) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
        .map_err(err)?;
    // Only members whose photo row exists; a photo still waiting to be written joins next time.
    let mut member = tx
        .prepare_cached(
            "INSERT OR IGNORE INTO collection_members (collection_id, photo_id)
             SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos WHERE id = ?2)",
        )
        .map_err(err)?;
    for (position, c) in collections.iter().enumerate() {
        let smart = c.smart.as_ref().map(Smart::to_stored);
        insert.execute(params![c.id, c.name, c.group, smart, position as i64, c.parent, c.set]).map_err(err)?;
        for &id in &c.members {
            member.execute(params![c.id, id as i64]).map_err(err)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_labels_and_deletions_persist() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        catalog.photo_mut(1).flag = Flag::Rejected;
        catalog.photo_mut(2).label = "Green".into();
        catalog.rename_label(4, "Client pick");
        db.save_all(&catalog).unwrap();
        db.delete_photos(&[3]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.photo(1).flag, Flag::Rejected);
        assert_eq!(loaded.photo(0).flag, catalog.photo(0).flag);
        assert_eq!((loaded.photo(2).label.as_str(), loaded.label_names[4].as_str()), ("Green", "Client pick"));
        assert!(!loaded.contains(3) && loaded.collections.iter().all(|c| !c.members.contains(&3)));
    }

    /// Sets, smart rules, the target collection and a photo's edit date come back.
    #[test]
    fn collection_sets_rules_target_and_edit_dates_round_trip() {
        use crate::smart::{Field, Op, Rule};
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        let set = catalog.create_collection("Trips", None, true, None);
        let inside = catalog.create_collection("Iceland", Some(&set), false, None);
        let rules = Smart {
            match_all: false,
            rules: vec![
                Rule { field: Field::EditDate, op: Op::InLast, value: "7".into() },
                Rule { field: Field::Rating, op: Op::AtLeast, value: "3".into() },
            ],
        };
        let smart = catalog.create_collection("Recent keepers", Some(&set), false, Some(rules.clone()));
        catalog.add_to_collection(&inside, &[2, 5]);
        catalog.target = Some(inside.clone());
        catalog.photo_mut(2).edited_at = Some(1_791_000_000);
        catalog.photo_mut(3).edited_at = None;
        db.save_all(&catalog).unwrap();
        let loaded = db.load().unwrap().unwrap();
        let get = |id: &str| loaded.collection(id).unwrap_or_else(|| panic!("{id} came back"));
        assert!(get(&set).set && get(&set).parent.is_none());
        assert_eq!(get(&inside).parent.as_deref(), Some(set.as_str()));
        assert_eq!(get(&inside).members, [2, 5].into_iter().collect());
        assert_eq!(get(&smart).smart, Some(rules));
        assert_eq!(loaded.target.as_deref(), Some(inside.as_str()));
        assert_eq!((loaded.photo(2).edited_at, loaded.photo(3).edited_at), (Some(1_791_000_000), None));
        // With the set gone from the file, what was in it is found at the top; the target too.
        db.conn.execute("DELETE FROM collections WHERE id = ?1", [&set]).unwrap();
        db.conn.execute("DELETE FROM collections WHERE id = ?1", [&inside]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert!(loaded.collection(&smart).unwrap().parent.is_none() && loaded.target.is_none());
    }

    /// An album's page comes back with its collection, and a photo deleted while the album
    /// wasn't written leaves it on the next load.
    #[test]
    fn albums_persist_with_their_collections() {
        use crate::album::layout::Span;
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        let id = catalog.create_album("Hokkaidō", None, &[3, 1, 2]);
        catalog.add_to_collection(&id, &[5]);
        let album = catalog.albums.get_mut(&id).unwrap();
        album.set_span(3, Span::new(2, 1));
        album.page.title = "Hokkaidō, February".into();
        album.cell_mut(1).unwrap().alt = "Snow on the harbour wall".into();
        db.save_all(&catalog).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.albums, catalog.albums);
        assert_eq!(loaded.collection(&id).unwrap().group.as_deref(), Some(crate::album::GROUP));
        db.delete_photos(&[2]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        let photos: Vec<PhotoId> = loaded.albums.get(&id).unwrap().cells.iter().map(|cell| cell.photo).collect();
        assert_eq!(photos, vec![3, 1, 5]);
    }

    #[test]
    fn catalog_round_trips_through_the_database() {
        let mut db = Db::in_memory();
        assert!(db.load().unwrap().is_none());
        let mut catalog = Catalog::sample();
        let time = crate::capture_time::CaptureTime::parse_metadata("2026-04-17T00:30:00+05:45");
        catalog.photo_mut(4).set_capture_time(time);
        catalog.photo_mut(5).set_capture_time(None);
        catalog.photo_mut(0).settings.bw = true;
        // A crop, also in a history state, so revert brings it back.
        let crop = crate::imaging::Crop { left: 0.1, top: 0.05, right: 0.8, bottom: 0.9, angle: -3.5 };
        catalog.photo_mut(1).settings.crop = crop;
        catalog.photo_mut(1).record("crop", "Crop", "");
        catalog.photo_mut(4).keywords.push("ice".into());
        catalog.photo_mut(4).title = "Jökulsárlón".into();
        db.save_all(&catalog).unwrap();

        let loaded = db.load().unwrap().expect("catalog saved");
        assert_eq!(loaded.name, catalog.name);
        assert_eq!(loaded.len(), catalog.len());
        for original in catalog.photos() {
            let p = loaded.photo(original.id);
            assert_eq!(p.capture_time, original.capture_time, "{}", p.name);
            assert_eq!(p.settings, original.settings, "{}", p.name);
            assert_eq!(p.history.len(), original.history.len());
            assert_eq!(p.history[0].settings, original.history[0].settings);
            assert_eq!((p.rating, p.flag, p.quick_collection), (original.rating, original.flag, original.quick_collection));
            assert_eq!(p.label, original.label);
            assert_eq!(p.keywords, original.keywords);
            assert_eq!(p.captured_at, original.captured_at);
        }
        assert_eq!(loaded.photo(4).title, "Jökulsárlón");
        assert_eq!(loaded.collections.len(), 3);
        assert_eq!(loaded.collections[0].members.len(), 5);
        assert_eq!(loaded.collections[2].smart, Some(Smart::five_stars()));
        assert!(loaded.collections.iter().all(|c| c.parent.is_none() && !c.set) && loaded.target.is_none());
    }

    #[test]
    fn saving_a_photo_updates_only_that_row() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        db.save_all(&catalog).unwrap();
        catalog.photo_mut(7).set_param(Param::Exposure, 1.25);
        catalog.photo_mut(7).rating = 5;
        db.save(&catalog, &[7], false).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.photo(7).settings.get(Param::Exposure), 1.25);
        assert_eq!(loaded.photo(7).rating, 5);
        assert_eq!(loaded.photo(7).history[0].label, "Exposure");
    }

    /// Saving a photo on its own (a rating, an edit, an XMP stamp), without the catalog's
    /// collections in the batch, leaves it in every collection it belongs to.
    #[test]
    fn saving_a_photo_keeps_its_collection_memberships() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        db.save_all(&catalog).unwrap();
        let members = catalog.collections[0].members.clone();
        let id = *members.iter().next().expect("a member");
        catalog.photo_mut(id).rating = 4;
        db.save(&catalog, &[id], false).unwrap();
        db.insert_photos(&[catalog.photo(id).clone()]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.photo(id).rating, 4);
        assert_eq!(loaded.collections[0].members, members);
        assert_eq!(loaded.len(), catalog.len());
    }

    /// A virtual copy and its Apple Photos master swap places in one batch, written in either
    /// order: the library id moves to the new master and neither row leaves its collections.
    #[test]
    fn swapping_a_copy_with_its_master_keeps_both_rows_and_their_memberships() {
        for promoted_first in [true, false] {
            let mut db = Db::in_memory();
            let mut catalog = Catalog::sample();
            let mut apple = catalog.photo(0).clone();
            apple.id = 100;
            apple.origin = Origin::ApplePhotos { uuid: "ABC-123".into(), path: "/Lib/originals/A/x.heic".into() };
            catalog.add_photos([apple]);
            let copy = catalog.virtual_copy(100);
            catalog.collections[0].members.extend([100, copy]);
            let members = catalog.collections[0].members.clone();
            db.save_all(&catalog).unwrap();

            catalog.set_copy_as_master(copy);
            let mut photos = vec![catalog.photo(copy).clone(), catalog.photo(100).clone()];
            if !promoted_first {
                photos.reverse();
            }
            db.write(&WriteBatch { photos, ..Default::default() }).unwrap();
            let loaded = db.load().unwrap().unwrap();
            assert_eq!((loaded.photo(copy).copy_of, loaded.photo(100).copy_of), (None, Some(copy)));
            assert!(matches!(&loaded.photo(100).origin, Origin::ApplePhotos { uuid, .. } if uuid == "ABC-123"));
            assert_eq!(db.apple_uuids().unwrap().len(), 1);
            assert_eq!(loaded.collections[0].members, members);
        }
    }

    /// The whole history (past the old 200-step cap), where the photo stands in it, and its
    /// snapshots all come back after a save and load.
    #[test]
    fn long_history_and_snapshots_persist() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        db.save_all(&catalog).unwrap();
        let photo = catalog.photo_mut(2);
        for i in 0..300 {
            photo.settings.set(Param::Exposure, i as f32 / 100.0);
            photo.record(format!("step-{i}"), "Exposure", format!("{i}"));
        }
        photo.add_snapshot("Bright", photo.settings);
        let crop = crate::imaging::Crop { left: 0.2, top: 0.1, right: 0.9, bottom: 0.8, angle: 1.5 };
        let mut cropped = photo.history[250].settings;
        cropped.crop = crop;
        cropped.bw = true;
        // A tone curve in a snapshot and in a history step: amounts, a split, points, the switch.
        cropped.set(Param::CurveDarks, -18.0);
        cropped.curve.set_split(0, 32.0);
        *cropped.curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
        *cropped.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(4, 0), (130, 150), (250, 255)]);
        cropped.curve.enabled = false;
        // And a colour mix: values, and the panel switched off.
        cropped.set(Param::Mix(Mix::Luminance, Band::Blue), -35.0);
        cropped.set(Param::Mix(Mix::Grey, Band::Orange), 12.0);
        cropped.mixer_on = false;
        // And a grade: a zone's colour, Blending away from its default of 50, the panel off.
        cropped.set(Param::Grade(Zone::Shadows, Part::Hue), 222.0);
        cropped.set(Param::Grade(Zone::Shadows, Part::Saturation), 35.0);
        cropped.set(Param::GradeBlending, 80.0);
        cropped.grade_on = false;
        // And the Detail panel: a radius to a tenth, an amount, the panel off.
        cropped.set(Param::SharpenAmount, 70.0);
        cropped.set(Param::SharpenRadius, 1.6);
        cropped.detail_on = false;
        // And lens corrections and a transform: sliders, a chosen lens, hue ranges, Upright
        // with what it worked out and its guides, Constrain Crop, one panel off.
        cropped.set(Param::LensProfileDistortion, 140.0);
        cropped.set(Param::DefringePurple, 6.0);
        cropped.set(Param::PerspRotate, -2.4);
        cropped.set(Param::PerspScale, 92.0);
        cropped.lens = LensSettings { on: false, profile: true, lens: 0xDEAD_BEEF, remove_ca: true, purple_hue: (20.0, 80.0), ..LensSettings::default() };
        cropped.transform.upright = UprightMode::Guided;
        cropped.transform.rectify = Rectify { pitch: 7.5, yaw: -2.0, roll: 0.75, focal: 1.1 };
        cropped.transform.set_guides(&[[-0.5, -0.4, -0.45, 0.4], [0.5, -0.4, 0.42, 0.4]]);
        cropped.transform.constrain = true;
        // And a profile with its amount, the vignette's shape and style, grain, calibration.
        cropped.profile = "teal-amber";
        cropped.set(Param::ProfileAmount, 140.0);
        cropped.set(Param::VignetteFeather, 20.0);
        cropped.set(Param::GrainAmount, 35.0);
        cropped.set(Param::CalRedHue, -18.0);
        cropped.effects.style = VignetteStyle::HighlightPriority;
        cropped.effects.on = false;
        cropped.calibration_on = false;
        photo.add_snapshot("an early crop", cropped);
        photo.history[40].settings.curve = cropped.curve;
        photo.revert_to(120);
        let (steps, settings) = (photo.history.len(), photo.settings);
        db.save(&catalog, &[2], false).unwrap();

        let loaded = db.load().unwrap().unwrap();
        let p = loaded.photo(2);
        assert_eq!((p.history.len(), p.history_cursor), (steps, 120));
        assert_eq!(p.settings, settings);
        assert_eq!(p.history[120].settings, settings);
        assert_eq!((p.history[0].value.as_str(), p.history[299].value.as_str()), ("299", "0"));
        assert_eq!(p.snapshots, catalog.photo(2).snapshots);
        assert_eq!(p.snapshots[0].name, "an early crop");
        assert_eq!(p.snapshots[0].settings.crop, crop);
        assert_eq!(p.snapshots[0].settings.curve.point(Channel::Red).points(), [(4, 0), (130, 150), (250, 255)]);
        assert_eq!(p.history[40].settings.curve, catalog.photo(2).snapshots[0].settings.curve);
        assert_eq!(p.history[41].settings.curve, ToneCurve::default());
        let mixed = p.snapshots[0].settings;
        assert_eq!((mixed.get(Param::Mix(Mix::Luminance, Band::Blue)), mixed.get(Param::Mix(Mix::Grey, Band::Orange))), (-35.0, 12.0));
        assert!(!mixed.mixer_on && p.history[41].settings.mixer_on);
        assert_eq!((mixed.get(Param::Grade(Zone::Shadows, Part::Hue)), mixed.get(Param::GradeBlending)), (222.0, 80.0));
        assert!(!mixed.grade_on && p.history[41].settings.grade_on);
        assert_eq!(p.history[41].settings.get(Param::GradeBlending), 50.0, "Blending rests at 50");
        assert_eq!((mixed.get(Param::SharpenAmount), mixed.get(Param::SharpenRadius)), (70.0, 1.6));
        assert!(!mixed.detail_on && p.history[41].settings.detail_on);
        assert_eq!(p.history[41].settings.get(Param::SharpenRadius), 1.0, "Radius rests at 1.0");
        assert_eq!(mixed, cropped, "lens corrections and the transform come back whole");
        assert_eq!((mixed.get(Param::PerspRotate), mixed.get(Param::PerspScale)), (-2.4, 92.0));
        assert_eq!((mixed.lens.lens, mixed.transform.guides().len(), mixed.transform.rectify.pitch), (0xDEAD_BEEF, 2, 7.5));
        let rested = p.history[41].settings;
        assert_eq!((rested.lens, rested.transform), (LensSettings::default(), TransformSettings::default()));
        assert_eq!((rested.get(Param::LensProfileDistortion), rested.get(Param::PerspScale)), (100.0, 100.0), "both rest at 100");
        assert_eq!((mixed.profile, mixed.get(Param::ProfileAmount), mixed.effects.style), ("teal-amber", 140.0, VignetteStyle::HighlightPriority));
        assert!(!mixed.effects.on && !mixed.calibration_on && rested.effects.on && rested.calibration_on);
        assert_eq!((rested.profile, rested.get(Param::ProfileAmount), rested.get(Param::GrainSize)), (profile::DEFAULT, 100.0, 25.0));
        assert_eq!(settings_from_json(&json!({ "profile": "one from the future" })).profile, profile::DEFAULT);
        // A default curve takes no room in the stored settings.
        assert!(settings_to_json(&Settings::default()).as_object().unwrap().is_empty());
        assert!(loaded.photo(3).snapshots.is_empty());
    }

    /// Virtual copies come back as copies of the same file with their own settings, also for
    /// an Apple Photos original (whose library id only one row can hold).
    #[test]
    fn virtual_copies_persist() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        let mut apple = catalog.photo(0).clone();
        apple.id = 100;
        apple.origin = Origin::ApplePhotos { uuid: "ABC-123".into(), path: "/Lib/originals/A/x.heic".into() };
        catalog.add_photos([apple]);
        let copy = catalog.virtual_copy(100);
        let other = catalog.virtual_copy(3);
        catalog.photo_mut(copy).settings.bw = true;
        catalog.photo_mut(copy).title = "Mono".into();
        // A proof copy keeps its profile, intent and paper simulation.
        let setup = crate::catalog::ProofSetup {
            black_point_compensation: true,
            profile: "Generic CMYK Profile".into(),
            path: "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc".into(),
            intent: crate::imaging::proof::Intent::Relative,
            simulate: true,
        };
        let proof = catalog.proof_copy(3, setup.clone());
        db.save_all(&catalog).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!(loaded.photo(proof).proof.as_ref(), Some(&setup));
        assert_eq!((loaded.photo(proof).copy_of, loaded.photo(proof).copy_name.as_str()), (Some(3), "Generic CMYK Profile"));
        assert!(loaded.photo(other).proof.is_none() && loaded.photo(3).proof.is_none());
        let (c, m) = (loaded.photo(copy), loaded.photo(100));
        assert_eq!((c.copy_of, c.copy_name.as_str(), c.title.as_str()), (Some(100), "Copy 1", "Mono"));
        assert!(c.settings.bw && !m.settings.bw && m.copy_of.is_none());
        assert!(matches!(&c.origin, Origin::ApplePhotos { uuid, path } if uuid == "ABC-123" && path.ends_with("x.heic")));
        assert_eq!(loaded.photo(other).copy_of, Some(3));
        assert_eq!(db.apple_uuids().unwrap().len(), 1);
        // A copy whose master row has gone stands on its own.
        db.delete_photos(&[3]).unwrap();
        let loaded = db.load().unwrap().unwrap();
        assert_eq!((loaded.photo(other).copy_of, loaded.photo(other).copy_name.as_str()), (None, ""));
    }

    #[test]
    fn apple_photos_origins_keep_their_uuid_and_path() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        let mut photo = catalog.photo(0).clone();
        photo.id = 100;
        photo.origin = Origin::ApplePhotos { uuid: "ABC-123".into(), path: "/Lib/originals/A/x.heic".into() };
        catalog.add_photos([photo]);
        db.save_all(&catalog).unwrap();
        assert!(db.apple_uuids().unwrap().contains("ABC-123"));
        let loaded = db.load().unwrap().unwrap();
        match &loaded.photo(100).origin {
            Origin::ApplePhotos { uuid, path } => {
                assert_eq!(uuid, "ABC-123");
                assert_eq!(path, Path::new("/Lib/originals/A/x.heic"));
            }
            _ => panic!("origin lost"),
        }
    }

    /// A frozen schema 1 migration unit test. Released files are tested separately below.
    const V1_FIXTURE: &str = "
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE photos (id INTEGER PRIMARY KEY, name TEXT NOT NULL, folder TEXT NOT NULL,
            captured TEXT NOT NULL, captured_at INTEGER NOT NULL, origin TEXT NOT NULL,
            sample_index INTEGER, path TEXT, apple_uuid TEXT UNIQUE, exif TEXT NOT NULL,
            settings TEXT NOT NULL, rating INTEGER NOT NULL, picked INTEGER NOT NULL,
            quick_collection INTEGER NOT NULL, keywords TEXT NOT NULL, title TEXT NOT NULL,
            caption TEXT NOT NULL, history TEXT NOT NULL, history_cursor INTEGER NOT NULL,
            import_batch INTEGER NOT NULL);
        CREATE TABLE collections (id TEXT PRIMARY KEY, name TEXT NOT NULL, grp TEXT, smart TEXT,
            position INTEGER NOT NULL);
        CREATE TABLE collection_members (
            collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
            photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
            PRIMARY KEY (collection_id, photo_id));
        INSERT INTO meta VALUES ('name', 'Old catalog'), ('next_batch', '2');
        INSERT INTO photos VALUES (7, 'IMG_0001.HEIC', 'Photos Library', 'Sep 28, 2026 · 19:00',
            1790622000, 'apple-photos', NULL, '/Lib/originals/A/1.heic', 'UUID-1',
            '{\"iso\":\"ISO 64\",\"dimensions\":\"4032 × 3024\"}',
            '{\"exposure\":0.5,\"bw\":true}', 4, 1, 0, '[\"ice\"]', 'Lagoon', '',
            '[{\"key\":\"Exposure\",\"label\":\"Exposure\",\"value\":\"+0.50\",\"settings\":{\"exposure\":0.5,\"bw\":true}}]',
            0, 1);
        INSERT INTO collections VALUES ('apple:A', 'Trips', 'Apple Photos', NULL, 0);
        INSERT INTO collection_members VALUES ('apple:A', 7);
        PRAGMA user_version = 1;";

    fn temp_catalog(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-db-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("catalog.sqlite")
    }

    #[test]
    fn opens_a_schema_1_catalog_with_its_data_intact() {
        let path = temp_catalog("v1");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(V1_FIXTURE).unwrap();
        conn.execute("UPDATE photos SET captured = '28 septembre 2026 à 19 h' WHERE id = 7", []).unwrap();
        drop(conn);
        let loaded = Db::open(&path).unwrap().load().unwrap().expect("catalog");
        assert_eq!(loaded.name, "Old catalog");
        assert_eq!(loaded.next_batch, 2);
        let photo = loaded.photo(7);
        assert_eq!(photo.captured, "28 septembre 2026 à 19 h");
        assert_eq!(photo.capture_time.unwrap().local_seconds(), 1_790_622_000);
        assert_eq!(photo.capture_time.unwrap().offset_seconds(), None);
        assert_eq!(photo.settings.get(Param::Exposure), 0.5);
        assert!(photo.settings.bw);
        assert_eq!((photo.rating, photo.picked(), photo.title.as_str()), (4, true, "Lagoon"));
        assert_eq!(photo.keywords, ["ice"]);
        assert_eq!(photo.history[0].label, "Exposure");
        assert!(loaded.collections[0].members.contains(&7));
    }

    #[test]
    fn opens_the_catalog_written_by_the_published_v020_release() {
        let path = temp_catalog("release-v020");
        std::fs::write(&path, include_bytes!("../../tests/fixtures/catalogs/laika-0.2.0.laika")).unwrap();
        let db = Db::open(&path).unwrap();
        let catalog = db.load().unwrap().unwrap();
        assert_eq!(catalog.name, "Laika v0.2.0 compatibility shoot");
        assert_eq!(catalog.len(), 21);
        let original = catalog.photo(2);
        assert_eq!(original.capture_time.unwrap().local_seconds(), original.captured_at);
        assert_eq!(original.capture_time.unwrap().offset_seconds(), None);
        assert_eq!(original.settings.get(Param::Exposure), 0.75);
        assert_eq!(original.rating, 5);
        assert_eq!(original.history[0].key, "fixture-mask");
        let masks = original.settings.masks.get();
        assert_eq!(masks.masks[0].name, "Darken the sky");
        assert_eq!(masks.masks[0].adjust.get(crate::imaging::masks::Local::Exposure), -0.5);
        assert_eq!(original.snapshots[0].name, "Delivered");
        assert_eq!(original.snapshots[0].settings.masks, original.settings.masks);
        let copy = catalog.photo(20);
        assert_eq!((copy.copy_of, copy.copy_name.as_str()), (Some(2), "Alternate"));
        let keepers = catalog.collection("fixture-keepers").unwrap();
        assert_eq!(keepers.members, HashSet::from([2, 20]));
        let smart = catalog.collection("fixture-five-stars").unwrap().smart.as_ref().unwrap();
        assert_eq!(*smart, Smart::five_stars());
        assert!(smart.matches(original, 0, &catalog.label_names));
    }

    #[test]
    fn upgrading_backs_up_first_and_keeps_every_row() {
        let path = temp_catalog("upgrade");
        Connection::open(&path).unwrap().execute_batch(V1_FIXTURE).unwrap();
        let conn = Connection::open(&path).unwrap();
        let mut db = Db { conn, path: path.clone(), maps: MapLink::default(), _lock: None };
        db.migrate_with(MIGRATIONS).unwrap();
        let version: i64 = db.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
        let upgraded = db.load().unwrap().unwrap();
        assert_eq!(upgraded.photo(7).name, "IMG_0001.HEIC");
        assert_eq!(upgraded.photo(7).content_hash, None, "new columns start empty");
        let backup = path.with_file_name("catalog.sqlite.schema-1.backup");
        let saved: i64 = Connection::open(&backup).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, 1, "the backup is the catalog as it was before the upgrade");
    }

    #[test]
    fn migration_backups_age_out_only_after_a_successful_catalog_load() {
        let path = temp_catalog("backup-retention");
        let backup = migration_backup_path(&path, 1);
        let foreign = migration_backup_path(&path, 2);
        let unrelated = path.with_file_name("other.sqlite.schema-1.backup");
        for file in [&backup, &unrelated] {
            Connection::open(file).unwrap().execute_batch(V1_FIXTURE).unwrap();
        }
        std::fs::write(&foreign, b"not a migration backup").unwrap();
        let (db, _) = Db::create(&path, "Current").unwrap();
        let now = SystemTime::now();
        let set_modified = |file: &Path, stamp| {
            std::fs::File::options().write(true).open(file).unwrap().set_modified(stamp).unwrap();
        };
        let recent = now - MIGRATION_BACKUP_AGE + Duration::from_secs(60);
        let old = now - MIGRATION_BACKUP_AGE - Duration::from_secs(60);
        set_modified(&backup, recent);
        db.load().unwrap().unwrap();
        assert!(backup.exists(), "retain a migration backup for at least 30 days");
        for file in [&backup, &foreign, &unrelated] {
            set_modified(file, old);
        }
        drop(db);
        let db = Db::open(&path).unwrap();
        assert!(backup.exists(), "opening the connection alone does not prune");
        db.load().unwrap().unwrap();
        assert!(!backup.exists());
        assert!(foreign.exists() && unrelated.exists());
    }

    #[test]
    fn refuses_newer_catalogs_and_foreign_databases_without_touching_them() {
        let newer = temp_catalog("newer");
        Connection::open(&newer).unwrap().execute_batch(V1_FIXTURE).unwrap();
        Connection::open(&newer).unwrap().execute_batch("PRAGMA user_version = 99;").unwrap();
        let before = std::fs::read(&newer).unwrap();
        let error = Db::open(&newer).err().expect("refused");
        assert!(error.contains("newer Laika"), "{error}");
        assert_eq!(std::fs::read(&newer).unwrap(), before);

        let foreign = temp_catalog("foreign");
        Connection::open(&foreign).unwrap().execute_batch("CREATE TABLE notes (body TEXT);").unwrap();
        let error = Db::open(&foreign).err().expect("refused");
        assert!(error.contains("isn't a Laika catalog"), "{error}");
    }

    #[test]
    fn corrupt_header_is_refused_without_overwriting_the_file() {
        let path = temp_catalog("corrupt-header");
        let bytes = b"Not a SQLite header. These bytes must survive.";
        std::fs::write(&path, bytes).unwrap();
        let error = Db::open(&path).err().expect("refused");
        assert!(error.contains("catalog check") && error.contains("backup"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn live_lock_refuses_a_second_writer_and_stale_marker_does_not() {
        let path = temp_catalog("writer-lock");
        let marker = super::super::catalog_lock::lock_path(&path);
        std::fs::write(&marker, "Laika catalog lock\n4294967295\nprevious-host\n").unwrap();
        let (first, _) = Db::create(&path, "My catalog").expect("the stale marker owns no lock");
        let error = Db::open(&path).err().expect("live session blocks another writer");
        assert!(error.contains("already open"), "{error}");
        drop(first);
        assert!(marker.exists(), "keep the inode across sessions");
        assert!(std::fs::read_to_string(&marker).unwrap().contains(&format!("\n{}\n", std::process::id())));
        assert_eq!(Db::open(&path).unwrap().load().unwrap().unwrap().name, "My catalog");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cannot_acquire_a_second_writer_lock() {
        let path = temp_catalog("writer-alias");
        let (first, _) = Db::create(&path, "The catalog").unwrap();
        let alias = path.with_file_name("alias.sqlite");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(Db::open(&alias).err().unwrap().contains("already open"));
        drop(first);
        assert!(Db::open(&alias).is_ok());
    }

    #[test]
    fn migration_backup_contains_committed_wal_changes_with_a_reader_open() {
        let path = temp_catalog("upgrade-wal");
        let source = Connection::open(&path).unwrap();
        source.execute_batch(V1_FIXTURE).unwrap();
        source.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;").unwrap();
        let reader = Connection::open(&path).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        assert_eq!(reader.query_row("SELECT rating FROM photos WHERE id=7", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        source.execute("UPDATE photos SET rating=5 WHERE id=7", []).unwrap();
        let upgraded = Db::open(&path).unwrap();
        let backup = Connection::open(path.with_file_name("catalog.sqlite.schema-1.backup")).unwrap();
        assert_eq!(backup.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(backup.query_row("SELECT rating FROM photos WHERE id=7", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
        assert_eq!(upgraded.load().unwrap().unwrap().photo(7).rating, 5);
    }

    #[test]
    fn creates_empty_catalogs_and_keeps_ui_state() {
        let path = temp_catalog("create");
        let (db, catalog) = Db::create(&path, "Trips").unwrap();
        assert_eq!(catalog.len(), 0);
        let mut db = db;
        db.write(&WriteBatch { ui: Some(json!({ "selected": 3 })), ..Default::default() }).unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        let loaded = db.load().unwrap().expect("an empty catalog still loads");
        assert_eq!((loaded.name.as_str(), loaded.len()), ("Trips", 0));
        assert_eq!(db.load_ui().unwrap()["selected"], 3);
        assert!(Db::create(&path, "Again").is_err(), "won't overwrite");
    }

    /// The Photos library a catalog follows, and what was taken out of the catalog by hand,
    /// are the catalog's to remember. Letting go of the library is remembered too.
    #[test]
    fn the_followed_photos_library_persists() {
        use crate::catalog::Followed;
        let path = temp_catalog("followed");
        let (mut db, mut catalog) = Db::create(&path, "Everything").unwrap();
        assert_eq!(db.load().unwrap().unwrap().follows, None);
        let followed = Followed { library: "/Users/x/Pictures/Photos Library.photoslibrary".into(), left_out: ["B-2".to_string(), "A-1".to_string()].into() };
        catalog.follows = Some(followed.clone());
        db.save(&catalog, &[], true).unwrap();
        drop(db);
        let mut db = Db::open(&path).unwrap();
        assert_eq!(db.load().unwrap().unwrap().follows, Some(followed));
        catalog.follows = None;
        db.save(&catalog, &[], true).unwrap();
        drop(db);
        assert_eq!(Db::open(&path).unwrap().load().unwrap().unwrap().follows, None);
    }

    #[test]
    fn backups_restore_the_catalog_through_the_open_connection() {
        let path = temp_catalog("backup");
        let (mut db, mut catalog) = Db::create(&path, "Trips").unwrap();
        catalog.add_photos(Catalog::sample().photos()[..3].to_vec());
        db.save_all(&catalog).unwrap();
        let backup = path.with_file_name("Backups").join("Trips 1.laika-backup");
        db.backup_to(&backup).unwrap();

        catalog.photo_mut(1).rating = 1;
        db.save(&catalog, &[1], false).unwrap();
        db.restore_from(&backup).unwrap();
        let restored = db.load().unwrap().unwrap();
        assert_eq!(restored.photo(1).rating, Catalog::sample().photo(1).rating);
        assert_eq!(restored.photos().len(), 3);
        // The same connection keeps working after a restore.
        db.write(&WriteBatch { ui: Some(json!({ "selected": 2 })), ..Default::default() }).unwrap();
        assert_eq!(db.load_ui().unwrap()["selected"], 2);

        let not_a_backup = path.with_file_name("notes.sqlite");
        Connection::open(&not_a_backup).unwrap().execute_batch("CREATE TABLE t (x);").unwrap();
        assert!(db.restore_from(&not_a_backup).is_err());
        let damaged = path.with_file_name("broken-backup.sqlite");
        let broken = Connection::open(&damaged).unwrap();
        broken.execute_batch(V1_FIXTURE).unwrap();
        broken.execute_batch("ALTER TABLE photos DROP COLUMN settings;").unwrap();
        broken.pragma_update(None, "user_version", MIGRATIONS.len() as i64).unwrap();
        drop(broken);
        assert!(db.restore_from(&damaged).is_err(), "a structurally incomplete backup is refused");
        assert_eq!(db.load().unwrap().unwrap().photos().len(), 3);
        assert_eq!(db.load_ui().unwrap()["selected"], 2);
    }

    #[test]
    fn restore_upgrades_an_old_backup_before_replacing_the_live_catalog() {
        let path = temp_catalog("restore-old");
        let (mut db, _) = Db::create(&path, "Current catalog").unwrap();
        let source = path.with_file_name("old.backup");
        Connection::open(&source).unwrap().execute_batch(V1_FIXTURE).unwrap();
        db.restore_from(&source).unwrap();
        let restored = db.load().unwrap().unwrap();
        assert_eq!(restored.name, "Old catalog");
        assert_eq!(restored.photo(7).rating, 4);
        assert_eq!(db.conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(Connection::open(&source).unwrap().query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn recovery_does_not_touch_a_damaged_catalog_or_overwrite_another_file() {
        let damaged = temp_catalog("recovery-copy");
        std::fs::write(&damaged, b"keep the damaged bytes").unwrap();
        let source = damaged.with_file_name("backup.sqlite");
        Connection::open(&source).unwrap().execute_batch(V1_FIXTURE).unwrap();
        assert!(Db::recover_to(&source, &damaged).is_err());
        let fresh = damaged.with_file_name("recovered.sqlite");
        assert!(Db::recover_to(&damaged, &fresh).is_err());
        assert!(!fresh.exists());
        let (db, catalog) = Db::recover_to(&source, &fresh).unwrap();
        assert_eq!(catalog.photo(7).title, "Lagoon");
        assert_eq!(std::fs::read(&damaged).unwrap(), b"keep the damaged bytes");
        assert!(Db::open(&fresh).is_err(), "the recovered copy remains locked");
        drop(db);
        assert_eq!(Db::open(&fresh).unwrap().load().unwrap().unwrap().name, "Old catalog");
    }

    #[test]
    fn a_failed_batch_changes_nothing() {
        let mut db = Db::in_memory();
        let mut catalog = Catalog::sample();
        db.save_all(&catalog).unwrap();
        catalog.photo_mut(0).rating = 1;
        let mut broken = catalog.photo(2).clone();
        broken.name = "x".into();
        db.conn.execute_batch("CREATE TRIGGER no_x BEFORE INSERT ON photos WHEN NEW.name = 'x' BEGIN SELECT RAISE(ABORT, 'refused'); END;").unwrap();
        let batch = WriteBatch { photos: vec![catalog.photo(0).clone(), broken], ..Default::default() };
        assert!(db.write(&batch).is_err());
        assert_eq!(db.load().unwrap().unwrap().photo(0).rating, Catalog::sample().photo(0).rating);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_catalog_opens_and_refuses_writes_with_a_reason() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_catalog("readonly");
        {
            let (mut db, catalog) = Db::create(&path, "Locked").unwrap();
            let mut catalog = catalog;
            catalog.add_photos(Catalog::sample().photos()[..2].to_vec());
            db.save_all(&catalog).unwrap();
            db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        }
        let read_only = std::fs::Permissions::from_mode(0o444);
        std::fs::set_permissions(&path, read_only).unwrap();
        let mut db = Db::open(&path).expect("a read-only catalog still opens");
        let catalog = db.load().unwrap().expect("and its photos load");
        assert_eq!(catalog.photos().len(), 2);
        let error = db.save(&catalog, &[0], false).expect_err("writes fail");
        assert!(error.to_lowercase().contains("readonly") || error.to_lowercase().contains("read-only"), "{error}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn unknown_setting_fields_are_ignored() {
        let s = settings_from_json(&json!({ "exposure": 0.5, "a_future_slider": 12 }));
        assert_eq!(s.get(Param::Exposure), 0.5);
    }

    /// The backlog's check for masks (L26), part 2: a photo whose history has three steps
    /// with different mask sets and a snapshot with a fourth comes back from a database file
    /// with every one of them, each brush stroke stored once.
    #[test]
    fn masks_survive_history_snapshots_and_a_restart() {
        use crate::imaging::masks::tests::{stroke, three};
        use crate::imaging::masks::{Local, Masks, Shape, Stroke};
        use crate::imaging::{DEFAULT_WHITE, Prepared, develop, scene};
        use std::sync::Arc;

        // Four strokes; each state of the photo has one more than the last.
        let strokes: Vec<Arc<Stroke>> = (0..4).map(|i| Arc::new(stroke(0.03, 0.5, [0.35, 0.55 + 0.07 * i as f32], [0.85, 0.57 + 0.07 * i as f32], 40))).collect();
        let state = |count: usize| {
            let mut masks = three();
            masks.masks[2].components[0].shape = Shape::Brush { strokes: strokes[..count].to_vec() };
            masks.masks[0].adjust.set(Local::Exposure, 0.25 * count as f32);
            masks
        };
        let sets: Vec<Masks> = (1..=4).map(state).collect();
        let path = temp_catalog("masks");
        let mut catalog = Catalog::sample();
        {
            let photo = catalog.photo_mut(2);
            photo.clear_history("Import");
            for (i, masks) in sets[..3].iter().enumerate() {
                photo.settings.masks = MaskSet::of(masks.clone());
                photo.settings.set(Param::Exposure, 0.1 * (i + 1) as f32);
                photo.record(format!("mask-{i}"), "Brush", "Mask 3");
            }
            let mut fourth = photo.settings;
            fourth.masks = MaskSet::of(sets[3].clone());
            photo.add_snapshot("Four strokes", fourth);
            photo.before_settings = Some(Arc::new(fourth.with(&[(Param::Exposure, 0.75)])));
            // Back one step in history: the photo stands at the second set.
            photo.history_cursor = 1;
            photo.settings = photo.history[1].settings;
        }
        let saved = catalog.photo(2).clone();
        assert_eq!(saved.history.len(), 4, "three mask steps and the import");
        {
            let mut db = Db::open(&path).unwrap();
            db.save_all(&catalog).unwrap();
        }

        // What the row holds: the settings name their set; the sets are stored once, and the
        // four strokes once between them.
        let raw = Connection::open(&path).unwrap();
        let (settings, history, masks): (String, String, Option<String>) =
            raw.query_row("SELECT settings, history, masks FROM photos WHERE id = 2", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(parse(&settings)["masks"], json!(saved.settings.masks.to_hex()));
        assert!(!history.contains("dabs") && !settings.contains("dabs"));
        let stored = parse(&masks.expect("the row has masks"));
        assert_eq!(stored["sets"].as_object().unwrap().len(), 4);
        let kept = stored["strokes"].as_array().unwrap();
        assert_eq!(kept.len(), 4);
        assert!(kept.iter().all(|stroke| stroke["dabs"].as_array().unwrap().len() == 80));
        assert_eq!(stored.to_string().matches("\"dabs\"").count(), 4);
        // A photo without masks has no masks to store.
        let none: Option<String> = raw.query_row("SELECT masks FROM photos WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert!(none.is_none());
        // This process still knows the sets it saved, which a restarted app would not. So
        // the row is given ids nothing here has seen: they can only resolve through what
        // the row itself stores.
        for masks in &sets {
            let known = MaskSet::of(masks.clone()).to_hex();
            let unseen = format!("{:016x}", u64::from_str_radix(&known, 16).unwrap() ^ 0x5a5a_0000_0000_0000);
            assert!(MaskSet::from_hex(&unseen).is_none());
            raw.execute(
                "UPDATE photos SET masks = replace(masks, ?1, ?2), settings = replace(settings, ?1, ?2),
                     history = replace(history, ?1, ?2), snapshots = replace(snapshots, ?1, ?2) WHERE id = 2",
                params![known, unseen],
            )
            .unwrap();
        }
        drop(raw);

        // A fresh connection reads them all back.
        let loaded = Db::open(&path).unwrap().load().unwrap().unwrap();
        let p = loaded.photo(2);
        assert_eq!(p.settings, saved.settings);
        assert_eq!(p.before_settings, saved.before_settings);
        assert_eq!((p.history.len(), p.history_cursor), (4, 1));
        for (step, original) in p.history.iter().zip(&saved.history) {
            assert_eq!(step.settings, original.settings, "{}", step.key);
        }
        assert_eq!(p.snapshots[0].settings, saved.snapshots[0].settings);
        // History is newest first: the steps hold the third, second and first sets, and the
        // photo stands at the second.
        assert_eq!(*p.history[0].settings.masks.get(), sets[2].clone().canonical());
        assert_eq!(*p.history[1].settings.masks.get(), sets[1].clone().canonical());
        assert_eq!(*p.history[2].settings.masks.get(), sets[0].clone().canonical());
        assert!(p.history[3].settings.masks.is_none());
        assert_eq!(*p.settings.masks.get(), sets[1].clone().canonical());
        assert_eq!(*p.snapshots[0].settings.masks.get(), sets[3].clone().canonical());
        // And they develop to the same bytes as before the restart.
        let photo = Prepared::new(Arc::new(scene::sample(2).render(240, 160)));
        let every = |photo: &Photo| photo.history.iter().map(|h| h.settings).chain([photo.settings, photo.snapshots[0].settings]).collect::<Vec<_>>();
        for (now, before) in every(p).into_iter().zip(every(&saved)) {
            assert_eq!(develop(&photo, &now, DEFAULT_WHITE).bgra, develop(&photo, &before, DEFAULT_WHITE).bgra);
        }
        assert_ne!(develop(&photo, &p.settings, DEFAULT_WHITE).bgra, develop(&photo, &p.history[3].settings, DEFAULT_WHITE).bgra);
        // Photos without masks came back without any.
        assert!(loaded.photo(1).settings.masks.is_none());
        let _ = std::fs::remove_file(&path);
    }

    /// Read back as another build would read it: nothing in memory but what the file holds.
    /// The stored JSON alone rebuilds every set, and a reference that doesn't resolve is no
    /// masks, not an error.
    #[test]
    fn stored_masks_resolve_from_the_row_alone_and_unknown_ids_are_no_masks() {
        use crate::imaging::masks::tests::three;
        let set = MaskSet::of(three());
        let mut settings = Settings::default().with(&[(Param::Exposure, 0.5)]);
        settings.masks = set;
        let json = settings_to_json(&settings);
        assert_eq!(json["masks"], json!(set.to_hex()));
        assert_eq!(settings_from_json(&json), settings);
        // An id no row has brought in.
        let lost = settings_from_json(&json!({ "exposure": 0.5, "masks": "00000000000000aa" }));
        assert!(lost.masks.is_none());
        assert_eq!(lost.get(Param::Exposure), 0.5);
        assert!(settings_from_json(&json!({ "masks": 12 })).masks.is_none());
        assert!(settings_from_json(&json!({ "masks": "not hex" })).masks.is_none());
        // The same row under an id this build would not give it (as if written by a build
        // that hashed differently): restoring the row makes the id resolve to the same masks.
        let stored = masks::stored([set]).unwrap();
        let mut renamed = stored.clone();
        let list = renamed["sets"].as_object_mut().unwrap().remove(&set.to_hex()).unwrap();
        renamed["sets"].as_object_mut().unwrap().insert("00000000000000ab".into(), list);
        masks::restore(&renamed);
        let found = settings_from_json(&json!({ "masks": "00000000000000ab" }));
        assert_eq!(found.masks, set);
        assert_eq!(*found.masks.get(), three().canonical());
    }

    /// Brush strokes are stored once however many history steps hold them: twenty strokes
    /// painted over twenty steps take about as much room as the strokes themselves.
    #[test]
    fn twenty_strokes_over_twenty_history_steps_are_stored_once() {
        use crate::imaging::masks::tests::{stroke, three};
        use crate::imaging::masks::{Shape, Stroke};
        use std::sync::Arc;
        let strokes: Vec<Arc<Stroke>> = (0..20).map(|i| Arc::new(stroke(0.03, 0.5, [0.1, 0.05 * i as f32], [0.9, 0.02 + 0.05 * i as f32], 100))).collect();
        let mut catalog = Catalog::sample();
        let photo = catalog.photo_mut(4);
        for count in 1..=20 {
            let mut masks = three();
            masks.masks[2].components[0].shape = Shape::Brush { strokes: strokes[..count].to_vec() };
            photo.settings.masks = MaskSet::of(masks);
            photo.record(format!("stroke-{count}"), "Brush", "Mask 3");
        }
        let stored = masks_to_json(photo).unwrap().to_string();
        let one_set = masks::stored([photo.settings.masks]).unwrap().to_string();
        let history = history_to_json(&photo.history).to_string();
        println!("masks column: {} bytes for 20 sets ({} for the last set alone); history column: {} bytes", stored.len(), one_set.len(), history.len());
        assert_eq!(stored.matches("\"dabs\"").count(), 20);
        // 2000 dabs at about 12 bytes each, and under 400 bytes a set for the rest.
        assert!(stored.len() < one_set.len() + 20 * 400, "{} bytes", stored.len());
        assert!(stored.len() < 40_000, "{} bytes", stored.len());
        // The history itself holds an id a step, not the masks.
        assert!(!history.contains("components") && history.matches("\"masks\"").count() == 20);
        // Read back, the last step still has all twenty strokes.
        masks::restore(&parse(&stored));
        let Shape::Brush { strokes: back } = &settings_from_json(&settings_to_json(&photo.settings)).masks.get().masks[2].components[0].shape else { panic!() };
        assert_eq!(back.len(), 20);
    }

    /// The backlog's check for found masks (L27): what is found is computed once and reused
    /// across sessions. A photo whose masks use a found map and a depth range is saved; a
    /// new run (nothing in memory) reads the findings when the catalog loads and each map's
    /// bytes when a mask first asks for them.
    #[test]
    fn found_maps_and_findings_survive_a_restart_and_are_written_once() {
        use crate::imaging::detect::{Detect, Map};
        use crate::imaging::masks::tests::{map_of, mask};
        use crate::imaging::masks::{Blend, Component, Field, Local, Masks, Range, Shape};
        use crate::imaging::{DEFAULT_WHITE, Prepared, develop, scene};
        use std::sync::Arc;

        let rows = |path: &Path, sql: &str| -> Vec<String> {
            let conn = Connection::open(path).unwrap();
            let mut stmt = conn.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().flatten().collect()
        };
        // What the store holds and what this catalog wrote are said to the letter below.
        let _alone = masks::alone();
        let stamp = "db test: IMG_0007.jpg|4800|1790000000";
        let sky_map = map_of(96, 64, |x, y| if y < 20 { 255 } else { (x * 2 + y) as u8 / 3 });
        let depth_map = map_of(96, 64, |x, y| (x + y * 2) as u8);
        let unused_map = map_of(96, 64, |x, y| (x * y % 251) as u8);
        let path = temp_catalog("found");
        let mut db = Db::open(&path).unwrap();
        let (sky, depth, unused) = (masks::put_map(sky_map.clone()), masks::put_map(depth_map.clone()), masks::put_map(unused_map.clone()));
        masks::learn_map(stamp, &Detect::Sky.key(), sky);
        masks::learn_map(stamp, "depth", depth);
        // Found and then forgotten before any save: the catalog never hears of it.
        masks::learn_map(stamp, &Detect::Subject.key(), unused);
        masks::forget_map(stamp, &Detect::Subject.key());
        let component = |shape: Shape| Component { shape, blend: Blend::Add, invert: false };
        let found = Masks {
            masks: vec![
                mask("Sky", vec![component(Shape::Detected { what: Detect::Sky, map: Some(sky), of: stamp.into() })], &[(Local::Exposure, -0.7)]),
                mask("Near", vec![component(Shape::Range { range: Range::Depth { near: 0.0, far: 0.5, feather: 0.1 }, map: Some(depth), of: stamp.into() })], &[(Local::Contrast, 30.0)]),
            ],
        };
        let mut catalog = Catalog::sample();
        catalog.photo_mut(3).settings.masks = MaskSet::of(found.clone());
        catalog.photo_mut(3).record("mask", "Select Sky", "Mask 1");
        let saved = catalog.photo(3).clone();
        db.save_all(&catalog).unwrap();

        // The file: the three maps (the one no mask uses too), the two findings, and the
        // photo's masks naming their maps by id.
        let ids = rows(&path, "SELECT id FROM mask_maps");
        for id in [sky, depth, unused] {
            assert!(ids.contains(&id.to_hex()) && db.maps.wrote.contains(&id) && db.maps.have.contains(&id));
        }
        let mut found_rows = rows(&path, &format!("SELECT thing || '=' || map FROM detections WHERE source = '{stamp}'"));
        found_rows.sort();
        assert_eq!(found_rows, [format!("depth={}", depth.to_hex()), format!("sky={}", sky.to_hex())]);
        let stored = rows(&path, "SELECT masks FROM photos WHERE id = 3").remove(0);
        assert!(stored.contains(&format!("\"map\":\"{}\"", sky.to_hex())) && stored.contains(&format!("\"map\":\"{}\"", depth.to_hex())), "{stored}");
        let size: i64 = Connection::open(&path).unwrap().query_row("SELECT length(png) FROM mask_maps WHERE id = ?1", [sky.to_hex()], |r| r.get(0)).unwrap();
        assert!(size > 0 && size < 96 * 64);

        // A second save has nothing of this to write.
        db.save_all(&catalog).unwrap();
        assert!([sky, depth, unused].iter().all(|id| !db.maps.wrote.contains(id)));
        db.save(&catalog, &[3], false).unwrap();
        assert!([sky, depth, unused].iter().all(|id| !db.maps.wrote.contains(id)));
        assert_eq!(rows(&path, &format!("SELECT id FROM mask_maps WHERE id IN ('{}', '{}', '{}')", sky.to_hex(), depth.to_hex(), unused.to_hex())).len(), 3);
        let before = develop(&Prepared::new(Arc::new(scene::sample(3).render(240, 160))), &saved.settings, DEFAULT_WHITE);
        drop(db);

        // A new run: memory holds none of it, and no catalog is open to read it from.
        let lose = || {
            masks::lose_from_memory(sky, stamp, &Detect::Sky.key());
            masks::lose_from_memory(depth, stamp, "depth");
            masks::lose_from_memory(unused, stamp, &Detect::Subject.key());
        };
        lose();
        assert!(masks::map(sky).is_none() && masks::map(depth).is_none() && masks::known_map(stamp, "depth").is_none());
        assert_eq!(Field::new(&found, 1.5, None).weight(0, 0.5, 0.1), 0.0);

        // The catalog opened and loaded: the findings are known at once, and the maps come
        // from the file when asked for.
        let mut db = Db::open(&path).unwrap();
        assert!(masks::known_map(stamp, "depth").is_none(), "findings are read when the catalog loads");
        let loaded = db.load().unwrap().unwrap();
        assert_eq!((masks::known_map(stamp, &Detect::Sky.key()), masks::known_map(stamp, "depth"), masks::known_map(stamp, &Detect::Subject.key())), (Some(sky), Some(depth), None));
        assert_eq!(loaded.photo(3).settings, saved.settings);
        assert_eq!(*loaded.photo(3).settings.masks.get(), found.clone().canonical());
        assert_eq!((&*masks::map(sky).unwrap(), &*masks::map(depth).unwrap(), &*masks::map(unused).unwrap()), (&sky_map, &depth_map, &unused_map));
        assert_eq!(Field::new(&found, 1.5, None).weight(0, 0.5, 0.1), 1.0);
        let photo = Prepared::new(Arc::new(scene::sample(3).render(240, 160)));
        assert_eq!(develop(&photo, &loaded.photo(3).settings, DEFAULT_WHITE).bgra, before.bgra);
        assert_ne!(develop(&photo, &Settings::default(), DEFAULT_WHITE).bgra, before.bgra);
        // Saving again writes none of them again.
        db.save_all(&loaded).unwrap();
        assert!([sky, depth, unused].iter().all(|id| !db.maps.wrote.contains(id)));

        // "Find again": the finding is forgotten here at once and in the file at the next
        // save (any save: here one with no photos in it). The map stays, and so does the
        // other finding.
        masks::forget_map(stamp, &Detect::Sky.key());
        assert_eq!(masks::known_map(stamp, &Detect::Sky.key()), None);
        db.write(&WriteBatch::default()).unwrap();
        assert_eq!(rows(&path, &format!("SELECT thing FROM detections WHERE source = '{stamp}'")), ["depth"]);
        assert!(rows(&path, "SELECT id FROM mask_maps").contains(&sky.to_hex()));
        drop(db);
        lose();
        let db = Db::open(&path).unwrap();
        db.load().unwrap();
        assert_eq!((masks::known_map(stamp, &Detect::Sky.key()), masks::known_map(stamp, "depth")), (None, Some(depth)));
        assert_eq!(*masks::map(sky).unwrap(), sky_map);

        // Another catalog, opened later in the same run, gets a map put before it was
        // opened only once one of its photos refers to it.
        let earlier: Map = map_of(96, 64, |x, y| (x * 3 + y * 5) as u8);
        let early = masks::put_map(earlier.clone());
        let other = temp_catalog("found-later");
        let mut later = Db::open(&other).unwrap();
        let mut catalog = Catalog::sample();
        later.save_all(&catalog).unwrap();
        assert!(!rows(&other, "SELECT id FROM mask_maps").contains(&early.to_hex()));
        assert!(!rows(&other, "SELECT id FROM mask_maps").contains(&sky.to_hex()));
        catalog.photo_mut(1).settings.masks = MaskSet::of(Masks { masks: vec![mask("Early", vec![component(Shape::Detected { what: Detect::Subject, map: Some(early), of: "db test: another".into() })], &[])] });
        // And one read from the first catalog, which is still open: it is copied across.
        catalog.photo_mut(2).settings.masks = MaskSet::of(Masks { masks: vec![mask("Sky", vec![component(Shape::Detected { what: Detect::Sky, map: Some(sky), of: stamp.into() })], &[])] });
        // A map nobody has can't be written; the save still goes through.
        catalog.photo_mut(4).settings.masks = MaskSet::of(Masks { masks: vec![mask("Lost", vec![component(Shape::Detected { what: Detect::Sky, map: MapId::from_hex("00000000000dead1"), of: stamp.into() })], &[])] });
        masks::lose_from_memory(sky, "", "");
        later.save(&catalog, &[1, 2, 4], false).unwrap();
        let held = rows(&other, "SELECT id FROM mask_maps");
        assert!(held.contains(&early.to_hex()) && held.contains(&sky.to_hex()) && !held.contains(&"00000000000dead1".to_string()), "{held:?}");

        // A backup restored over the catalog: what the file holds is taken stock of again,
        // so a map the backup lacks is written when a photo next refers to it.
        let backup = other.with_extension("backup");
        let _ = std::fs::remove_file(&backup);
        later.backup_to(&backup).unwrap();
        let after = masks::put_map(map_of(96, 64, |x, y| (x * 7 + y * 11) as u8));
        catalog.photo_mut(5).settings.masks = MaskSet::of(Masks { masks: vec![mask("After", vec![component(Shape::Detected { what: Detect::Subject, map: Some(after), of: "db test: another".into() })], &[])] });
        later.save(&catalog, &[5], false).unwrap();
        assert!(later.maps.have.contains(&after));
        later.restore_from(&backup).unwrap();
        assert!(!later.maps.have.contains(&after) && later.maps.have.contains(&early));
        later.save(&catalog, &[5], false).unwrap();
        assert!(rows(&other, "SELECT id FROM mask_maps").contains(&after.to_hex()));

        // A catalog that is only in memory keeps no maps: the store is its memory.
        let mut memory = Db::in_memory();
        memory.save_all(&catalog).unwrap();
        let count: i64 = memory.conn.query_row("SELECT count(*) FROM mask_maps", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
        assert_eq!(memory.load().unwrap().unwrap().photo(5).settings, catalog.photo(5).settings);
        for file in [&path, &other, &backup] {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[test]
fn location_overrides_reload_and_use_effective_coordinates_for_bounds() {
    use crate::geo::{Gps, Location, Provenance};
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("places.sqlite");
    let mut catalog = Catalog::sample();
    let photo = catalog.photo_mut(0);
    photo.exif.location = Some((38.7, -9.2));
    let gps = Gps::new(64.15, -21.94).unwrap().with_details(Some(23.0), Some(120.0));
    photo.set_location(Some(Location { gps: Some(gps), source: Provenance::Copied }));
    let mut db = Db::open(&path).unwrap();
    db.save_all(&catalog).unwrap();
    drop(db);
    let db = Db::open(&path).unwrap();
    let origins: (String, String, String, String) = db.conn.query_row(
        "SELECT gps_lat_origin, gps_lon_origin, gps_alt_origin, gps_direction_origin FROM photos WHERE id = 0",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(origins, ("copied".into(), "copied".into(), "copied".into(), "copied".into()));
    let loaded = db.load().unwrap().unwrap();
    let photo = loaded.photo(0);
    assert_eq!(photo.gps(), Some(gps));
    assert_eq!(photo.exif.location, Some((38.7, -9.2)));
    assert_eq!(photo.location_edit.unwrap().source, Provenance::Copied);
    assert_eq!(db.photos_in_bounds(63.0, -23.0, 65.0, -20.0).unwrap(), [0]);
    assert!(!db.photos_in_bounds(37.0, -11.0, 39.0, -8.0).unwrap().contains(&0));
}
