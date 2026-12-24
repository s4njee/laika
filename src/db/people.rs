//! Catalog queries for W22. Scan results refer to photo IDs and are removed with their photo.

use std::collections::{HashMap, HashSet};

use super::{Catalog, Db, PhotoId, Transaction, err, params};
use crate::people::{Face, FaceId};
use crate::settings::{CATALOG_META_KEY, CatalogSettings, PEOPLE_ENABLED};

pub(super) fn clear(tx: &Transaction<'_>) -> Result<(), String> {
    tx.execute("DELETE FROM people_scans", []).map_err(err)?;
    Ok(())
}

impl Db {
    pub(crate) fn clear_people(&mut self) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        clear(&tx)?;
        tx.commit().map_err(err)
    }

    pub(crate) fn people_scanned(&self) -> Result<HashSet<PhotoId>, String> {
        let mut query = self
            .conn
            .prepare("SELECT photo FROM people_scans")
            .map_err(err)?;
        query
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(err)?
            .map(|photo| photo.map(|id| id as PhotoId))
            .collect::<Result<_, _>>()
            .map_err(err)
    }

    pub(crate) fn read_people(&self) -> Result<Vec<Face>, String> {
        let mut query = self.conn.prepare(
            "SELECT photo, ordinal, bounds, embedding, thumbnail, name FROM people_faces ORDER BY photo, ordinal"
        ).map_err(err)?;
        query
            .query_map([], |row| {
                Ok((
                    FaceId {
                        photo: row.get::<_, i64>(0)? as PhotoId,
                        ordinal: row.get(1)?,
                    },
                    row.get::<_, String>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .map_err(err)?
            .map(|row| {
                let (id, bounds, bytes, thumbnail, name) = row.map_err(err)?;
                let bounds = serde_json::from_str(&bounds).map_err(err)?;
                let embedding =
                    Face::decode_embedding(&bytes).ok_or("Invalid stored face embedding")?;
                Ok(Face {
                    id,
                    bounds,
                    embedding,
                    thumbnail,
                    name,
                })
            })
            .collect()
    }

    pub(super) fn load_people_names(&self, catalog: &mut Catalog) -> Result<(), String> {
        let settings = CatalogSettings::from_meta(self.meta(CATALOG_META_KEY));
        if settings.override_value(&PEOPLE_ENABLED) != Some(true) {
            return Ok(());
        }
        let mut query = self.conn.prepare(
            "SELECT DISTINCT photo, name FROM people_faces WHERE name IS NOT NULL ORDER BY name"
        ).map_err(err)?;
        let mut names = HashMap::<PhotoId, Vec<String>>::new();
        for item in query
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)? as PhotoId, row.get::<_, String>(1)?))
            })
            .map_err(err)?
        {
            let (id, name) = item.map_err(err)?;
            names.entry(id).or_default().push(name);
        }
        let projection: Vec<_> = catalog
            .photos()
            .iter()
            .filter_map(|photo| {
                names
                    .get(&photo.master_id())
                    .map(|names| (photo.id, names.clone()))
            })
            .collect();
        for (id, names) in projection {
            catalog.photo_mut(id).people = names;
        }
        Ok(())
    }

    pub(crate) fn store_people_scans(
        &mut self,
        batch: &[(PhotoId, Vec<Face>)],
    ) -> Result<(), String> {
        let settings = CatalogSettings::from_meta(self.meta(CATALOG_META_KEY));
        if settings.override_value(&PEOPLE_ENABLED) != Some(true) {
            return Err("People indexing has been turned off for this catalog.".into());
        }
        let tx = self.conn.transaction().map_err(err)?;
        for (photo, faces) in batch {
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO people_scans(photo) SELECT id FROM photos WHERE id = ?1",
                    [*photo as i64],
                )
                .map_err(err)?;
            if inserted == 0 {
                continue;
            }
            for face in faces {
                let bounds = serde_json::to_string(&face.bounds).map_err(err)?;
                tx.execute(
                    "INSERT INTO people_faces(photo, ordinal, bounds, embedding, thumbnail) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![*photo as i64, face.id.ordinal, bounds, face.encode_embedding(), face.thumbnail],
                ).map_err(err)?;
            }
        }
        tx.commit().map_err(err)
    }

    pub(crate) fn name_face(&self, id: FaceId, name: Option<&str>) -> Result<bool, String> {
        self.conn
            .execute(
                "UPDATE people_faces SET name = ?3 WHERE photo = ?1 AND ordinal = ?2",
                params![id.photo as i64, id.ordinal, name],
            )
            .map(|changed| changed != 0)
            .map_err(err)
    }
}
