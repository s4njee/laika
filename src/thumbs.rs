//! Grid and filmstrip thumbnails. They load on demand for what is on screen, are cached on disk
//! so an original is decoded once, and are kept in a bounded in-memory set.

use crate::settings::{MEMORY_THUMBNAILS, THUMBNAIL_CACHE_MB};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_pre::{Context, Priority, RenderImage};

use crate::app::{Laika, Module, render_image};
use crate::catalog::{Origin, PhotoId, load_source};
use crate::imaging::{Developed, Histogram, Prepared, Settings, SourceImage};

/// Long edge of a thumbnail, in pixels.
pub const THUMB_EDGE: u32 = 360;
/// Concurrent thumbnail jobs.
const WORKERS: usize = 4;

pub struct Thumb {
    pub source: Arc<SourceImage>,
    pub image: Arc<RenderImage>,
    pub histogram: Histogram,
    /// The settings `image` was developed with.
    pub settings: Settings,
    clip: Option<crate::video::Edit>,
}

impl Thumb {
    fn matches(&self, photo: &crate::catalog::Photo) -> bool {
        self.settings == photo.settings && self.clip == photo.exif.video.map(|_| photo.clip_edit)
    }
}

type ThumbResult = Result<(Arc<SourceImage>, Developed), String>;

impl Laika {
    /// The thumbnail for `id` if it is ready, requesting it (or a re-develop after an edit)
    /// otherwise. Call while rendering the photos that are on screen.
    pub fn thumb(&mut self, id: PhotoId, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        self.touch_thumb(id);
        self.pump_thumbs(cx);
        self.thumb_image(id)
    }

    /// Reading a cached image has no effect on what will be decoded next.
    pub(crate) fn thumb_image(&self, id: PhotoId) -> Option<Arc<RenderImage>> {
        self.thumbs.get(&id).map(|thumb| thumb.image.clone())
    }

    /// A thumbnail developed with the photo's current edits, read without queuing work.
    pub(crate) fn current_thumb_image(&self, id: PhotoId) -> Option<Arc<RenderImage>> {
        self.thumbs.get(&id)
            .filter(|thumb| thumb.matches(self.catalog.photo(id)))
            .map(|thumb| thumb.image.clone())
    }

    /// Queue thumbnails for a batch of visible cells before starting the workers.
    pub(crate) fn request_visible_thumbs(&mut self, ids: &[PhotoId], cx: &mut Context<Self>) {
        for &id in ids {
            if self.catalog.contains(id) {
                self.touch_thumb(id);
            }
        }
        self.pump_thumbs(cx);
    }

    fn touch_thumb(&mut self, id: PhotoId) {
        self.thumb_seen.insert(id, self.frame);
        let current = self.thumbs.get(&id).is_some_and(|thumb| thumb.matches(self.catalog.photo(id)));
        if !current && !self.activity.thumbnails_paused {
            self.queue_thumb(id);
        }
    }

    fn queue_thumb(&mut self, id: PhotoId) {
        if !self.thumb_failed.contains_key(&id) && self.thumb_pending.insert(id) {
            self.thumb_queue.push_back(id);
        }
    }

