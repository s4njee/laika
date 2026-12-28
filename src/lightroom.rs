//! Read a closed Lightroom Classic catalog and migrate its references into Laika.

mod cloud;
mod develop;
mod msgpack;
mod panel;
pub(crate) use panel::ImportDialog;

use crate::catalog::{Catalog, Collection, Exif, Flag, HistoryEntry, Origin, Photo, PhotoId};
use crate::db::{CatalogMeta, WriteBatch};
use crate::imaging::Settings;
use crate::ingest;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const IMPORT_LINKS: &str = "lightroom_imports";
const COLLECTION: &str = "com.adobe.ag.library.collection";
const COLLECTION_SET: &str = "com.adobe.ag.library.group";
const SMART_COLLECTION: &str = "com.adobe.ag.library.smart_collection";

struct Image {
    key: String,
    master: Option<i64>,
    photo: Photo,
}

struct Album {
    name: String,
    parent: Option<i64>,
    set: bool,
    members: Vec<i64>,
}

#[derive(Default)]
struct Summary {
    missing: usize,
    skipped: usize,
    smart: usize,
    other_collections: usize,
    unread_develop: usize,
    unavailable_cloud: usize,
    omitted_develop: BTreeSet<String>,
}

struct Migration {
    namespace: String,
    name: String,
    folders: BTreeSet<String>,
    images: BTreeMap<i64, Image>,
    albums: BTreeMap<i64, Album>,
    summary: Summary,
}

type Links = BTreeMap<String, PhotoId>;

struct Plan {
    batch: WriteBatch,
    links: Links,
    originals: usize,
    copies: usize,
    existing: usize,
}

fn read_sql(error: rusqlite::Error) -> String {
    format!("Couldn't read this Lightroom catalog. {error}")
}

