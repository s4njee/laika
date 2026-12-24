//! Durable, versioned local image descriptors. Queries stream the index without loading photos.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Db, PhotoId, err, params};
use crate::imaging::detect::{IMAGE_DIMENSIONS, ImageDescriptor};

const VERSION: i64 = 1;
const COLUMNS: &str = "photo, vector, norm, horizontal, vertical, colour, aspect, detail";

pub(crate) struct SimilarMatches {
    pub ranked: Vec<PhotoId>,
    pub duplicates: Vec<(PhotoId, f32)>,
}

impl Db {
    #[cfg(test)]
    pub(crate) fn indexed_similar_photos(&self) -> Result<HashSet<PhotoId>, String> {
        indexed_photos(&self.conn)
    }

    #[cfg(test)]
    pub(crate) fn similar_photos(
        &self,
        id: PhotoId,
        cancel: &AtomicBool,
    ) -> Result<Option<SimilarMatches>, String> {
        photos_like(&self.conn, id, cancel)
    }

    pub(crate) fn similarity_bytes(&self) -> Result<u64, String> {
        self.conn
            .query_row(
                "SELECT CASE WHEN EXISTS (SELECT 1 FROM similarity)
                 THEN COALESCE((SELECT SUM(pgsize) FROM dbstat
                    WHERE name IN ('similarity', 'similarity_version') AND aggregate = TRUE), 0)
                 ELSE 0 END",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|bytes| bytes as u64)
            .map_err(err)
    }

    pub(crate) fn store_similar_photos(
        &mut self,
        batch: &[(PhotoId, ImageDescriptor)],
    ) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        {
            let mut upsert = tx.prepare(
                "INSERT OR REPLACE INTO similarity (photo, version, vector, norm, horizontal, vertical, colour, aspect, detail)
                 SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM photos WHERE id = ?1 AND copy_of IS NULL",
            ).map_err(err)?;
            for (id, feature) in batch {
                upsert
                    .execute(params![
                        *id as i64,
                        VERSION,
                        feature.vector.as_slice(),
                        feature.norm,
                        feature.horizontal as i64,
                        feature.vertical as i64,
                        feature.colour.as_slice(),
                        feature.aspect,
                        feature.detail
                    ])
                    .map_err(err)?;
            }
        }
        tx.commit().map_err(err)
    }
}

/// A WAL reader lets searches see the last committed index while catalog edits save.
pub(crate) struct SimilarityReader(rusqlite::Connection);

impl SimilarityReader {
    pub(crate) fn open(path: &std::path::Path) -> Result<Self, String> {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(err)?;
        conn.busy_timeout(std::time::Duration::from_millis(250))
            .map_err(err)?;
        conn.pragma_update(None, "mmap_size", 128 * 1024 * 1024)
            .map_err(err)?;
        Ok(Self(conn))
    }

    pub(crate) fn indexed_photos(&self) -> Result<HashSet<PhotoId>, String> {
        indexed_photos(&self.0)
    }

    pub(crate) fn photos_like(
        &self,
        id: PhotoId,
        cancel: &AtomicBool,
    ) -> Result<Option<SimilarMatches>, String> {
        photos_like(&self.0, id, cancel)
    }
}

fn indexed_photos(conn: &rusqlite::Connection) -> Result<HashSet<PhotoId>, String> {
    let mut query = conn
        .prepare("SELECT photo FROM similarity WHERE version = ?1")
        .map_err(err)?;
    query
        .query_map([VERSION], |row| {
            row.get::<_, i64>(0).map(|id| id as PhotoId)
        })
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)
}

fn photos_like(
    conn: &rusqlite::Connection,
    id: PhotoId,
    cancel: &AtomicBool,
) -> Result<Option<SimilarMatches>, String> {
    let sql = format!("SELECT {COLUMNS} FROM similarity WHERE photo = ?1 AND version = ?2");
    let anchor = conn.query_row(&sql, params![id as i64, VERSION], |row| {
        let vector = row.get::<_, Vec<u8>>(1)?;
        let colour = row.get::<_, Vec<u8>>(5)?;
        Ok((
            vector,
            row.get::<_, f32>(2)?,
            row.get::<_, i64>(3)? as u64,
            row.get::<_, i64>(4)? as u64,
            colour,
            row.get::<_, f32>(6)?,
            row.get::<_, f32>(7)?,
        ))
    });
    let (target, target_norm, horizontal, vertical, colour, aspect, detail) = match anchor {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(error) => return Err(err(error)),
    };
    if target.len() != IMAGE_DIMENSIONS
        || colour.len() != 48
        || !target_norm.is_finite()
        || target_norm <= 0.0
    {
        return Err("The selected photo has an invalid similarity index entry.".into());
    }
    let sql = format!("SELECT {COLUMNS} FROM similarity NOT INDEXED WHERE version = ?1");
    let mut statement = conn.prepare_cached(&sql).map_err(err)?;
    let mut rows = statement.query([VERSION]).map_err(err)?;
    let mut ranked = Vec::new();
    let mut duplicates = vec![(id, detail)];
    while let Some(row) = rows.next().map_err(err)? {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let photo = row.get::<_, i64>(0).map_err(err)? as PhotoId;
        if photo == id {
            continue;
        }
        let vector = row.get_ref(1).map_err(err)?.as_blob().map_err(err)?;
        let norm = row.get::<_, f32>(2).map_err(err)?;
        if vector.len() != IMAGE_DIMENSIONS || !norm.is_finite() || norm <= 0.0 {
            continue;
        }
        let semantic = dot(&target, vector) as f32 / (target_norm * norm);
        let h = row.get::<_, i64>(3).map_err(err)? as u64;
        let v = row.get::<_, i64>(4).map_err(err)? as u64;
        let distance = (h ^ horizontal).count_ones() + (v ^ vertical).count_ones();
        let other_colour = row.get_ref(5).map_err(err)?.as_blob().map_err(err)?;
        if other_colour.len() != colour.len() {
            continue;
        }
        let colour_distance = colour
            .iter()
            .zip(other_colour)
            .map(|(&a, &b)| u32::from(a.abs_diff(b)))
            .sum::<u32>();
        let appearance = 1.0 - distance as f32 / 128.0;
        let tone = 1.0 - colour_distance as f32 / (255.0 * 48.0);
        let score = 0.84 * semantic + 0.11 * appearance + 0.05 * tone;
        if score >= 0.35 {
            ranked.push((photo, score));
        }
        // A close spatial and colour match can survive the blur that changes a classifier's
        // features. Allow less leeway as the spatial difference grows.
        if semantic >= 0.90 + distance as f32 * 0.004
            && distance <= 10
            && colour_distance <= 48 * 13
            && (row.get::<_, f32>(6).map_err(err)? / aspect - 1.0).abs() <= 0.045
        {
            duplicates.push((photo, row.get::<_, f32>(7).map_err(err)?));
        }
    }
    let order =
        |a: &(PhotoId, f32), b: &(PhotoId, f32)| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0));
    if ranked.len() > 100 {
        ranked.select_nth_unstable_by(100, order);
        ranked.truncate(100);
    }
    ranked.sort_unstable_by(order);
    let ranked: Vec<_> = ranked.into_iter().map(|(photo, _)| photo).collect();
    let visible: HashSet<_> = ranked.iter().copied().collect();
    duplicates.retain(|(photo, _)| *photo == id || visible.contains(photo));
    duplicates.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(Some(SimilarMatches { ranked, duplicates }))
}

fn dot(a: &[u8], b: &[u8]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(&a, &b)| u32::from(a) * u32::from(b))
        .sum()
}
