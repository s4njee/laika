//! Migrate a local Lightroom cloud-library package into the catalog review.

use super::{Album, Image, Migration, Summary, develop, msgpack, read_sql};
use crate::capture_time::CaptureTime;
use crate::catalog::{Flag, HistoryEntry, Origin, Photo};
use crate::geo::{Gps, Location, Provenance};
use crate::imaging::raw;
use crate::{ingest, keywords};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const DATABASE: &str = "Managed Catalog.mcat";

pub(super) fn is_library(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lrlibrary"))
}

fn document_id(id: &str) -> i64 {
    let hash = Sha256::digest(id.as_bytes());
    i64::from_be_bytes(hash[..8].try_into().unwrap()) & i64::MAX
}

fn canonical_digest(text: &str) -> Option<String> {
    (text.len() == 64 && text.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

fn stamp(path: &Path) -> Result<Option<(u64, std::time::SystemTime)>, String> {
    match path.metadata() {
        Ok(meta) if meta.is_file() => {
            Ok(Some((meta.len(), meta.modified().map_err(|e| e.to_string())?)))
        }
        Ok(_) => Err(format!("{} isn't a catalog file.", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Couldn't read {}. {error}", path.display())),
    }
}

fn check_canceled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("Import canceled.".into()) } else { Ok(()) }
}

pub(super) fn read(
    package: &Path,
    extra_originals: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Migration, String> {
    let package =
        package.canonicalize().map_err(|e| format!("Couldn't open the Lightroom library. {e}"))?;
    let dir = fs::read_dir(&package)
        .map_err(|e| format!("Couldn't list the Lightroom library. {e}"))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            Some((entry.path().join(DATABASE).metadata().ok()?.len(), entry.path()))
        })
        .max()
        .map(|(_, path)| path)
        .ok_or("This package doesn't contain a Lightroom cloud catalog.")?;
    if stamp(&dir.join("Managed Catalog.mcat-journal"))?.is_some_and(|(bytes, _)| bytes > 0) {
        return Err(
            "Close Lightroom before importing a library with a pending catalog journal.".into()
        );
    }
    let snapshot = tempfile::tempdir().map_err(|e| e.to_string())?;
    let filenames = [DATABASE, "Managed Catalog.mcat-wal"];
    let files = filenames.map(|name| dir.join(name));
    let before = files.iter().map(|path| stamp(path)).collect::<Result<Vec<_>, _>>()?;
    for (index, file) in files.iter().enumerate() {
        check_canceled(cancel)?;
        if before[index].is_some() {
            fs::copy(file, snapshot.path().join(filenames[index]))
                .map_err(|e| format!("Couldn't copy the Lightroom catalog. {e}"))?;
        }
    }
    let after = files.iter().map(|path| stamp(path)).collect::<Result<Vec<_>, _>>()?;
    if before != after {
        return Err(
            "The Lightroom library changed during review. Close Lightroom and try again.".into()
        );
    }
    let db = Connection::open_with_flags(
        snapshot.path().join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(read_sql)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;").map_err(read_sql)?;
    let mut catalog_id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut assets = BTreeMap::new();
    let mut albums = BTreeMap::new();
    let mut membership: HashMap<i64, Vec<(String, i64)>> = HashMap::new();
    let mut summary = Summary::default();
    let mut stmt = db
        .prepare(
            "SELECT d.fullDocId, d.type, coalesce(d.subtype, ''), r.content
         FROM docs d JOIN revs r ON r.sequence = d.winningRevSequence
         WHERE d.deleted = 0 AND coalesce(r.deleted, 0) = 0",
        )
        .map_err(read_sql)?;
    let mut rows = stmt.query([]).map_err(read_sql)?;
    while let Some(row) = rows.next().map_err(read_sql)? {
        check_canceled(cancel)?;
        let id: String = row.get(0).map_err(read_sql)?;
        let kind: String = row.get(1).map_err(read_sql)?;
        let subtype: String = row.get(2).map_err(read_sql)?;
        if kind == "catalog" {
            catalog_id = id;
            continue;
        }
        if !matches!(kind.as_str(), "asset" | "album" | "album_asset") {
            continue;
        }
        let content = match row.get_ref(3).map_err(read_sql)? {
            ValueRef::Blob(bytes) | ValueRef::Text(bytes) if bytes.len() <= 16 * 1024 * 1024 => {
                bytes
            }
            _ => {
                summary.skipped += 1;
                continue;
            }
        };
        let doc = match msgpack::decode(content) {
            Ok(doc) => doc,
            Err(_) => {
                summary.skipped += 1;
                continue;
            }
        };
        match (kind.as_str(), subtype.as_str()) {
            ("asset", "image" | "video") => {
                assets.insert(id, doc);
            }
            ("album", "collection" | "collection_set") => {
                albums.insert(
                    document_id(&id),
                    Album {
                        name: doc["name"]
                            .as_str()
                            .filter(|name| !name.trim().is_empty())
                            .unwrap_or("Lightroom album")
                            .into(),
                        parent: doc.pointer("/parent/id").and_then(Value::as_str).map(document_id),
                        set: subtype == "collection_set",
                        members: Vec::new(),
                    },
                );
            }
            ("album", "smart") => summary.smart += 1,
            ("album", _) => summary.other_collections += 1,
            ("album_asset", _) => {
                if let (Some(album), Some(asset)) = (
                    doc.pointer("/album/id").and_then(Value::as_str),
                    doc.pointer("/asset/id").and_then(Value::as_str),
                ) {
                    membership.entry(document_id(album)).or_default().push((
                        doc["order"].as_str().unwrap_or_default().to_owned(),
                        document_id(asset),
                    ));
                }
            }
            _ => {}
        }
    }
    if assets.is_empty() && albums.is_empty() {
        return Err("No supported photos or collections in this Lightroom catalog.".into());
    }
    for (id, album) in &mut albums {
        if let Some(mut members) = membership.remove(id) {
            members.sort();
            let mut seen = HashSet::new();
            album.members =
                members.into_iter().filter_map(|(_, id)| seen.insert(id).then_some(id)).collect();
        }
    }

    let wanted: HashSet<_> = assets
        .values()
        .filter_map(|doc| {
            Some((
                doc.pointer("/importSource/fileSize")?.as_u64()?,
                canonical_digest(doc.pointer("/importSource/sha256")?.as_str()?)?,
            ))
        })
        .collect();
    let sizes = wanted.iter().map(|(size, _)| *size).collect();
    let mut originals = HashMap::new();
    scan(&dir.join("originals"), &sizes, &wanted, &mut originals, cancel)?;
    if let Some(folder) = extra_originals {
        scan(folder, &sizes, &wanted, &mut originals, cancel)?;
    }
    let namespace = format!("{:x}", Sha256::digest(format!("cloud:{catalog_id}").as_bytes()));
    let name = package.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut migration = Migration {
        namespace,
        name,
        folders: Default::default(),
        images: BTreeMap::new(),
        albums,
        summary,
    };
    let mut copies: HashMap<(String, PathBuf), Vec<(String, String, i64)>> = HashMap::new();
    for (id, doc) in assets {
        check_canceled(cancel)?;
        let path = doc
            .pointer("/importSource/sha256")
            .and_then(Value::as_str)
            .and_then(canonical_digest)
            .and_then(|hash| originals.get(&hash));
        let Some(path) = path else {
            migration.summary.unavailable_cloud += 1;
            continue;
        };
        let Some(probe) = ingest::probe(path) else {
            migration.summary.skipped += 1;
            continue;
        };
        let local = document_id(&id);
        if let Some(group) =
            doc.pointer("/copy/copy_id").and_then(Value::as_str).filter(|value| !value.is_empty())
        {
            copies.entry((group.into(), path.clone())).or_default().push((
                doc["userCreated"].as_str().unwrap_or_default().into(),
                id.clone(),
                local,
            ));
        }
        let photo = photo(&doc, path, probe, &dir, &migration.name, &mut migration.summary);
        migration.folders.insert(photo.folder.clone());
        let key = format!("{}:{id}", migration.namespace);
        migration.images.insert(local, Image { key, master: None, photo });
    }
    for images in copies.values_mut() {
        images.sort();
        if let Some((_, _, master)) = images.first() {
            for (_, _, id) in images.iter().skip(1) {
                if let Some(copy) = migration.images.get_mut(id) {
                    copy.master = Some(*master);
                    copy.photo.copy_name = "Virtual Copy".into();
                }
            }
        }
    }
    Ok(migration)
}

fn scan(
    root: &Path,
    sizes: &HashSet<u64>,
    wanted: &HashSet<(u64, String)>,
    found: &mut HashMap<String, PathBuf>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        check_canceled(cancel)?;
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            check_canceled(cancel)?;
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
                    && !is_library(&path)
                {
                    dirs.push(path);
                }
            } else if kind.is_file() && ingest::is_photo(&path) {
                let Ok(meta) = entry.metadata() else { continue };
                let size = meta.len();
                if !sizes.contains(&size) {
                    continue;
                }
                let Ok(mut file) = File::open(&path) else { continue };
                let mut hash = Sha256::new();
                if std::io::copy(&mut file, &mut hash).ok() == Some(size) {
                    let key = format!("{:x}", hash.finalize());
                    if wanted.contains(&(size, key.clone())) {
                        found.entry(key).or_insert_with(|| path.canonicalize().unwrap_or(path));
                    }
                }
            }
        }
    }
    Ok(())
}