fn companion(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn source_stamp(path: &Path) -> Result<(u64, u64, u64, i64, i64), String> {
    for (suffix, is_lock) in [(".lock", true), ("-wal", false), ("-journal", false)] {
        match fs::symlink_metadata(companion(path, suffix)) {
            Ok(meta) if is_lock || meta.len() > 0 => {
                return Err("Close Lightroom Classic and choose a closed catalog without a pending SQLite journal. You can also use an unzipped Lightroom catalog backup.".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Couldn't check the Lightroom catalog. {e}")),
        }
    }
    let meta = fs::metadata(path).map_err(|e| format!("Couldn't open the Lightroom catalog. {e}"))?;
    if !meta.is_file() {
        return Err("Choose a Lightroom Classic .lrcat file or a Lightroom .lrlibrary package.".into());
    }
    Ok((meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

/// Immutable mode keeps SQLite from creating sidecars, even if the catalog is in WAL mode.
fn sqlite_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri.push_str("?immutable=1");
    uri
}

fn columns(db: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = db.prepare("SELECT lower(name) FROM pragma_table_info(?1)")?;
    stmt.query_map([table], |r| r.get(0))?.collect()
}

fn join_root(parent: &Path, absolute: &str, relative: Option<String>) -> Option<PathBuf> {
    let normalized = absolute.replace('\\', "/");
    let absolute = Path::new(&normalized);
    let native = absolute.is_absolute().then(|| absolute.to_path_buf());
    let nearby = relative.filter(|r| !r.is_empty()).and_then(|r| {
        let normalized = r.replace('\\', "/");
        let relative = Path::new(&normalized);
        (!relative.is_absolute() && normalized.as_bytes().get(1) != Some(&b':')).then(|| parent.join(relative))
    });
    native.iter().chain(&nearby).find(|p| p.is_dir()).cloned().or(native).or(nearby)
}

fn canonical_if_present(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

fn read_folders(db: &Connection, catalog_dir: &Path) -> rusqlite::Result<HashMap<i64, PathBuf>> {
    let root = columns(db, "AgLibraryRootFolder")?;
    let relative = if root.contains("relativepathfromcatalog") {
        "r.relativePathFromCatalog"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT f.id_local, r.absolutePath, {relative}, f.pathFromRoot
                       FROM AgLibraryFolder f JOIN AgLibraryRootFolder r ON r.id_local = f.rootFolder"
    );
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut folders = HashMap::new();
    let mut roots = HashMap::new();
    while let Some(row) = rows.next()? {
        let absolute: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let relative: Option<String> = row.get(2)?;
        let root = roots
            .entry((absolute, relative))
            .or_insert_with_key(|(absolute, relative)| join_root(catalog_dir, absolute, relative.clone()).map(canonical_if_present));
        let tail = row.get::<_, Option<String>>(3)?.unwrap_or_default().replace('\\', "/");
        let relative = Path::new(tail.trim_start_matches('/'));
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            continue;
        }
        if let Some(root) = root {
            let relative: PathBuf = relative.components().collect();
            folders.insert(
                row.get(0)?,
                if relative.as_os_str().is_empty() {
                    root.clone()
                } else {
                    root.join(relative)
                },
            );
        }
    }
    Ok(folders)
}

struct Original {
    path: PathBuf,
    folder: String,
    probe: Option<ingest::FileInfo>,
    size: Option<u64>,
}

impl Original {
    fn read(folder: &Path, name: &str, extension: &str) -> Option<Self> {
        let name = format!("{name}.{}", extension.trim_start_matches('.'));
        if Path::new(&name).file_name().is_none_or(|part| part != name.as_str()) {
            return None;
        }
        let path = folder.join(name);
        if !ingest::is_photo(&path) {
            return None;
        }
        let size = fs::metadata(&path).ok().filter(|m| m.is_file()).map(|m| m.len());
        let probe = size.and_then(|_| ingest::probe(&path));
        Some(Self {
            path,
            folder: folder.to_string_lossy().into_owned(),
            probe,
            size,
        })
    }
}

impl Migration {
    fn read(path: &Path, canceled: &AtomicBool) -> Result<Self, String> {
        if cloud::is_library(path) {
            return cloud::read(path, None, canceled);
        }
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("lrcat"))
        {
            return Err("Choose a Lightroom Classic .lrcat file or a Lightroom .lrlibrary package.".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("Couldn't open the Lightroom catalog. {e}"))?;
        let stamp = source_stamp(&path)?;
        let db = Connection::open_with_flags(sqlite_uri(&path), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI)
            .map_err(read_sql)?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
            .map_err(read_sql)?;
        if columns(&db, "Adobe_images").map_err(read_sql)?.is_empty() {
            return Err("This file doesn't contain a Lightroom Classic catalog.".into());
        }
        let namespace = format!("{:x}", Sha256::digest(path.as_os_str().as_bytes()));
        let mut migration = Self {
            namespace,
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            folders: BTreeSet::new(),
            images: BTreeMap::new(),
            albums: BTreeMap::new(),
            summary: Summary::default(),
        };
        let folders = read_folders(&db, path.parent().ok_or("The catalog has no containing folder.")?).map_err(read_sql)?;
        migration.folders.extend(folders.values().map(|p| p.to_string_lossy().into_owned()));
        migration.read_images(&db, &folders, canceled).map_err(read_sql)?;
        if canceled.load(Ordering::Relaxed) {
            return Err("Import canceled.".into());
        }
        migration.read_keywords(&db).map_err(read_sql)?;
        migration.read_iptc(&db).map_err(read_sql)?;
        migration.read_albums(&db).map_err(read_sql)?;
        drop(db);
        if source_stamp(&path)? != stamp {
            return Err("The Lightroom catalog changed during review. Close Lightroom Classic and try again.".into());
        }
        Ok(migration)
    }

    fn read_images(&mut self, db: &Connection, folders: &HashMap<i64, PathBuf>, canceled: &AtomicBool) -> rusqlite::Result<()> {
        let develop_columns = columns(db, "Adobe_imageDevelopSettings")?;
        let develop_join = if develop_columns.contains("text") && develop_columns.contains("image") {
            "LEFT JOIN Adobe_imageDevelopSettings d ON d.image = i.id_local"
        } else {
            ""
        };
        let text = if develop_join.is_empty() {
            "NULL"
        } else {
            "CASE WHEN length(CAST(d.text AS BLOB)) <= ?1 THEN CAST(d.text AS BLOB) END"
        };
        let has_text = if develop_join.is_empty() {
            "0"
        } else {
            "coalesce(length(d.text)>0, 0)"
        };
        let sql = format!(
            "SELECT i.id_local, i.id_global, i.masterImage, i.copyName, i.rating, i.pick, i.colorLabels,
                    CAST(i.captureTime AS TEXT), CAST(i.fileWidth AS INTEGER), CAST(i.fileHeight AS INTEGER),
                    f.id_local, f.folder, f.baseName, f.extension, {text}, {has_text}
             FROM Adobe_images i LEFT JOIN AgLibraryFile f ON f.id_local = i.rootFile
             {develop_join} WHERE ?1 > 0 ORDER BY f.id_local, i.id_local"
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([develop::MAX_BYTES as i64])?;
        let mut previous = None;
        let mut original = None;
        while let Some(row) = rows.next()? {
            if canceled.load(Ordering::Relaxed) {
                break;
            }
            let file: Option<i64> = row.get(10)?;
            if file != previous {
                previous = file;
                let folder: Option<i64> = row.get(11)?;
                let name: String = row.get::<_, Option<String>>(12)?.unwrap_or_default();
                let extension: String = row.get::<_, Option<String>>(13)?.unwrap_or_default();
                original = folder
                    .and_then(|f| folders.get(&f))
                    .and_then(|f| Original::read(f, &name, &extension));
            }
            let Some(original) = &original else {
                self.summary.skipped += 1;
                continue;
            };
            let local: i64 = row.get(0)?;
            let guid: Option<String> = row.get(1)?;
            let master = row.get::<_, Option<i64>>(2)?.filter(|id| *id > 0 && *id != local);
            let probe = original.probe.as_ref();
            let width = row.get::<_, Option<i32>>(8)?.filter(|v| *v > 0);
            let height = row.get::<_, Option<i32>>(9)?.filter(|v| *v > 0);
            let dimensions = width.zip(height);
            let mut exif = probe.map_or_else(Exif::default, |p| p.exif.clone());
            if exif.dimensions.is_empty()
                && let Some((w, h)) = dimensions
            {
                exif.dimensions = format!("{w} × {h}");
            }
            let capture: Option<String> = row.get(7)?;
            let capture_time = capture
                .as_deref()
                .and_then(crate::capture_time::CaptureTime::parse_metadata)
                .or_else(|| probe.and_then(|p| p.capture_time));
            let (captured, captured_at) = crate::capture_time::CaptureTime::display_fields(capture_time);
            let as_shot = probe.and_then(|p| p.as_shot);
            let aspect = dimensions.map_or(1.0, |(w, h)| (w as f32 / h as f32).clamp(0.01, 100.0));
            let raw = crate::imaging::raw::is_raw(&original.path);
            let data: Option<Vec<u8>> = row.get(14)?;
            let settings = data
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .filter(|text| !text.is_empty())
                .and_then(|text| develop::read(text, as_shot, aspect, raw, &mut self.summary.omitted_develop));
            if settings.is_none() && row.get::<_, bool>(15)? {
                self.summary.unread_develop += 1;
            }
            let settings = settings.unwrap_or_else(Settings::default);
            let rating: Option<f64> = row.get(4)?;
            let label = row.get::<_, Option<String>>(6)?.unwrap_or_default();
            let copy_name = row.get::<_, Option<String>>(3)?.filter(|n| !n.is_empty());
            let flag = match row.get::<_, Option<i64>>(5)?.unwrap_or(0).signum() {
                1 => Flag::Picked,
                -1 => Flag::Rejected,
                _ => Flag::Unflagged,
            };
            let photo = Photo {
                id: 0,
                name: original.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                folder: original.folder.clone(),
                captured,
                captured_at,
                capture_time,
                exif,
                origin: Origin::File {
                    path: original.path.clone(),
                },
                settings,
                before_settings: None,
                rating: rating.unwrap_or_default().round().clamp(0.0, 5.0) as u8,
                flag,
                label,
                quick_collection: false,
                keywords: Vec::new(),
                title: String::new(),
                caption: String::new(),
                details: Default::default(),
                plugin_fields: Default::default(),
                clip_edit: Default::default(),
                history: vec![HistoryEntry {
                    key: "import".into(),
                    label: "Import from Lightroom".into(),
                    value: self.name.clone(),
                    settings,
                }],
                history_cursor: 0,
                history_limit: 0,
                snapshots: Vec::new(),
                import_batch: 0,
                file_size: original.size,
                content_hash: None,
                as_shot,
                people: Vec::new(),
                location_edit: None,
                place_suggestion: None,
                xmp: Default::default(),
                copy_of: None,
                copy_name: master
                    .map(|_| copy_name.unwrap_or_else(|| "Virtual Copy".into()))
                    .unwrap_or_default(),
                edited_at: None,
                proof: None,
            };
            let key = guid.filter(|g| !g.is_empty()).map_or_else(
                || format!("{}:{local}", self.namespace),
                |g| format!("guid:{}", g.to_ascii_lowercase()),
            );
            self.images.insert(local, Image { key, master, photo });
        }
        let parents: HashMap<_, _> = self.images.iter().map(|(&local, image)| (local, image.master)).collect();
        let count = self.images.len();
        self.images.retain(|&local, image| {
            let Some(mut parent) = image.master else { return true };
            let mut seen = HashSet::from([local]);
            while seen.insert(parent) {
                match parents.get(&parent) {
                    Some(None) => {
                        image.master = Some(parent);
                        return true;
                    }
                    Some(Some(master)) => parent = *master,
                    None => return false,
                }
            }
            false
        });
        self.summary.skipped += count - self.images.len();
        self.summary.missing = self
            .images
            .values()
            .filter(|image| image.master.is_none() && image.photo.file_size.is_none())
            .count();
        Ok(())
    }

    fn read_keywords(&mut self, db: &Connection) -> rusqlite::Result<()> {
        if columns(db, "AgLibraryKeywordImage")?.is_empty() || columns(db, "AgLibraryKeyword")?.is_empty() {
            return Ok(());
        }
        let mut stmt = db.prepare(
            "SELECT DISTINCT i.image, k.name FROM AgLibraryKeywordImage i
                                   JOIN AgLibraryKeyword k ON k.id_local=i.tag
                                   WHERE trim(k.name) <> '' ORDER BY i.image, k.name",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(image) = self.images.get_mut(&row.get::<_, i64>(0)?) {
                image.photo.keywords.push(row.get(1)?);
            }
        }
        Ok(())
    }

    fn read_iptc(&mut self, db: &Connection) -> rusqlite::Result<()> {
        let columns = columns(db, "AgLibraryIPTC")?;
        if !columns.contains("image") {
            return Ok(());
        }
        let title = if columns.contains("title") { "title" } else { "NULL" };
        let caption = if columns.contains("caption") { "caption" } else { "NULL" };
        let mut stmt = db.prepare(&format!("SELECT image, {title}, {caption} FROM AgLibraryIPTC"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(image) = self.images.get_mut(&row.get::<_, i64>(0)?) {
                image.photo.title = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                image.photo.caption = row.get::<_, Option<String>>(2)?.unwrap_or_default();
            }
        }
        Ok(())
    }

    fn read_albums(&mut self, db: &Connection) -> rusqlite::Result<()> {
        let mut stmt = db.prepare("SELECT id_local, name, parent, creationId FROM AgLibraryCollection")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(3)?;
            match kind.as_str() {
                COLLECTION | COLLECTION_SET => {
                    let parent = row.get::<_, Option<i64>>(2)?.filter(|id| *id > 0);
                    self.albums.insert(
                        row.get(0)?,
                        Album {
                            name: row.get(1)?,
                            parent,
                            set: kind == COLLECTION_SET,
                            members: Vec::new(),
                        },
                    );
                }
                SMART_COLLECTION => self.summary.smart += 1,
                _ => self.summary.other_collections += 1,
            }
        }
        let mut stmt = db.prepare("SELECT collection, image FROM AgLibraryCollectionImage")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(album) = self.albums.get_mut(&row.get::<_, i64>(0)?).filter(|a| !a.set) {
                album.members.push(row.get(1)?);
            }
        }
        Ok(())
    }

    fn collection_parent(&self, id: i64) -> Option<i64> {
        let parent = self.albums.get(&id)?.parent?;
        let mut seen = HashSet::from([id]);
        let mut next = Some(parent);
        while let Some(at) = next {
            if !seen.insert(at) {
                return None;
            }
            next = self.albums.get(&at).filter(|a| a.set)?.parent;
        }
        Some(parent)
    }

    fn plan(&self, catalog: &Catalog, mut links: Links) -> Plan {
        let mut originals = HashMap::new();
        for p in catalog.photos().iter().filter(|photo| photo.copy_of.is_none()) {
            if let Origin::File { path } = &p.origin {
                originals.entry(path.clone()).or_insert(p.id);
            }
        }
        let mut plan = Plan {
            batch: WriteBatch::default(),
            links: Links::new(),
            originals: 0,
            copies: 0,
            existing: 0,
        };
        let mut ids = HashMap::new();
        let first_id = catalog.next_id();
        for (&local, image) in self
            .images
            .iter()
            .filter(|(_, image)| image.master.is_none())
            .chain(self.images.iter().filter(|(_, image)| image.master.is_some()))
        {
            let Origin::File { path } = &image.photo.origin else { continue };
            let parent = match image.master {
                Some(master) => match ids.get(&master) {
                    Some(&id) => Some(id),
                    None => continue,
                },
                None => None,
            };
            let linked = links.get(&image.key).copied().filter(|id| {
                catalog.contains(*id)
                    && catalog.photo(*id).copy_of == parent
                    && matches!(&catalog.photo(*id).origin, Origin::File { path: existing } if existing == path)
            });
            let existing = linked.or_else(|| parent.is_none().then(|| originals.get(path).copied()).flatten());
            let id = if let Some(id) = existing {
                plan.existing += 1;
                id
            } else {
                let id = first_id + plan.batch.photos.len();
                let mut photo = image.photo.clone();
                photo.id = id;
                photo.copy_of = parent;
                photo.import_batch = catalog.next_batch;
                if parent.is_some() {
                    plan.copies += 1;
                } else {
                    plan.originals += 1;
                    originals.insert(path.clone(), id);
                }
                plan.batch.photos.push(photo);
                id
            };
            ids.insert(local, id);
            links.insert(image.key.clone(), id);
        }
        let mut meta = CatalogMeta::of(catalog);
        if !plan.batch.photos.is_empty() {
            meta.next_batch += 1;
        }
        meta.shown_folders.extend(self.folders.iter().cloned());
        meta.shown_folders.sort();
        meta.shown_folders.dedup();
        let root_id = format!("lightroom-{}", self.namespace);
        let collection_id = |id| format!("{root_id}-{id}");
        if !self.albums.is_empty() && !meta.collections.iter().any(|a| a.id == root_id) {
            let mut root = Collection::manual(&root_id, format!("Lightroom · {}", self.name), []);
            root.set = true;
            meta.collections.push(root);
        }
        let mut stored: HashMap<_, _> = meta
            .collections
            .iter()
            .enumerate()
            .map(|(index, a)| (a.id.clone(), index))
            .collect();
        for (&local, album) in &self.albums {
            let id = collection_id(local);
            let members = album.members.iter().filter_map(|member| ids.get(member).copied());
            if let Some(&index) = stored.get(&id) {
                meta.collections[index].members.extend(members);
                continue;
            }
            let mut new = Collection::manual(&id, &album.name, members);
            new.set = album.set;
            new.parent = Some(self.collection_parent(local).map_or_else(|| root_id.clone(), collection_id));
            stored.insert(id, meta.collections.len());
            meta.collections.push(new);
        }
        plan.batch.meta = Some(meta);
        plan.links = links;
        plan
    }
}

#[cfg(test)]
mod tests;
