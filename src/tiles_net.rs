//! Viewport-only raster tiles. An offline MBTiles archive is checked before any HTTP request.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui_pre::{Context, PathPromptOptions, Pixels, RenderImage, Size, Window};

use crate::settings::{MAP_ARCHIVE, MAP_ATTRIBUTION, MAP_CACHE_MB, MAP_CONSENTED_SOURCE, MAP_ONLINE, MAP_TILE_URL};
use crate::app::Laika;

pub(crate) const OSM: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
pub(crate) const OSM_CREDIT: &str = "© OpenStreetMap contributors · openstreetmap.org/copyright";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    z: u8,
    x: u32,
    y: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Provider {
    online: bool,
    cached: bool,
    url: String,
    archive: Option<PathBuf>,
    budget: u32,
}

#[derive(Default)]
pub(crate) struct Tiles {
    provider: Option<Provider>,
    current: HashMap<Key, Option<Arc<RenderImage>>>,
    pending: HashSet<Key>,
    wanted: HashSet<Key>,
    cancel: Arc<AtomicBool>,
    archive_attribution: Option<String>,
    archive_limits: Option<(u8, u8)>,
}

impl Tiles {
    pub(crate) fn reset(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        *self = Self::default();
    }
}

pub(crate) struct TileImage {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub image: Arc<RenderImage>,
}

