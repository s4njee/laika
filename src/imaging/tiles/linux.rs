//! Keep one open RAW for the tile workers. Sequential codecs use the existing decoded-image cache.

use super::{Region, whole};
use crate::imaging::raw::{is_raw, tile::Decoder};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

type FileVersion = (PathBuf, Option<SystemTime>, u64);
static OPEN: Mutex<Option<(FileVersion, Arc<Decoder>)>> = Mutex::new(None);

fn decoder(path: &Path, level: u32) -> Option<Arc<Decoder>> {
    if level != 0 || !is_raw(path) {
        return None;
    }
    let meta = path.metadata().ok()?;
    let mut state = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let stamp = (meta.modified().ok(), meta.len());
    if let Some(((file, modified, length), decoder)) = state.as_ref()
        && file == path
        && (*modified, *length) == stamp
    {
        return Some(decoder.clone());
    }
    let decoder = Arc::new(Decoder::open(path).ok()?);
    *state = Some(((path.to_path_buf(), stamp.0, stamp.1), decoder.clone()));
    whole::evict_other(path);
    Some(decoder)
}

pub fn level_size(path: &Path, level: u32) -> Result<(u32, u32), String> {
    match decoder(path, level).and_then(|decoder| decoder.size()) {
        Some(size) => Ok(size),
        None => whole::level_size(path, level),
    }
}

pub fn render_region(path: &Path, level: u32, x: i64, y: i64, width: u32, height: u32) -> Result<Region, String> {
    match decoder(path, level).and_then(|decoder| decoder.render(x, y, width, height)) {
        Some(source) => Ok(Region { source }),
        None => whole::render_region(path, level, x, y, width, height),
    }
}
