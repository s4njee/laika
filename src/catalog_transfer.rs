//! Export a portable subset and reconcile its photos with a destination catalog.

mod panel;
mod portable;

pub(crate) use panel::TransferDialog;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::catalog::{Catalog, Collection, Origin, Photo, PhotoId};
use crate::db::{
    BUNDLED_ORIGINALS, CatalogMeta, Db, TransferCollection, TransferIndex, TransferPhoto,
    TransferWrite, WriteBatch, revision,
};
use crate::smart_preview::{self, Proxies};

const PACKAGE_MARKER: &str = ".laika-catalog-package";
const PACKAGE_CATALOG: &str = "Catalog.laika";

pub(crate) fn is_package(folder: &Path) -> bool {
    folder.join(PACKAGE_MARKER).is_file()
}

pub(crate) fn package_catalog(folder: &Path) -> Option<PathBuf> {
    is_package(folder).then(|| folder.join(PACKAGE_CATALOG))
}

fn io(path: &Path, error: std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    let parent = to.parent().ok_or("Choose a destination folder.")?;
    fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
    fs::copy(from, to).map_err(|e| io(from, e))?;
    Ok(())
}

fn original_in(
    root: &Path,
    photo: &Photo,
    identity: &TransferPhoto,
) -> Result<Option<PathBuf>, String> {
    let Some(path) = photo.origin.path() else {
        return Ok(None);
    };
    let name = path.file_name().ok_or("An original has no filename.")?;
    if !identity.uid.bytes().all(|byte| byte.is_ascii_hexdigit()) || identity.uid.len() != 32 {
        return Err("The catalog contains an invalid photo identity.".into());
    }
    let to = root.join(BUNDLED_ORIGINALS).join(&identity.uid).join(name);
    copy_file(path, &to)?;
    Ok(Some(to))
}

fn move_origin(photo: &mut Photo, path: PathBuf) {
    // A copied original is owned by the catalog package, even when it came from Apple Photos.
    // Keep the imported folder label used by smart collections.
    photo.origin = Origin::File { path };
    photo.xmp = Default::default();
}

fn catalog_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Exported Catalog".into())
}

#[derive(Clone, Copy, Default)]
struct ExportOptions {
    originals: bool,
    previews: bool,
    portable: bool,
    rendered_jpegs: bool,
}