pub(crate) fn valid_template(template: &str) -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return crate::network::tile_host(template).is_some();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        template.starts_with("https://") && template.len() <= 2048
            && !template.chars().any(char::is_whitespace)
            && ["{z}", "{x}", "{y}"].into_iter().all(|token| template.contains(token))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn offline(path: &Path, tile: Key) -> Option<Vec<u8>> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    let row = (1_u32 << tile.z) - tile.y - 1;
    db.query_row("SELECT tile_data FROM tiles WHERE zoom_level=?1 AND tile_column=?2 AND tile_row=?3 AND length(tile_data) <= 2097152",
        rusqlite::params![tile.z, tile.x, row], |row| row.get(0)).ok()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn trim_cache(dir: &Path, bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            (metadata.is_file() && entry.path().extension().is_some_and(|ext| ext == "tile"))
                .then(|| (metadata.modified().ok(), metadata.len(), entry.path()))
        })
        .collect();
    let mut size: u64 = files.iter().map(|f| f.1).sum();
    if size <= bytes {
        return;
    }
    files.sort_unstable_by_key(|f| f.0);
    for (_, len, file) in files {
        if size <= bytes {
            break;
        }
        if std::fs::remove_file(file).is_ok() {
            size -= len;
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn load(network: &crate::network::Network, provider: &Provider, tile: Key, cancel: &AtomicBool) -> Option<Vec<u8>> {
    use crate::network::Request;
    if let Some(bytes) = provider
        .archive
        .as_deref()
        .and_then(|file| offline(file, tile))
    {
        return Some(bytes);
    }
    if !provider.cached || cancel.load(Ordering::Relaxed) {
        return None;
    }
    let store = crate::storage::Store::MapTiles;
    let name = format!(
        "{:016x}-{}-{}-{}.tile",
        std::hash::DefaultHasher::new().finish_for(&provider.url),
        tile.z,
        tile.x,
        tile.y
    );
    let path = store.app_dir().join(&name);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() <= 2_097_160
        && let Ok(mut bytes) = std::fs::read(&path)
        && let Some(expiry) = bytes
            .get(..8)
            .and_then(|head| head.try_into().ok())
            .map(u64::from_le_bytes)
        && now < expiry
    {
        if let Ok(file) = std::fs::File::open(&path) {
            let _ = file.set_modified(std::time::SystemTime::now());
        }
        return Some(bytes.split_off(8));
    }
    if !provider.online {
        return None;
    }
    let request = Request::Tile { template: &provider.url, z: tile.z, x: tile.x, y: tile.y, cancel };
    let response = network.get(request).ok()?;
    let cache_control = response.cache_control.as_str();
    let cacheable = !cache_control
        .split(',')
        .map(str::trim)
        .any(|value| matches!(value, "no-store" | "no-cache"));
    let max_age = cache_control
        .split(',')
        .find_map(|value| value.trim().strip_prefix("max-age=")?.parse::<u64>().ok())
        .unwrap_or(7 * 86400);
    let _gate = store.gate();
    let dir = store.app_dir();
    let path = dir.join(name);
    if cacheable
        && max_age > 0
        && provider.budget > 0
        && network.still_current(&response, request)
        && crate::map::image(&response.body).is_some()
        && std::fs::create_dir_all(&dir).is_ok()
        && let Ok(mut file) = tempfile::NamedTempFile::new_in(&dir)
    {
        use std::io::Write;
        if file
            .write_all(&now.saturating_add(max_age).to_le_bytes())
            .and_then(|_| file.write_all(&response.body))
            .is_ok()
        {
            file.persist(&path).ok();
            trim_cache(&dir, u64::from(provider.budget) * 1_048_576);
        }
    }
    Some(response.body)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
trait HashValue: std::hash::Hasher {
    fn finish_for(mut self, value: &str) -> u64
    where
        Self: Sized,
    {
        self.write(value.as_bytes());
        self.finish()
    }
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
impl HashValue for std::hash::DefaultHasher {}

impl Laika {
    pub(crate) fn visible_map_tiles(
        &mut self,
        center: (f64, f64),
        scale: f64,
        bounds: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<TileImage> {
        if !crate::map::SUPPORTED {
            return Vec::new();
        }
        let provider = Provider {
            online: self.online_map_tiles(),
            cached: self.can_use_cached_map_tiles(),
            url: self
                .prefs.get(&MAP_TILE_URL)
                .clone()
                .unwrap_or_else(|| OSM.into()),
            archive: self.prefs.get(&MAP_ARCHIVE).clone(),
            budget: self.prefs.value(&MAP_CACHE_MB),
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let network = self.network.clone();
        let state = &mut self.map.tiles;
        if state.provider.as_ref() != Some(&provider) {
            state.reset();
            state.provider = Some(provider.clone());
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if let Some(path) = &provider.archive {
                if let Ok(db) = rusqlite::Connection::open_with_flags(
                    path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                ) {
                    state.archive_attribution = db
                        .query_row(
                            "SELECT value FROM metadata WHERE name='attribution'",
                            [],
                            |row| row.get(0),
                        )
                        .ok();
                    state.archive_limits = db.query_row(
                        "SELECT (SELECT min(zoom_level) FROM tiles), (SELECT max(zoom_level) FROM tiles)",
                        [], |row| Ok((row.get(0)?, row.get(1)?)),
                    ).ok().filter(|&(min, max): &(u8, u8)| min <= max && max <= 22);
                }
            }
        }
        if (!provider.cached && provider.archive.is_none())
            || bounds.width.as_f32() < 1.0
            || scale < 256.0 * 32.0
        {
            return Vec::new();
        }
        let requested = (scale / 256.0).log2().round().clamp(0.0, 19.0) as u8;
        let z = if provider.online {
            requested
        } else if let Some((min, max)) = state.archive_limits {
            if requested < min {
                return Vec::new();
            }
            requested.min(max)
        } else {
            requested
        };
        let n = 1_i32 << z;
        let edge = 1.0 / f64::from(n);
        let half_w = f64::from(bounds.width.as_f32()) / scale * 0.5;
        let half_h = f64::from(bounds.height.as_f32()) / scale * 0.5;
        let start = |offset: f64| (offset / edge).floor() as i32;
        let mut wanted = Vec::new();
        for x in start(center.0 - half_w)..=start(center.0 + half_w) {
            for y in start(center.1 - half_h).max(0)..=start(center.1 + half_h).min(n - 1) {
                wanted.push(Key {
                    z,
                    x: x.rem_euclid(n) as u32,
                    y: y as u32,
                });
            }
        }
        wanted.sort_unstable_by_key(|key| {
            let cx = center.0 / edge;
            let dx = (key.x as f64 + 0.5 - cx + f64::from(n) * 0.5).rem_euclid(f64::from(n))
                - f64::from(n) * 0.5;
            let dy = key.y as f64 + 0.5 - center.1 / edge;
            (1000.0 * (dx * dx + dy * dy)) as u64
        });
        state.wanted = wanted.iter().copied().collect();
        if state.current.len() > 144 {
            state.current.retain(|key, _| state.wanted.contains(key));
        }
        let mut images = Vec::new();
        for key in wanted {
            if let Some(image) = state.current.get(&key) {
                images.extend(image.iter().map(|image| TileImage {
                    x: key.x as f64 * edge,
                    y: key.y as f64 * edge,
                    width: edge,
                    image: image.clone(),
                }));
                continue;
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if state.pending.len() < 4 && state.pending.insert(key) {
                let source = provider.clone();
                let cancel = state.cancel.clone();
                let task_cancel = cancel.clone();
                let network = network.clone();
                let task = cx.background_executor().spawn(async move {
                    load(&network, &source, key, &task_cancel).and_then(|bytes| crate::map::image(&bytes))
                });
                cx.spawn(async move |app, cx| {
                    let image = task.await;
                    app.update(cx, |app, cx| {
                        let state = &mut app.map.tiles;
                        if Arc::ptr_eq(&state.cancel, &cancel) {
                            state.pending.remove(&key);
                            state.current.insert(key, image);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        images
    }

    pub(crate) fn online_map_tiles(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.network.online_maps();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        false
    }

    fn can_use_cached_map_tiles(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.map_tile_consent() && !self.network.clearing_tiles();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        false
    }

    pub(crate) fn map_tile_consent(&self) -> bool {
        !self.safe_mode && self.prefs.value(&MAP_ONLINE)
            && self.prefs.get(&MAP_CONSENTED_SOURCE).as_deref()
                == Some(self.prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM))
    }

    pub(crate) fn map_attribution(&self) -> String {
        if self.map_tile_consent() {
            format!(
                "Made with Natural Earth · GeoNames · {}",
                self.prefs.get(&MAP_ATTRIBUTION).as_deref().unwrap_or(OSM_CREDIT)
            )
        } else if self.prefs.get(&MAP_ARCHIVE).is_some() {
            format!(
                "Made with Natural Earth · GeoNames · {}",
                self.map
                    .tiles
                    .archive_attribution
                    .as_deref()
                    .unwrap_or("Local tile archive")
            )
        } else {
            "Made with Natural Earth · GeoNames CC BY 4.0".into()
        }
    }

    pub(crate) fn toggle_map_online(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.online_map_tiles() {
            self.change_preferences(cx, |prefs| prefs.set(&MAP_ONLINE, false));
        } else {
            self.open_settings_at(MAP_ONLINE.definition.id, cx);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = cx;
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn set_map_consent(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_pre::{PromptButton, PromptLevel};

        if !on {
            self.change_preferences(cx, |prefs| prefs.set(&MAP_ONLINE, false));
            return;
        }
        let approved = self.prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM).to_owned();
        let Some(provider) = crate::network::tile_host(&approved) else {
            self.show_settings_notice("Choose a valid HTTPS map tile source first.", MAP_TILE_URL.definition, cx);
            return;
        };
        if self.prefs.get(&MAP_CONSENTED_SOURCE).as_deref() == Some(&approved) {
            self.enable_map_source(&approved, cx);
            return;
        }
        let detail = format!(
            "At detailed zoom levels, {provider} receives your IP address and the requested tile coordinates. Photos and metadata stay on this device."
        );
        let answer = window.prompt(PromptLevel::Info, "Enable online map detail?", Some(&detail), &[
            PromptButton::ok("Enable Online Detail"), PromptButton::cancel("Cancel"),
        ], cx);
        cx.spawn(async move |app, cx| {
            if answer.await.ok() == Some(0) {
                let _ = app.update(cx, |app, cx| app.enable_map_source(&approved, cx));
            }
        }).detach();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn enable_map_source(&mut self, approved: &str, cx: &mut Context<Self>) {
        self.change_preferences(cx, |prefs| {
            if prefs.get(&MAP_TILE_URL).as_deref().unwrap_or(OSM) == approved {
                prefs.set(&MAP_ONLINE, true);
                prefs.set(&MAP_CONSENTED_SOURCE, Some(approved.to_owned()));
            }
        });
    }

    pub(crate) fn configure_map_tiles(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.open_settings_at(MAP_TILE_URL.definition.id, cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = cx;
    }

    pub(crate) fn open_map_archive(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose MBTiles archive".into()),
        });
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            app.update(cx, |app, cx| {
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mbtiles"))
                {
                    app.show_notice("Choose a raster MBTiles archive.", cx);
                    return;
                }
                app.change_preferences(cx, |prefs| prefs.set(&MAP_ARCHIVE, Some(path)));
                app.map.tiles.reset();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Laika {
    pub(crate) fn trim_map_cache(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let bytes = u64::from(self.prefs.value(&MAP_CACHE_MB)) * 1_048_576;
            cx.background_executor()
                .spawn(async move {
                    let store = crate::storage::Store::MapTiles;
                    let _gate = store.gate();
                    trim_cache(&store.app_dir(), bytes);
                })
                .detach();
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "live map detail smoke test contacts the tile provider"]
    fn live_street_tile_decodes() {
        let mut prefs = crate::settings::Prefs::default();
        prefs.set(&MAP_ONLINE, true);
        prefs.set(&MAP_CONSENTED_SOURCE, Some(OSM.into()));
        let network = crate::network::Network::new(&prefs, false, None);
        let provider = Provider {
            archive: None,
            online: true,
            cached: true,
            url: OSM.into(),
            budget: 0,
        };
        let tile = Key {
            z: 18,
            x: 130337,
            y: 86058,
        };
        let started = std::time::Instant::now();
        let image = load(&network, &provider, tile, &AtomicBool::new(false))
            .and_then(|bytes| crate::map::image(&bytes))
            .expect("street tile at a public test location");
        let pixels = image.size(0);
        assert_eq!((pixels.width.0, pixels.height.0), (256, 256));
        println!(
            "Street tile fetched and decoded in {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    #[test]
    fn tile_archive_works_with_network_off_and_tiles_use_tms_rows() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("fixture.mbtiles");
        let db = rusqlite::Connection::open(&archive).unwrap();
        db.execute_batch(
            "CREATE TABLE tiles(zoom_level INT, tile_column INT, tile_row INT, tile_data BLOB);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO tiles VALUES (6,32,24,?1)",
            [b"local tile".as_slice()],
        )
        .unwrap();
        let mut prefs = crate::settings::Prefs::default();
        prefs.set(&crate::settings::WORK_OFFLINE, true);
        let network = crate::network::Network::new(&prefs, false, None);
        let mut source = Provider {
            archive: Some(archive),
            online: false,
            cached: false,
            url: OSM.into(),
            budget: 64,
        };
        let tile = Key { z: 6, x: 32, y: 39 };
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            load(&network, &source, tile, &cancelled).as_deref(),
            Some(b"local tile".as_slice())
        );
        source.archive = None;
        assert!(load(&network, &source, tile, &cancelled).is_none());
        source.online = true;
        cancelled.store(true, Ordering::Relaxed);
        assert!(load(&network, &source, tile, &cancelled).is_none());
        assert_eq!(
            crate::network::tile_url(OSM, tile.z, tile.x, tile.y).unwrap().as_str(),
            "https://tile.openstreetmap.org/6/32/39.png"
        );
    }
}