fn photo(
    doc: &Value,
    path: &Path,
    probe: ingest::FileInfo,
    dir: &Path,
    name: &str,
    summary: &mut Summary,
) -> Photo {
    let capture_time =
        doc["captureDate"].as_str().and_then(CaptureTime::parse_metadata).or(probe.capture_time);
    let (captured, captured_at) = CaptureTime::display_fields(capture_time);
    let aspect = probe
        .exif
        .dimensions
        .split_once('×')
        .and_then(|(width, height)| {
            let width = width.trim().parse::<f32>().ok()?;
            let height = height.trim().parse::<f32>().ok()?;
            (height > 0.0).then_some(width / height)
        })
        .unwrap_or(1.0);
    let file = probe.xmp.unwrap_or_default();
    let mut settings = file.settings;
    if doc.pointer("/develop/fromDefaults").and_then(Value::as_bool) != Some(true)
        && let Some(sha) = doc
            .pointer("/develop/xmpCameraRaw/sha256")
            .and_then(Value::as_str)
            .and_then(canonical_digest)
    {
        let path_to_settings = dir.join("settings").join(sha);
        let read = fs::metadata(&path_to_settings)
            .ok()
            .filter(|meta| meta.len() <= develop::MAX_BYTES as u64)
            .and_then(|_| fs::read_to_string(&path_to_settings).ok());
        let imported = read.as_deref().and_then(|text| {
            if text.trim_start_matches('\u{feff}').trim_start().starts_with('<') {
                let packet = crate::imaging::xmp::Xmp::parse(text.as_bytes()).ok()?;
                if let Ok(preset) = crate::presets::from_lightroom(text, "Lightroom") {
                    summary.omitted_develop.extend(preset.ignored);
                }
                Some(crate::metadata::extract(&packet, probe.as_shot, aspect).settings)
            } else {
                develop::read(
                    text,
                    probe.as_shot,
                    aspect,
                    raw::is_raw(path),
                    &mut summary.omitted_develop,
                )
            }
        });
        if let Some(develop) = imported {
            settings = develop;
        } else {
            summary.unread_develop += 1;
        }
    }
    let rating = records(doc, "ratings")
        .filter_map(|row| row["rating"].as_u64())
        .max()
        .map_or(file.rating, |rating| rating.min(5) as u8);
    let flag = records(doc, "reviews")
        .find_map(|row| match row["flag"].as_str() {
            Some("pick") => Some(Flag::Picked),
            Some("reject") => Some(Flag::Rejected),
            _ => None,
        })
        .unwrap_or_default();
    let location_edit = doc["location"].as_object().and_then(|location| {
        let gps =
            Gps::new(location.get("latitude")?.as_f64()?, location.get("longitude")?.as_f64()?)?;
        Some(Location { gps: Some(gps), source: Provenance::User })
    });
    let mut tags = Vec::new();
    strings(
        doc.pointer("/xmp/lr/hierarchicalSubject")
            .or_else(|| doc.pointer("/xmp/lr:hierarchicalSubject")),
        &mut tags,
    );
    let mut flat = Vec::new();
    strings(doc.pointer("/xmp/dc/subject").or_else(|| doc.pointer("/xmp/dc:subject")), &mut flat);
    for tag in flat {
        if !tags.iter().any(|path| keywords::leaf(path) == tag) {
            tags.push(tag);
        }
    }
    let tag_words = if tags.is_empty() { file.keywords } else { keywords::unique(tags) };
    let name_of_file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Photo {
        id: 0,
        name: name_of_file.clone(),
        folder: path.parent().unwrap_or(path).to_string_lossy().into_owned(),
        captured,
        captured_at,
        capture_time,
        exif: probe.exif,
        origin: Origin::File { path: path.to_owned() },
        settings,
        before_settings: None,
        rating,
        label: file.label,
        flag,
        quick_collection: false,
        keywords: tag_words,
        title: text(doc.pointer("/xmp/dc/title"))
            .filter(|title| title != &name_of_file)
            .unwrap_or(file.title),
        caption: text(doc.pointer("/xmp/dc/description")).unwrap_or(file.caption),
        details: file.details,
        plugin_fields: Default::default(),
        clip_edit: Default::default(),
        history: vec![HistoryEntry {
            key: "import".into(),
            label: "Import from Lightroom".into(),
            value: name.into(),
            settings,
        }],
        history_cursor: 0,
        history_limit: 0,
        snapshots: Vec::new(),
        import_batch: 0,
        file_size: path.metadata().ok().map(|meta| meta.len()),
        content_hash: None,
        as_shot: probe.as_shot,
        people: Vec::new(),
        location_edit,
        place_suggestion: None,
        xmp: Default::default(),
        copy_of: None,
        copy_name: String::new(),
        edited_at: None,
        proof: None,
    }
}

fn records<'a>(doc: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    doc[key].as_object().into_iter().flat_map(|entries| entries.values())
}

fn text(value: Option<&Value>) -> Option<String> {
    let mut words = Vec::new();
    strings(value, &mut words);
    words.into_iter().next()
}

fn strings(value: Option<&Value>, out: &mut Vec<String>) {
    match value {
        Some(Value::String(word)) if !word.trim().is_empty() => out.push(word.trim().to_owned()),
        Some(Value::Array(values)) => values.iter().for_each(|value| strings(Some(value), out)),
        Some(Value::Object(values)) => values.values().for_each(|value| strings(Some(value), out)),
        _ => {}
    }
}