fn export(
    source: &Path,
    destination: &Path,
    mut ids: HashSet<PhotoId>,
    selected_collection: Option<String>,
    options: ExportOptions,
    source_previews: &Proxies,
) -> Result<usize, String> {
    let (source_db, catalog) = Db::open_transfer(source)?;
    let index = source_db.transfer_index()?;
    ids.retain(|id| catalog.contains(*id));
    let masters: Vec<_> = ids
        .iter()
        .filter_map(|id| catalog.photo(*id).copy_of)
        .collect();
    ids.extend(masters);
    if ids.is_empty() {
        return Err("Choose photos to export.".into());
    }

    let destination = std::path::absolute(destination).map_err(|e| io(destination, e))?;
    let parent = destination
        .parent()
        .ok_or("Choose a location for the catalog package.")?;
    // SQLite canonicalizes its own path. Stage originals under the same directory
    // spelling so they are stored relative to the catalog even through a symlink.
    let parent = parent.canonicalize().map_err(|e| io(parent, e))?;
    let destination = parent.join(
        destination
            .file_name()
            .ok_or("Choose a name for the catalog package.")?,
    );
    if destination.try_exists().map_err(|e| io(&destination, e))? {
        return Err("Choose a new name for the catalog package.".into());
    }
    let stage = tempfile::Builder::new()
        .prefix(".laika-catalog-")
        .tempdir_in(&parent)
        .map_err(|e| io(&parent, e))?;
    let path = stage.path().join(PACKAGE_CATALOG);
    let marker = stage.path().join(PACKAGE_MARKER);
    fs::write(&marker, b"Laika catalog package\n").map_err(|e| io(&marker, e))?;
    let previews = Proxies::portable(&path);
    let mut meta = CatalogMeta::of(&catalog);
    meta.name = catalog_name(&destination);
    meta.follows = None;
    meta.shown_folders.clear();
    meta.settings = Default::default();
    meta.timeline_events = Default::default();
    meta.albums = Default::default();
    meta.stacks.keep(|id| ids.contains(&id));

    // Keep collections that intersect the export and the sets containing those collections.
    let mut included = HashSet::new();
    for collection in &mut meta.collections {
        collection.members.retain(|id| ids.contains(id));
        if !collection.members.is_empty()
            || selected_collection.as_ref() == Some(&collection.id)
            || collection.smart.as_ref().is_some_and(|_| {
                let source = crate::catalog::Source::Collection(collection.id.clone());
                let matches = catalog.matcher(&source);
                ids.iter().any(|id| matches(catalog.photo(*id)))
            })
        {
            included.insert(collection.id.clone());
        }
    }
    let parents: HashMap<_, _> = meta
        .collections
        .iter()
        .filter_map(|c| Some((c.id.clone(), c.parent.clone()?)))
        .collect();
    for collection in included.clone() {
        let mut current = &collection;
        while let Some(parent) = parents.get(current) {
            if !included.insert(parent.clone()) {
                break;
            }
            current = parent;
        }
    }
    meta.collections.retain(|c| included.contains(&c.id));
    meta.target = meta.target.filter(|id| included.contains(id));

    let mut transfer = TransferWrite::default();
    transfer.collections.extend(
        meta.collections
            .iter()
            .map(|c| (c.id.clone(), index.collection_key(&c.id))),
    );
    transfer.collection_base = Some(
        meta.collections
            .iter()
            .map(|c| {
                let base = TransferCollection {
                    definition: collection_definition(c, |id| index.collection_key(id)),
                    members: c
                        .members
                        .iter()
                        .filter_map(|id| index.photos.get(id).map(|p| p.uid.clone()))
                        .collect(),
                };
                (c.id.clone(), base)
            })
            .collect(),
    );
    transfer.links.extend(
        index
            .links
            .iter()
            .filter(|(_, id)| ids.contains(id))
            .map(|(uid, id)| (uid.clone(), *id)),
    );
    transfer.versions.extend(
        index
            .versions
            .iter()
            .filter(|(_, id)| ids.contains(id))
            .map(|((uid, rev), id)| (uid.clone(), rev.clone(), *id)),
    );

    let mut photos = Vec::new();
    let mut bundled = HashMap::new();
    for photo in catalog
        .photos()
        .iter()
        .filter(|p| ids.contains(&p.id) && p.copy_of.is_none())
    {
        if options.originals {
            let identity = index
                .photos
                .get(&photo.id)
                .ok_or("A selected photo is missing its transfer identity.")?;
            if let Some(path) = original_in(stage.path(), photo, identity)? {
                bundled.insert(photo.id, path);
            }
        }
    }
    for source_photo in catalog.photos().iter().filter(|p| ids.contains(&p.id)) {
        let mut photo = source_photo.clone();
        let mut identity = index
            .photos
            .get(&photo.id)
            .cloned()
            .ok_or("A selected photo is missing its transfer identity.")?;
        identity.baseline = Some(revision(&photo));
        transfer.photos.push((photo.id, identity));
        if let Some(new_path) = bundled.get(&photo.copy_of.unwrap_or(photo.id)) {
            move_origin(&mut photo, new_path.clone());
        } else if let Some(path) = photo.origin.path().filter(|path| !path.is_absolute()) {
            let path = std::path::absolute(path).map_err(|e| io(path, e))?;
            match &mut photo.origin {
                Origin::File { path: old } | Origin::ApplePhotos { path: old, .. } => *old = path,
                Origin::Sample(_) => {}
            }
        }
        if options.previews && photo.copy_of.is_none() {
            export_preview(source_photo, &photo, source_previews, &previews)?;
        }
        photos.push(photo);
    }
    let (mut db, _) = Db::create(&path, &meta.name)?;
    db.write_transfer(
        &WriteBatch {
            photos,
            meta: Some(meta),
            ..Default::default()
        },
        &transfer,
        &source_db,
    )?;
    db.finish_export()?;
    if options.portable || options.rendered_jpegs {
        portable::write(stage.path(), &catalog, &ids, &bundled, options.rendered_jpegs, source_previews)?;
    }
    // Reserve the name ourselves. POSIX rename can replace an empty directory, so an
    // existing destination must be rejected before publishing the completed staging folder.
    fs::create_dir(&destination).map_err(|e| io(&destination, e))?;
    if let Err(error) = fs::rename(stage.path(), &destination) {
        let _ = fs::remove_dir(&destination);
        return Err(io(&destination, error));
    }
    Ok(ids.len())
}