    pub(crate) fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if crate::storage::background_paused() {
            return;
        }
        use std::sync::atomic::Ordering::Relaxed;
        if self.activity.thumbnails_paused {
            for id in self.thumb_queue.drain(..) { self.thumb_pending.remove(&id); }
            self.finish_thumbnail_activity(cx);
            return;
        }
        // When a new Develop photo is still loading, leave new thumbnail jobs queued so
        // the loupe gets the available workers. Its first preview triggers the next redraw.
        if self.module == Module::Develop && self.preview.running && self.preview.photo != Some(self.selected) {
            return;
        }
        if self.thumb_queue.is_empty() {
            self.finish_thumbnail_activity(cx);
            return;
        }
        let worker_limit = WORKERS.min(crate::imaging::cores());
        while self.thumb_workers < worker_limit {
            let Some(id) = self.thumb_queue.pop_front() else { break };
            // Skip photos that scrolled out of view before their turn came.
            let recent = self.thumb_seen.get(&id).is_some_and(|&f| f + 2 >= self.frame);
            if !recent || !self.catalog.contains(id) {
                self.thumb_pending.remove(&id);
                continue;
            }
            let photo = self.catalog.photo(id);
            let origin = photo.origin.clone();
            let settings = photo.settings;
            let white = photo.white();
            let clip = photo.exif.video.map(|info| (info, photo.clip_edit));
            let existing = self.thumbs.get(&id).map(|t| t.source.clone());
            let generation = self.generation;
            if self.activity.thumbnails.is_none() && crate::activity::SUPPORTED {
                let progress = Arc::new(crate::export::Progress::default());
                if let Some(id) = self.start_activity("Thumbnails", crate::activity::Meter::Files(progress.clone()), cx) {
                    self.activity.thumbnails = Some((id, progress));
                }
            }
            if let Some((_, progress)) = &self.activity.thumbnails {
                let total = progress.done.load(Relaxed) + self.thumb_workers + self.thumb_queue.len() + 1;
                progress.total.store(total, Relaxed);
            }
            self.thumb_workers += 1;
            let screen = crate::imaging::space::display();
            cx.spawn(async move |this, cx| {
                // A page fetches a photo of the library it follows before the work begins:
                // the browser hands files over on this thread only.
                #[cfg(target_family = "wasm")]
                let fetched = if existing.is_none() { crate::photos_sync::thumb_source(&origin).await } else { None };
                #[cfg(not(target_family = "wasm"))]
                let fetched: Option<Result<SourceImage, String>> = None;
                let target = screen.clone();
                let job = cx.background_executor().spawn_with_priority(Priority::Low, async move {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    if let Some((info, edit)) = clip {
                        let path = origin.path().ok_or("The clip original is unavailable.")?;
                        let (_, source) = crate::video::display_source(path, edit.poster_time(info), info, edit.grade, THUMB_EDGE)?;
                        let developed = crate::video::display_pixels(&source, &target);
                        return Ok((Arc::new(source), developed));
                    }
                    let source = match (existing, fetched) {
                        (Some(source), _) => source,
                        (None, Some(fetched)) => Arc::new(fetched?),
                        (None, None) => Arc::new(load_thumb_source(&origin)?),
                    };
                    let developed = crate::imaging::develop_to(
                        &Prepared::new(source.clone()), &settings, white, crate::imaging::Show::Photo, &target,
                    );
                    Ok((source, developed))
                });
                let result = job.await;
                this.update(cx, |this, cx| {
                    // Results for a catalog that has since been closed are dropped.
                    if this.generation == generation {
                        if crate::imaging::space::display() != screen {
                            this.thumb_stale.insert(id);
                        }
                        this.finish_thumb(id, settings, clip.map(|(_, edit)| edit), result, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        self.finish_thumbnail_activity(cx);
    }

    fn finish_thumbnail_activity(&mut self, cx: &mut Context<Self>) {
        if self.thumb_workers == 0 && let Some((id, progress)) = self.activity.thumbnails.take() {
            let summary = if progress.cancelled() { "Thumbnail building paused".into() } else {
                format!("Processed {} thumbnails", progress.done.load(std::sync::atomic::Ordering::Relaxed))
            };
            self.finish_activity(Some(id), summary, Vec::new(), None, cx);
        }
    }

    /// Drop `id`'s thumbnail and what it was made from: its file has other pixels now.
    pub fn forget_thumb(&mut self, id: PhotoId, cx: &mut Context<Self>) {
        if let Some(thumb) = self.thumbs.remove(&id) {
            cx.drop_image(thumb.image, None);
        }
        self.thumb_failed.remove(&id);
        // One on its way was read from the old file.
        if self.thumb_pending.contains(&id) {
            self.thumb_stale.insert(id);
        }
    }

    fn finish_thumb(&mut self, id: PhotoId, settings: Settings, clip: Option<crate::video::Edit>, result: ThumbResult, cx: &mut Context<Self>) {
        self.thumb_workers -= 1;
        self.thumb_pending.remove(&id);
        if let Some((_, progress)) = &self.activity.thumbnails {
            progress.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if self.thumb_stale.remove(&id) || !self.catalog.contains(id)
            || clip != self.catalog.photo(id).exif.video.map(|_| self.catalog.photo(id).clip_edit)
        {
            self.pump_thumbs(cx);
            return cx.notify();
        }
        match result {
            Ok((source, developed)) => {
                let histogram = developed.histogram.clone();
                let image = render_image(developed);
                if let Some(old) = self.thumbs.insert(id, Thumb { source, image, histogram, settings, clip }) {
                    cx.drop_image(old.image, None);
                }
                self.evict_thumbs(cx);
            }
            Err(message) => {
                eprintln!("thumbnail for photo {id}: {message}");
                if let Some((job, _)) = &self.activity.thumbnails && self.catalog.contains(id) {
                    let name = self.catalog.photo(id).name.clone();
                    self.activity_failure(Some(*job), crate::activity::Failure::new(Some(id), name, message.clone()));
                }
                self.thumb_failed.insert(id, message);
            }
        }
        self.pump_thumbs(cx);
        cx.notify();
    }

    /// Swap in a thumbnail developed elsewhere (the develop job renders one alongside the preview).
    pub fn replace_thumb_image(
        &mut self,
        id: PhotoId,
        developed: Developed,
        settings: Settings,
        cx: &mut Context<Self>,
    ) {
        if let Some(thumb) = self.thumbs.get_mut(&id) {
            thumb.histogram = developed.histogram.clone();
            thumb.settings = settings;
            let old = std::mem::replace(&mut thumb.image, render_image(developed));
            cx.drop_image(old, None);
        }
    }

    /// Drop the least recently shown thumbnails beyond the memory budget.
    pub(crate) fn evict_thumbs(&mut self, cx: &mut Context<Self>) {
        let excess = self.thumbs.len().saturating_sub(self.prefs.value(&MEMORY_THUMBNAILS));
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(u64, PhotoId)> = self
            .thumbs
            .keys()
            .filter(|&&id| id != self.selected)
            .map(|&id| (self.thumb_seen.get(&id).copied().unwrap_or(0), id))
            .collect();
        by_age.sort_unstable();
        for (_, id) in by_age.into_iter().take(excess) {
            if let Some(thumb) = self.thumbs.remove(&id) {
                cx.drop_image(thumb.image, None);
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn clear_memory_thumbnails(&mut self, cx: &mut Context<Self>) {
        for (_, thumb) in self.thumbs.drain() {
            cx.drop_image(thumb.image, None);
        }
        self.thumb_failed.clear();
        cx.notify();
    }
}

/// Build `origin`'s thumbnail in the disk cache ahead of time (used during import).
pub fn cache_preview(origin: &Origin) -> Result<(), String> {
    load_thumb_source(origin).map(|_| ())
}

/// Forget `origin`'s cached thumbnail pixels: its file has been saved over. The cache goes by
/// the file's date to the second, so a save within the second its thumbnail was made would
/// otherwise find the old pixels.
pub fn discard_cached(origin: &Origin) {
    if !matches!(origin, Origin::Sample(_)) {
        let path = cache_dir().join(format!("{}.jpg", origin.cache_key()));
        #[cfg(not(target_family = "wasm"))]
        let mut state = disk::lock();
        let _ = std::fs::remove_file(path);
        #[cfg(not(target_family = "wasm"))]
        { state.bytes = None; }
    }
}

/// The thumbnail cache in the platform's local cache directory.
fn cache_dir() -> PathBuf {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return crate::storage::Store::Thumbnails.app_dir();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    crate::app_paths::cache_dir().join("thumbs")
}

/// The undeveloped thumbnail pixels, from the disk cache when possible. Sample scenes render
/// faster than they decode, so they are never cached.
pub(crate) fn load_thumb_source(origin: &Origin) -> Result<SourceImage, String> {
    if matches!(origin, Origin::Sample(_)) {
        return load_source(origin, Some(THUMB_EDGE));
    }
    #[cfg(not(target_family = "wasm"))]
    return disk::load(origin);
    #[cfg(target_family = "wasm")]
    load_source(origin, Some(THUMB_EDGE))
}

#[cfg(not(target_family = "wasm"))]
pub(crate) mod disk {
    use super::*;
    use std::fs::{self, File};
    use std::io::{self, BufReader};
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard, atomic::{AtomicU64, Ordering::Relaxed}};
    use std::time::{SystemTime, UNIX_EPOCH};

    const MB: u64 = 1024 * 1024;
    static LIMIT: std::sync::LazyLock<AtomicU64> = std::sync::LazyLock::new(|| {
        AtomicU64::new(u64::from(THUMBNAIL_CACHE_MB.default_value()) * MB)
    });
    static STATE: Mutex<State> = Mutex::new(State { epoch: 0, bytes: None });

    pub(super) struct State {
        epoch: u64,
        pub(super) bytes: Option<u64>,
    }

    pub(super) fn lock() -> MutexGuard<'static, State> {
        STATE.lock().unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn set_limit(mb: u32) {
        LIMIT.store(u64::from(mb) * MB, Relaxed);
    }

    /// Enforce the configured bound, returning the disk usage after the operation.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn maintain(purge: bool) -> io::Result<u64> {
        let _gate = crate::storage::Store::Thumbnails.gate();
        let mut state = lock();
        if purge {
            // Work decoding before the purge must not put its old thumbnails back.
            state.epoch = state.epoch.wrapping_add(1);
        }
        state.bytes = None;
        let bytes = trim(&cache_dir(), if purge { 0 } else { LIMIT.load(Relaxed) })?;
        state.bytes = Some(bytes);
        Ok(bytes)
    }

    fn trim(dir: &Path, limit: u64) -> io::Result<u64> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        let mut bytes: u64 = 0;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".jpg") || !(name.starts_with("file-") || name.starts_with("apple-")) {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                files.push((meta.modified().unwrap_or(UNIX_EPOCH), entry.path(), meta.len()));
            }
        }
        if bytes > limit || limit == 0 {
            files.sort_unstable();
            for (_, path, size) in files {
                if limit > 0 && bytes <= limit {
                    break;
                }
                match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                bytes = bytes.saturating_sub(size);
            }
        }
        Ok(bytes)
    }

    pub(super) fn load(origin: &Origin) -> Result<SourceImage, String> {
        let name = format!("{}.jpg", origin.cache_key());
        let (epoch, existing) = {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let _gate = crate::storage::Store::Thumbnails.gate();
            let path = cache_dir().join(&name);
            let state = lock();
            let file = (LIMIT.load(Relaxed) > 0).then(|| File::open(&path).ok()).flatten();
            if let Some(file) = &file {
                let _ = file.set_modified(SystemTime::now());
            }
            (state.epoch, file)
        };
        if let Some(file) = existing
            && let Ok(image) = image::ImageReader::with_format(BufReader::new(file), image::ImageFormat::Jpeg).decode()
        {
            return Ok(SourceImage::from_dynamic(&image, THUMB_EDGE));
        }
        let source = load_source(origin, Some(THUMB_EDGE))?;
        if LIMIT.load(Relaxed) > 0 {
            let _ = store(&name, epoch, &source);
        }
        Ok(source)
    }

    fn store(name: &str, epoch: u64, source: &SourceImage) -> io::Result<()> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _gate = crate::storage::Store::Thumbnails.gate();
        let dir = cache_dir();
        let path = dir.join(name);
        fs::create_dir_all(&dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(temp.as_file_mut(), 88)
            .encode(&source.rgb, source.width, source.height, image::ExtendedColorType::Rgb8)
            .map_err(io::Error::other)?;
        let size = temp.as_file().metadata()?.len();
        let mut state = lock();
        let limit = LIMIT.load(Relaxed);
        if state.epoch != epoch || limit == 0 || size > limit {
            return Ok(());
        }
        let old_size = fs::metadata(&path).map_or(0, |meta| meta.len());
        temp.persist(&path)?;
        let bytes = state.bytes.map(|bytes| bytes.saturating_sub(old_size).saturating_add(size));
        state.bytes = match bytes {
            Some(bytes) if bytes <= limit => Some(bytes),
            _ => Some(trim(&dir, limit)?),
        };
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn thumbnail_limit_evicts_least_recent_first_and_purge_leaves_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("file-old.jpg");
        let recent = dir.path().join("apple-recent.jpg");
        let other = dir.path().join("user.jpg");
        for path in [&old, &recent, &other] {
            fs::write(path, b"12345").unwrap();
        }
        File::options().write(true).open(&old).unwrap().set_modified(UNIX_EPOCH).unwrap();
        assert_eq!(trim(dir.path(), 5).unwrap(), 5);
        assert!(!old.exists());
        assert!(recent.exists());
        assert_eq!(trim(dir.path(), 0).unwrap(), 0);
        assert!(!recent.exists());
        assert!(other.exists());
    }
}
