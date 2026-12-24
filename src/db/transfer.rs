//! Persistent identities and atomic writes for split and merged catalogs.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::*;

#[derive(Clone)]
pub(crate) struct TransferPhoto {
    pub uid: String,
    pub baseline: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct TransferCollection {
    pub definition: Value,
    pub members: BTreeSet<String>,
}

pub(crate) struct TransferIndex {
    pub namespace: String,
    pub photos: HashMap<PhotoId, TransferPhoto>,
    pub links: HashMap<String, PhotoId>,
    pub versions: HashMap<(String, String), PhotoId>,
    pub collections: BTreeMap<String, String>,
    pub collection_base: BTreeMap<String, TransferCollection>,
}

impl TransferIndex {
    pub fn collection_key(&self, id: &str) -> String {
        self.collections
            .get(id)
            .cloned()
            .unwrap_or_else(|| format!("{}/{id}", self.namespace))
    }
}

#[derive(Default)]
pub(crate) struct TransferWrite {
    pub photos: Vec<(PhotoId, TransferPhoto)>,
    pub links: Vec<(String, PhotoId)>,
    pub versions: Vec<(String, String, PhotoId)>,
    pub collections: BTreeMap<String, String>,
    pub collection_base: Option<BTreeMap<String, TransferCollection>>,
}

/// Only state that can be edited in the catalog. Paths, local row numbers, and sync state
/// can change when a package moves without making the photo a conflict.
pub(crate) fn revision(photo: &Photo) -> String {
    let state = json!({
        "develop": photo_settings_to_json(photo),
        "history": history_to_json(&photo.history),
        "history_cursor": photo.history_cursor,
        "snapshots": snapshots_to_json(&photo.snapshots),
        "capture": photo.capture_time.map(|at| (at.local_seconds(), at.offset_seconds())),
        "location": photo.location_edit.map(crate::geo::Location::to_json),
        "place": photo.place_suggestion.as_ref().map(|place| place.to_json()),
        "rating": photo.rating,
        "picked": photo.picked(),
        "rejected": photo.rejected(),
        "label": photo.label,
        "quick_collection": photo.quick_collection,
        "keywords": photo.keywords,
        "title": photo.title,
        "caption": photo.caption,
        "details": photo.catalog_metadata_json(),
        "copy_name": photo.copy_name,
        "proof": photo.proof.as_ref().map(|proof| proof.to_json()),
    });
    format!("{:x}", Sha256::digest(state.to_string()))
}

impl Db {
    /// The staging directory is private and won't be published until its writer is closed.
    pub(crate) fn finish_export(self) -> Result<(), String> {
        let lock = super::super::catalog_lock::lock_path(&self.path);
        drop(self);
        std::fs::remove_file(lock).map_err(err)
    }

    /// Read a consistent SQLite snapshot, including an existing WAL, without taking over
    /// the incoming catalog or writing migrations to its file.
    pub(crate) fn open_transfer(path: &Path) -> Result<(Self, Catalog), String> {
        let staged = Self::staged_backup(path)
            .map_err(|error| format!("Couldn’t read {}. {error}", path.display()))?;
        let catalog = staged
            .load_at(path)?
            .ok_or_else(|| "The incoming file has no catalog.".to_string())?;
        Ok((staged, catalog))
    }

    pub(crate) fn transfer_index(&self) -> Result<TransferIndex, String> {
        let mut photos = self
            .conn
            .prepare("SELECT photo, uid, baseline FROM transfer_photos")
            .map_err(err)?;
        let photos = photos
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as PhotoId,
                    TransferPhoto {
                        uid: row.get(1)?,
                        baseline: row.get(2)?,
                    },
                ))
            })
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let mut links = self
            .conn
            .prepare("SELECT uid, photo FROM transfer_links")
            .map_err(err)?;
        let links = links
            .query_map([], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? as PhotoId))
            })
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let mut versions = self
            .conn
            .prepare("SELECT uid, revision, photo FROM transfer_versions")
            .map_err(err)?;
        let versions = versions
            .query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?), row.get::<_, i64>(2)? as PhotoId))
            })
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let namespace = self
            .meta("transfer_catalog_uid")
            .ok_or_else(|| "The catalog is missing its transfer identity.".to_string())?;
        let collections = self
            .meta("transfer_collections")
            .map(|value| serde_json::from_str(&value).map_err(err))
            .transpose()?
            .unwrap_or_default();
        let collection_base = self
            .meta("transfer_collection_base")
            .map(|value| serde_json::from_str(&value).map_err(err))
            .transpose()?
            .unwrap_or_default();
        Ok(TransferIndex {
            namespace,
            photos,
            links,
            versions,
            collections,
            collection_base,
        })
    }

    pub(crate) fn write_transfer(
        &mut self,
        batch: &WriteBatch,
        transfer: &TransferWrite,
        source: &Self,
    ) -> Result<(), String> {
        let mut copied = HashSet::new();
        self.write_with(batch, |tx| {
            for (photo, identity) in &transfer.photos {
                tx.execute("UPDATE transfer_photos SET uid = ?1, baseline = ?2 WHERE photo = ?3",
                    params![identity.uid, identity.baseline, *photo as i64]).map_err(err)?;
            }
            for (uid, photo) in &transfer.links {
                tx.execute("INSERT OR REPLACE INTO transfer_links (uid, photo) VALUES (?1, ?2)",
                    params![uid, *photo as i64]).map_err(err)?;
            }
            for (uid, revision, photo) in &transfer.versions {
                tx.execute("INSERT OR REPLACE INTO transfer_versions (uid, revision, photo) VALUES (?1, ?2, ?3)",
                    params![uid, revision, *photo as i64]).map_err(err)?;
            }
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('transfer_collections', ?1)",
                [serde_json::to_string(&transfer.collections).map_err(err)?]).map_err(err)?;
            if let Some(base) = &transfer.collection_base {
                tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('transfer_collection_base', ?1)",
                    [serde_json::to_string(base).map_err(err)?]).map_err(err)?;
            }
            // The incoming snapshot is a temporary database. Copy the coverage data used by
            // these settings, including undo history and snapshots, before committing the rows.
            let mut select = source.conn.prepare("SELECT width, height, png FROM mask_maps WHERE id = ?1").map_err(err)?;
            let mut insert = tx.prepare("INSERT OR IGNORE INTO mask_maps (id, width, height, png) VALUES (?1, ?2, ?3, ?4)").map_err(err)?;
            for photo in &batch.photos {
                for id in photo_mask_sets(photo).flat_map(|set| set.get().maps()) {
                    if !copied.insert(id) {
                        continue;
                    }
                    let key = id.to_hex();
                    let packed = select.query_row([&key], |row| {
                        Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?, row.get::<_, Vec<u8>>(2)?))
                    }).optional().map_err(err)?;
                    if let Some((width, height, png)) = packed {
                        insert.execute(params![key, width, height, png]).map_err(err)?;
                    }
                }
            }
            Ok(())
        })?;
        // The reader queries the file on demand. Clearing settled sets lets it see maps
        // installed by the transfer on the next save without reopening the catalog.
        self.maps.settled.clear();
        Ok(())
    }
}