fn export_preview(
    source: &Photo,
    bundled: &Photo,
    from: &Proxies,
    to: &Proxies,
) -> Result<(), String> {
    let Some(destination) = to.path_of(&bundled.origin) else {
        return Ok(());
    };
    if let Some(source) = from.path_of(&source.origin).filter(|path| path.is_file()) {
        return copy_file(&source, &destination);
    }
    let path = source
        .origin
        .path()
        .ok_or("The photo has no original for its smart preview.")?;
    let image =
        crate::imaging::decode::decode_file(path, Some(smart_preview::EDGE)).map_err(|error| {
            format!(
                "Couldn’t build a smart preview for {}. {error}",
                source.name
            )
        })?;
    to.put(&bundled.origin, image)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Replace,
    KeepBoth,
    Skip,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    New,
    Changed { target: PhotoId, default: Choice },
    Unchanged(PhotoId),
}

#[derive(Clone)]
struct Row {
    id: PhotoId,
    revision: String,
    status: Status,
}

struct Review {
    source: PathBuf,
    source_db: Db,
    catalog: Catalog,
    index: TransferIndex,
    rows: Vec<Row>,
    destination: TransferIndex,
}

#[derive(Hash, PartialEq, Eq)]
enum Original {
    File(PathBuf),
    Apple(String),
    Sample(usize),
}

impl Original {
    fn of(photo: &Photo) -> Self {
        match &photo.origin {
            Origin::File { path } => Self::File(path.clone()),
            Origin::ApplePhotos { uuid, .. } => Self::Apple(uuid.clone()),
            Origin::Sample(i) => Self::Sample(*i),
        }
    }
}

fn unique_index<K: Eq + std::hash::Hash>(
    entries: impl IntoIterator<Item = (K, PhotoId)>,
) -> HashMap<K, Option<PhotoId>> {
    let mut found = HashMap::new();
    for (key, id) in entries {
        found
            .entry(key)
            .and_modify(|value| *value = None)
            .or_insert(Some(id));
    }
    found
}

impl Review {
    fn read(source: PathBuf, target: &Path) -> Result<Self, String> {
        let source = if source.is_dir() {
            source.join(PACKAGE_CATALOG)
        } else {
            source
        };
        let source = source.canonicalize().map_err(|e| io(&source, e))?;
        if target.canonicalize().is_ok_and(|path| path == source) {
            return Err("Choose a different Laika catalog to import.".into());
        }
        let (source_db, catalog) = Db::open_transfer(&source)?;
        let index = source_db.transfer_index()?;
        let (destination_db, destination_catalog) = Db::open_transfer(target)?;
        let destination = destination_db.transfer_index()?;
        let rows = Self::match_rows(&catalog, &index, &destination_catalog, &destination)?;
        Ok(Self {
            source,
            source_db,
            catalog,
            index,
            rows,
            destination,
        })
    }

    fn match_rows(
        incoming: &Catalog,
        index: &TransferIndex,
        target: &Catalog,
        destination: &TransferIndex,
    ) -> Result<Vec<Row>, String> {
        let originals = || {
            target
                .photos()
                .iter()
                .filter(|photo| photo.copy_of.is_none())
        };
        let origins = unique_index(originals().map(|p| (Original::of(p), p.id)));
        let hashes =
            unique_index(originals().filter_map(|p| Some((p.content_hash.as_deref()?, p.id))));
        let identities: HashMap<_, _> = destination
            .photos
            .iter()
            .map(|(id, p)| (p.uid.as_str(), *id))
            .collect();
        let mut aliases: HashMap<_, Vec<_>> = HashMap::new();
        for (uid, id) in &index.links {
            aliases.entry(*id).or_default().push(uid.as_str());
        }
        let known = |uid: &str| {
            identities
                .get(uid)
                .or_else(|| destination.links.get(uid))
                .copied()
        };
        let historical: HashSet<_> = incoming
            .photos()
            .iter()
            .filter_map(|p| {
                let identity = index.photos.get(&p.id)?;
                known(&identity.uid)
            })
            .collect();
        let mut heuristics = HashSet::new();
        let mut rows = Vec::new();
        for photo in incoming.photos() {
            let identity = index
                .photos
                .get(&photo.id)
                .ok_or("An incoming photo is missing its transfer identity.")?;
            let current = revision(photo);
            let exact = known(&identity.uid).or_else(|| {
                aliases.get(&photo.id).and_then(|uids| {
                    let matches: HashSet<_> = uids.iter().filter_map(|uid| known(uid)).collect();
                    (matches.len() == 1).then(|| *matches.iter().next().unwrap())
                })
            });
            let relocated = || {
                if photo.copy_of.is_some() {
                    return None;
                }
                let hash_match = photo
                    .content_hash
                    .as_deref()
                    .and_then(|hash| hashes.get(hash).copied().flatten());
                let path_match =
                    origins
                        .get(&Original::of(photo))
                        .copied()
                        .flatten()
                        .filter(|id| {
                            photo
                                .content_hash
                                .as_ref()
                                .zip(target.photo(*id).content_hash.as_ref())
                                .is_none_or(|(incoming, local)| incoming == local)
                        });
                path_match
                    .or(hash_match)
                    .filter(|id| !historical.contains(id) && heuristics.insert(*id))
            };
            let status = if let Some(&id) = destination
                .versions
                .get(&(identity.uid.clone(), current.clone()))
            {
                Status::Unchanged(id)
            } else if let Some(id) = exact.or_else(relocated) {
                let at_target = revision(target.photo(id));
                if current == at_target || identity.baseline.as_ref() == Some(&current) {
                    Status::Unchanged(id)
                } else {
                    let default = if identity.baseline.as_ref() == Some(&at_target) {
                        Choice::Replace
                    } else {
                        Choice::Skip
                    };
                    Status::Changed {
                        target: id,
                        default,
                    }
                }
            } else {
                Status::New
            };
            rows.push(Row {
                id: photo.id,
                revision: current,
                status,
            });
        }
        Ok(rows)
    }
}

