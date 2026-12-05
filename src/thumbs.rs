//! Grid and filmstrip thumbnails. They load on demand for what is on screen, are cached on disk
//! so an original is decoded once, and are kept in a bounded in-memory set.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_pre::{Context, RenderImage};

use crate::app::{Laika, render_image};
use crate::catalog::{Origin, PhotoId, load_source};
use crate::imaging::{Developed, Histogram, Prepared, Settings, SourceImage, develop};

/// Long edge of a thumbnail, in pixels.
pub const THUMB_EDGE: u32 = 360;
/// Thumbnails kept in memory (each is about 0.6 MB with its source pixels).
const MAX_THUMBS: usize = 400;
/// Concurrent thumbnail jobs.
const WORKERS: usize = 4;

pub struct Thumb {
    pub source: Arc<SourceImage>,
    pub image: Arc<RenderImage>,
    pub histogram: Histogram,
    /// The settings `image` was developed with.
    pub settings: Settings,
}

type ThumbResult = Result<(Arc<SourceImage>, Developed), String>;

impl Laika {
    /// The thumbnail for `id` if it is ready, requesting it (or a re-develop after an edit)
    /// otherwise. Call while rendering the photos that are on screen.
    pub fn thumb(&mut self, id: PhotoId, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        self.thumb_seen.insert(id, self.frame);
        let settings = self.catalog.photo(id).settings;
        let (image, current) = match self.thumbs.get(&id) {
            Some(thumb) => (Some(thumb.image.clone()), thumb.settings == settings),
            None => (None, false),
        };
        if !current {
            self.queue_thumb(id);
        }
        self.pump_thumbs(cx);
        image
    }

    fn queue_thumb(&mut self, id: PhotoId) {
        if !self.thumb_failed.contains_key(&id) && self.thumb_pending.insert(id) {
            self.thumb_queue.push_back(id);
        }
    }

    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while self.thumb_workers < WORKERS {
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
            let existing = self.thumbs.get(&id).map(|t| t.source.clone());
            let generation = self.generation;
            self.thumb_workers += 1;
            cx.spawn(async move |this, cx| {
                // A page fetches a photo of the library it follows before the work begins:
                // the browser hands files over on this thread only.
                #[cfg(target_family = "wasm")]
                let fetched = if existing.is_none() { crate::photos_sync::thumb_source(&origin).await } else { None };
                #[cfg(not(target_family = "wasm"))]
                let fetched: Option<Result<SourceImage, String>> = None;
                let job = cx.background_executor().spawn(async move {
                    let source = match (existing, fetched) {
                        (Some(source), _) => source,
                        (None, Some(fetched)) => Arc::new(fetched?),
                        (None, None) => Arc::new(load_thumb_source(&origin)?),
                    };
                    let developed = develop(&Prepared::new(source.clone()), &settings, white);
                    Ok((source, developed))
                });
                let result = job.await;
                this.update(cx, |this, cx| {
                    // Results for a catalog that has since been closed are dropped.
                    if this.generation == generation {
                        this.finish_thumb(id, settings, result, cx);
                    }
                })
                .ok();
            })
            .detach();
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

    fn finish_thumb(&mut self, id: PhotoId, settings: Settings, result: ThumbResult, cx: &mut Context<Self>) {
        self.thumb_workers -= 1;
        self.thumb_pending.remove(&id);
        if self.thumb_stale.remove(&id) {
            self.pump_thumbs(cx);
            return cx.notify();
        }
        match result {
            Ok((source, developed)) => {
                let histogram = developed.histogram.clone();
                let image = render_image(developed);
                if let Some(old) = self.thumbs.insert(id, Thumb { source, image, histogram, settings }) {
                    cx.drop_image(old.image, None);
                }
                self.evict_thumbs(cx);
            }
            Err(message) => {
                eprintln!("thumbnail for photo {id}: {message}");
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
    fn evict_thumbs(&mut self, cx: &mut Context<Self>) {
        let excess = self.thumbs.len().saturating_sub(MAX_THUMBS);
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
        let _ = std::fs::remove_file(cache_dir().join(format!("{}.jpg", origin.cache_key())));
    }
}

/// The thumbnail cache in the platform's local cache directory.
fn cache_dir() -> PathBuf {
    crate::app_paths::cache_dir().join("thumbs")
}

/// The undeveloped thumbnail pixels, from the disk cache when possible. Sample scenes render
/// faster than they decode, so they are never cached.
fn load_thumb_source(origin: &Origin) -> Result<SourceImage, String> {
    if matches!(origin, Origin::Sample(_)) {
        return load_source(origin, Some(THUMB_EDGE));
    }
    let path = cache_dir().join(format!("{}.jpg", origin.cache_key()));
    if let Ok(image) = image::open(&path) {
        return Ok(SourceImage::from_dynamic(&image, THUMB_EDGE));
    }
    let source = load_source(origin, Some(THUMB_EDGE))?;
    // A failed cache write only costs a decode next time.
    if std::fs::create_dir_all(cache_dir()).is_ok()
        && let Some(buffer) = image::RgbImage::from_raw(source.width, source.height, source.rgb.clone())
        && let Ok(file) = std::fs::File::create(&path)
    {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 88);
        if encoder.encode_image(&buffer).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(source)
}