#[derive(Default)]
struct Statistics {
    added: usize,
    replaced: usize,
    copies: usize,
    skipped: usize,
}

struct Merge {
    batch: WriteBatch,
    transfer: TransferWrite,
    assets: Option<tempfile::TempDir>,
    previews: Vec<(PathBuf, PathBuf)>,
    statistics: Statistics,
}

impl Review {
    fn prepare(
        &self,
        target: &Catalog,
        target_path: &Path,
        target_previews: &Proxies,
        choices: &HashMap<PhotoId, Choice>,
        next_id: PhotoId,
    ) -> Result<Merge, String> {
        // Allocate all incoming IDs first. A virtual copy can appear before its master.
        let mut next = next_id;
        let mut allocate = || {
            let id = next;
            next = next
                .checked_add(1)
                .ok_or("The destination catalog has run out of photo IDs.")?;
            Ok::<_, String>(id)
        };
        let mut ids = HashMap::new();
        let mut stats = Statistics::default();
        let mut both = HashMap::new();
        let mut new = HashSet::new();
        let mut replace = HashSet::new();
        let mut skip = HashSet::new();
        for row in &self.rows {
            let id = match row.status {
                Status::New => {
                    stats.added += 1;
                    new.insert(row.id);
                    allocate()?
                }
                Status::Unchanged(id) => id,
                Status::Changed { target, default } => {
                    match choices.get(&row.id).copied().unwrap_or(default) {
                        Choice::Replace => {
                            stats.replaced += 1;
                            replace.insert(row.id);
                            target
                        }
                        Choice::KeepBoth => {
                            stats.copies += 1;
                            both.insert(row.id, target);
                            allocate()?
                        }
                        Choice::Skip => {
                            stats.skipped += 1;
                            skip.insert(row.id);
                            target
                        }
                    }
                }
            };
            ids.insert(row.id, id);
        }

        let from = Proxies::portable(&self.source);
        let mut transfer = TransferWrite::default();
        let mut photos = Vec::new();
        let mut previews = Vec::new();
        let mut assets = None;
        let mut origins = HashMap::new();
        for row in self
            .rows
            .iter()
            .filter(|row| new.contains(&row.id) && self.catalog.photo(row.id).copy_of.is_none())
        {
            let photo = self.catalog.photo(row.id);
            if photo
                .origin
                .path()
                .is_some_and(|path| path.is_file() && self.bundled_path(path))
            {
                let parent = target_path
                    .parent()
                    .ok_or("Choose a destination catalog on disk.")?;
                if assets.is_none() {
                    assets = Some(
                        tempfile::Builder::new()
                            .prefix("Laika Catalog Originals ")
                            .tempdir_in(parent)
                            .map_err(|e| io(parent, e))?,
                    );
                }
                let identity = &self.index.photos[&row.id];
                if let Some(copied) = original_in(assets.as_ref().unwrap().path(), photo, identity)?
                {
                    origins.insert(row.id, copied);
                }
            }
        }

        for row in &self.rows {
            let source = self.catalog.photo(row.id);
            let id = ids[&row.id];
            let identity = &self.index.photos[&row.id];
            let mut photo = source.clone();
            photo.id = id;
            if new.contains(&row.id) {
                photo.import_batch = target.next_batch;
                photo.people.clear();
                photo.xmp = Default::default();
                photo.copy_of = source.copy_of.and_then(|master| ids.get(&master).copied());
                if let Some(master) = source.copy_of
                    && let Some(master_id) = both.get(&master).or_else(|| ids.get(&master))
                {
                    if target.contains(*master_id) {
                        let original = target.photo(*master_id);
                        photo.copy_of = Some(original.copy_of.unwrap_or(*master_id));
                        use_original(&mut photo, original);
                    }
                }
                if let Some(path) = origins.get(&source.copy_of.unwrap_or(row.id)) {
                    move_origin(&mut photo, path.clone());
                }
                // This catalog now owns the incoming identity, with fresh ancestry on export.
                transfer.photos.push((
                    id,
                    TransferPhoto {
                        uid: identity.uid.clone(),
                        baseline: None,
                    },
                ));
            } else if let Some(&existing) = both.get(&row.id) {
                let old = target.photo(existing);
                let master = target.photo(old.copy_of.unwrap_or(existing));
                photo.copy_of = Some(master.id);
                if photo.copy_name.is_empty() {
                    photo.copy_name = "Imported Copy".into();
                }
                photo.import_batch = target.next_batch;
                photo.people.clear();
                photo.xmp = Default::default();
                use_original(&mut photo, master);
                if self.destination.photos[&existing].uid != identity.uid {
                    transfer.links.push((identity.uid.clone(), existing));
                }
                transfer
                    .versions
                    .push((identity.uid.clone(), row.revision.clone(), id));
            } else {
                let old = target.photo(id);
                if !self
                    .destination
                    .versions
                    .contains_key(&(identity.uid.clone(), row.revision.clone()))
                    && self.destination.photos[&id].uid != identity.uid
                {
                    transfer.links.push((identity.uid.clone(), id));
                }
                photo.copy_of = old.copy_of;
                photo.import_batch = old.import_batch;
                photo.people.clone_from(&old.people);
                photo.xmp = old.xmp.clone();
                if replace.contains(&row.id) {
                    photo.xmp.capture_pending |= photo.capture_time != old.capture_time;
                    photo.xmp.location_pending |= photo.location_edit != old.location_edit;
                }
                use_original(&mut photo, old);
            }
            if !skip.contains(&row.id)
                && let (Some(path), Some(destination)) = (
                    from.path_of(&source.origin),
                    target_previews.path_of(&photo.origin),
                )
                && path.is_file()
                && !destination.is_file()
            {
                previews.push((path, destination));
            }
            if new.contains(&row.id) || replace.contains(&row.id) || both.contains_key(&row.id) {
                photos.push(photo);
            }
        }

        let mut meta = CatalogMeta::of(target);
        if stats.added + stats.copies > 0 {
            meta.next_batch = meta.next_batch.saturating_add(1);
        }
        transfer.collections = merge_collections(
            &mut meta,
            &self.catalog,
            &self.index,
            &self.destination,
            &ids,
        );
        meta.keyword_book.merge_catalog(&self.catalog.keyword_book);
        meta.stacks.merge_catalog(&self.catalog.stacks, &ids);
        for place in &self.catalog.saved_places {
            if !meta.saved_places.contains(place) {
                meta.saved_places.push(place.clone());
            }
        }
        Ok(Merge {
            batch: WriteBatch {
                photos,
                meta: Some(meta),
                ..Default::default()
            },
            transfer,
            assets,
            previews,
            statistics: stats,
        })
    }

    fn bundled_path(&self, path: &Path) -> bool {
        self.source
            .parent()
            .and_then(|parent| path.strip_prefix(parent).ok())
            .is_some_and(crate::db::bundled_original)
    }
}

fn use_original(photo: &mut Photo, original: &Photo) {
    photo.origin = original.origin.clone();
    photo.folder.clone_from(&original.folder);
    photo.name.clone_from(&original.name);
    photo.file_size = original.file_size;
    photo.content_hash.clone_from(&original.content_hash);
}

fn merge_collections(
    meta: &mut CatalogMeta,
    source: &Catalog,
    incoming: &TransferIndex,
    destination: &TransferIndex,
    ids: &HashMap<PhotoId, PhotoId>,
) -> BTreeMap<String, String> {
    let mut keys: BTreeMap<_, _> = meta
        .collections
        .iter()
        .map(|c| (c.id.clone(), destination.collection_key(&c.id)))
        .collect();
    let by_key: HashMap<_, _> = meta
        .collections
        .iter()
        .enumerate()
        .map(|(position, c)| (destination.collection_key(&c.id), position))
        .collect();
    let mut occupied: HashSet<_> = keys.keys().cloned().collect();
    let mut remap = HashMap::new();
    for collection in &source.collections {
        let key = incoming.collection_key(&collection.id);
        let id = if let Some(&position) = by_key.get(&key) {
            meta.collections[position].id.clone()
        } else {
            let id = loop {
                let candidate = format!("user:{}", meta.next_collection_id);
                meta.next_collection_id += 1;
                if occupied.insert(candidate.clone()) {
                    break candidate;
                }
            };
            keys.insert(id.clone(), key);
            id
        };
        remap.insert(collection.id.clone(), id);
    }
    let incoming_ids: HashMap<_, _> = incoming
        .photos
        .iter()
        .map(|(id, photo)| (photo.uid.as_str(), *id))
        .collect();
    let mut parent_changes = Vec::new();
    for collection in &source.collections {
        let key = incoming.collection_key(&collection.id);
        let parent = collection
            .parent
            .as_ref()
            .and_then(|id| remap.get(id))
            .cloned();
        if let Some(&position) = by_key.get(&key) {
            let local = &mut meta.collections[position];
            let base = incoming.collection_base.get(&collection.id);
            if let Some(base) = base {
                // A subset can remove membership only for photos it originally took with it.
                for uid in &base.members {
                    if let Some(source_id) = incoming_ids.get(uid.as_str())
                        && !collection.members.contains(source_id)
                        && let Some(target_id) = ids.get(source_id)
                    {
                        local.members.remove(target_id);
                    }
                }
                if base.definition
                    == collection_definition(local, |id| destination.collection_key(id))
                {
                    local.name.clone_from(&collection.name);
                    local.smart.clone_from(&collection.smart);
                    parent_changes.push((position, parent));
                }
            }
            local
                .members
                .extend(collection.members.iter().filter_map(|source_id| {
                    let target_id = *ids.get(source_id)?;
                    let was_member = base.is_some_and(|base| {
                        incoming
                            .photos
                            .get(source_id)
                            .is_some_and(|p| base.members.contains(&p.uid))
                    });
                    (!was_member || !destination.photos.contains_key(&target_id))
                        .then_some(target_id)
                }));
        } else {
            let mut local = collection.clone();
            local.id.clone_from(&remap[&collection.id]);
            local.members = collection
                .members
                .iter()
                .filter_map(|id| ids.get(id).copied())
                .collect();
            local.parent = parent;
            meta.collections.push(local);
        }
    }
    let positions: HashMap<_, _> = meta
        .collections
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.clone(), i))
        .collect();
    for (position, parent) in parent_changes {
        let mut ancestor = parent.as_ref();
        let mut visited = HashSet::from([position]);
        while let Some(index) = ancestor.and_then(|id| positions.get(id)).copied() {
            if !visited.insert(index) {
                break;
            }
            ancestor = meta.collections[index].parent.as_ref();
        }
        if ancestor.is_none() {
            meta.collections[position].parent = parent;
        }
    }
    keys
}

fn collection_definition(
    collection: &Collection,
    key: impl Fn(&str) -> String,
) -> serde_json::Value {
    serde_json::json!({
        "name": collection.name,
        "parent": collection.parent.as_deref().map(key),
        "set": collection.set,
        "group": collection.group,
        "smart": collection.smart.as_ref().map(crate::smart::Smart::to_json),
    })
}

fn install_previews(pairs: &[(PathBuf, PathBuf)]) -> usize {
    let _gate = crate::storage::Store::SmartPreviews.gate();
    pairs
        .iter()
        .filter(|(from, to)| {
            let result = (|| {
                if to.is_file() {
                    return Ok(());
                }
                let parent = to.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
                fs::create_dir_all(parent)?;
                let mut input = fs::File::open(from)?;
                let mut staged = tempfile::NamedTempFile::new_in(parent)?;
                std::io::copy(&mut input, staged.as_file_mut())?;
                match staged.persist_noclobber(to) {
                    Ok(_) => Ok(()),
                    Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(error) => Err(error.error),
                }
            })();
            if let Err(error) = result {
                log::warn!("Couldn’t import smart preview {}. {error}", from.display());
                true
            } else {
                false
            }
        })
        .count()
}

#[cfg(test)]
mod tests;
