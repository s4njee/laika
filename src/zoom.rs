//! Full-resolution zoom in Develop.
//!
//! The loupe shows the 1800 px preview. Once the zoom magnifies that preview on screen, the
//! visible part is rendered from the original in 512-pixel tiles, at the level (full size, half,
//! quarter...) that gives about one image pixel per device pixel. The preview, scaled up, shows
//! until each tile arrives. Tiles are developed with the same pipeline as the preview
//! ([`develop_region_to`]), so they line up with it and with each other.
//!
//! Two worker threads of our own do the work, so the original stays open (and Core Image's
//! RAW decode warm) between tiles. Jobs are rebuilt as the view moves, nearest the centre
//! first; a change of photo or settings starts a new generation and drops older work.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui_pre::{Bounds, Context, Pixels, RenderImage, Window, point, px, size};

use crate::app::{Laika, Zoom, render_shown};
use crate::catalog::{Origin, PhotoId};
use crate::imaging::space::Target;
use crate::imaging::{Developed, Prepared, Settings, Show, develop_region_to, region_apron};

/// Tile edge in pixels of its level.
pub const TILE: u32 = 512;
/// Tiles kept for the photo on show.
const MAX_TILES: usize = 240;
#[cfg(not(any(test, target_family = "wasm")))]
const WORKERS: usize = 2;
/// Where one task does the workers' work: how long it steps aside after each tile, for the
/// page to draw and take input. (Not nothing: a wait of no length is no wait at all.)
#[cfg(any(test, target_family = "wasm"))]
const BREATH: std::time::Duration = std::time::Duration::from_millis(1);

pub type TileKey = (u32, u32, u32); // level, column, row

/// The tiles for the photo on show. Shared with the loupe painter.
#[derive(Default)]
pub struct TileLayer {
    pub photo: Option<PhotoId>,
    /// The full size of the camera-oriented source, once the original has been opened.
    pub full: Option<(u32, u32)>,
    pub settings: Settings,
    /// The clipping marks the tiles were painted with.
    pub clip: crate::imaging::ClipOverlay,
    /// The photo, or the sharpening mask in its place.
    pub show: Show,
    /// The soft proof the tiles were put through.
    pub proof: Option<crate::soft_proof::Pass>,
    /// The colour space the tiles were developed into: the display's, or the proof's own.
    pub space: Target,
    /// How the loupe's world (preview pixels of what's shown) sits on the original: set while
    /// tiles may be shown, `None` when they can't be (a straightened crop, the crop tool).
    pub shown: Option<Shown>,
    pub generation: u64,
    pub tiles: HashMap<TileKey, (Arc<RenderImage>, (u32, u32))>,
    /// What the view needed last frame, so the queue is only rebuilt when that changes.
    needed: Vec<TileKey>,
}

/// Where the loupe's world units sit on the original: world (0, 0) is full-size pixel
/// `origin`, and one world unit is `per_world` full-size pixels. An upright crop moves the
/// origin and narrows what's shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub origin: (f32, f32),
    pub per_world: f32,
}

impl Shown {
    pub fn of(crop: &crate::imaging::Crop, full: (u32, u32), content: (f32, f32)) -> Option<Shown> {
        (crop.angle == 0.0).then(|| Shown {
            origin: (crop.left * full.0 as f32, crop.top * full.1 as f32),
            per_world: crop.width() * full.0 as f32 / content.0,
        })
    }
}

impl TileLayer {
    /// Paint the tiles over the preview, coarser levels first so finer ones land on top.
    /// `t` maps preview pixels (world units) to the pane.
    pub fn paint(&self, bounds: Bounds<Pixels>, t: mkit::viewport::ViewTransform, window: &mut Window) {
        let Some(shown) = self.shown else { return };
        let world = |fx: f32, fy: f32| point((fx - shown.origin.0) / shown.per_world, (fy - shown.origin.1) / shown.per_world);
        let scale_factor = window.scale_factor();
        let mut tiles: Vec<_> = self.tiles.iter().collect();
        // Coarser levels first; within a level in reading order, so each tile's soft left and
        // top edges fall on the real pixels its neighbour carries one texel past its own edge.
        tiles.sort_by_key(|((level, col, row), _)| (std::cmp::Reverse(*level), *row, *col));
        for (&(level, col, row), (image, (w, h))) in tiles {
            let step = (1u32 << level) as f32;
            let a = t.world_to_screen(world((col * TILE) as f32 * step, (row * TILE) as f32 * step));
            let b = t.world_to_screen(world((col * TILE + w) as f32 * step, (row * TILE + h) as f32 * step));
            // Edges on whole device pixels.
            let snap = |v: f32| (v * scale_factor).round() / scale_factor;
            let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (x0, y0) = (snap(ox + a.x), snap(oy + a.y));
            let (x1, y1) = (snap(ox + b.x), snap(oy + b.y));
            let rect = Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)));
            if rect.intersects(&bounds) {
                let _ = window.paint_image(bounds, rect, Default::default(), image.clone(), 0, false);
            }
        }
    }
}

struct Job {
    /// When the view asked for it, for `LAIKA_TRACE_TILES`.
    asked: web_time::Instant,
    generation: u64,
    key: TileKey,
    path: PathBuf,
    settings: Settings,
    clip: crate::imaging::ClipOverlay,
    show: Show,
    proof: Option<crate::soft_proof::Pass>,
    space: Target,
    white: (f32, f32),
    preview: Arc<Prepared>,
}

enum Output {
    /// The original was opened: its full size.
    Opened { generation: u64, full: Result<(u32, u32), String> },
    Tile { generation: u64, key: TileKey, developed: Result<Developed, String> },
}

#[derive(Default)]
struct Queue {
    generation: u64,
    jobs: VecDeque<Job>,
    in_flight: HashSet<TileKey>,
    /// The original to open ahead of the first tile, per worker.
    warm: Option<(u64, PathBuf)>,
    stop: bool,
}

/// The tile workers and the channel their results come back on.
pub struct TileWorkers {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    /// Wakes the cooperative worker in the browser and in deterministic GPUI tests.
    #[cfg(any(test, target_family = "wasm"))]
    turn: mpsc::UnboundedSender<()>,
}

impl Drop for TileWorkers {
    fn drop(&mut self) {
        self.queue.0.lock().unwrap().stop = true;
        self.wake();
    }
}

impl TileWorkers {
    pub fn start(cx: &mut Context<Laika>) -> Self {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (send, mut receive) = mpsc::unbounded::<Output>();
        #[cfg(not(any(test, target_family = "wasm")))]
        for i in 0..WORKERS {
            let queue = queue.clone();
            let send = send.clone();
            std::thread::Builder::new()
                .name(format!("laika-tiles-{i}"))
                .spawn(move || work(&queue, &send))
                .expect("spawn tile worker");
        }
        // The browser has no worker threads, and GPUI tests must stay on their executor.
        #[cfg(any(test, target_family = "wasm"))]
        let turn = {
            let (turn, woken) = mpsc::unbounded();
            cx.background_executor().spawn(work_in_turn(queue.clone(), send, woken, cx.background_executor().clone())).detach();
            turn
        };
        cx.spawn(async move |this, cx| {
            while let Some(output) = receive.next().await {
                if this.update(cx, |this, cx| this.finish_tile(output, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        TileWorkers {
            queue,
            #[cfg(any(test, target_family = "wasm"))]
            turn,
        }
    }

    fn with_queue<T>(&self, f: impl FnOnce(&mut Queue) -> T) -> T {
        let result = f(&mut self.queue.0.lock().unwrap());
        self.wake();
        result
    }

    /// Have the workers look at the queue again.
    fn wake(&self) {
        self.queue.1.notify_all();
        #[cfg(any(test, target_family = "wasm"))]
        let _ = self.turn.unbounded_send(());
    }
}

/// What a worker does next: a tile, or first (`Err`) the opening of an original.
type Task = Result<Job, (u64, PathBuf)>;

/// The next thing in the queue for a worker that has opened `warmed`, if there is anything.
fn take(q: &mut Queue, warmed: &Option<(u64, PathBuf)>) -> Option<Task> {
    if let Some(warm) = q.warm.clone()
        && warmed.as_ref() != Some(&warm)
    {
        return Some(Err(warm));
    }
    // (Tiles asked for before the view moved on are dropped.)
    while let Some(job) = q.jobs.pop_front() {
        if job.generation == q.generation {
            q.in_flight.insert(job.key);
            return Some(Ok(job));
        }
    }
    None
}

/// The cooperative worker runs the same tasks one at a time and yields after each one.
#[cfg(any(test, target_family = "wasm"))]
async fn work_in_turn(
    queue: Arc<(Mutex<Queue>, Condvar)>,
    send: mpsc::UnboundedSender<Output>,
    mut woken: mpsc::UnboundedReceiver<()>,
    executor: gpui_pre::BackgroundExecutor,
) {
    let mut warmed: Option<(u64, PathBuf)> = None;
    loop {
        let task = {
            let mut q = queue.0.lock().unwrap();
            if q.stop {
                return;
            }
            take(&mut q, &warmed)
        };
        match task {
            Some(task) => {
                perform(task, &queue.0, &send, &mut warmed);
                executor.timer(BREATH).await;
            }
            // Nothing to do until the queue is touched again (or its owner is gone).
            None => {
                if woken.next().await.is_none() {
                    return;
                }
            }
        }
    }
}

#[cfg(not(any(test, target_family = "wasm")))]
fn work(queue: &(Mutex<Queue>, Condvar), send: &mpsc::UnboundedSender<Output>) {
    let (lock, wake) = queue;
    let mut warmed: Option<(u64, PathBuf)> = None;
    loop {
        let task = {
            let mut q = lock.lock().unwrap();
            loop {
                if q.stop {
                    return;
                }
                if let Some(task) = take(&mut q, &warmed) {
                    break task;
                }
                q = wake.wait(q).unwrap();
            }
        };
        perform(task, lock, send, &mut warmed);
    }
}

/// Do one of a worker's tasks and send what came of it.
fn perform(task: Task, lock: &Mutex<Queue>, send: &mpsc::UnboundedSender<Output>, warmed: &mut Option<(u64, PathBuf)>) {
    match task {
        // Open the original (and render a scrap of it, which warms Core Image) before the
        // first tile is asked for. The first worker to get there reports the size.
        Err((generation, path)) => {
            let full = crate::imaging::tiles::level_size(&path, 0);
            if let Ok((w, h)) = full {
                // A tile-sized render at the centre, where 1:1 usually lands: the first
                // render of a size is several times slower than the rest.
                let side = TILE + 1 + 2 * region_apron(w);
                let (x, y) = ((w / 2) as i64 - side as i64 / 2, (h / 2) as i64 - side as i64 / 2);
                let _ = crate::imaging::tiles::render_region(&path, 0, x, y, side, side);
            }
            let _ = send.unbounded_send(Output::Opened { generation, full });
            *warmed = Some((generation, path));
        }
        Ok(job) => {
            #[cfg(not(target_family = "wasm"))]
            let started = web_time::Instant::now();
            let developed = render_tile(&job);
            #[cfg(not(target_family = "wasm"))]
            crate::diagnostics::trace_tile(|| {
                format!(
                    "tile {:?}: rendered in {:?}, {:?} after it was asked for",
                    job.key,
                    started.elapsed(),
                    job.asked.elapsed()
                )
            });
            let key = job.key;
            lock.lock().unwrap().in_flight.remove(&key);
            let _ = send.unbounded_send(Output::Tile { generation: job.generation, key, developed });
        }
    }
}

fn render_tile(job: &Job) -> Result<Developed, String> {
    let (level, col, row) = job.key;
    let (lw, lh) = crate::imaging::tiles::level_size(&job.path, level)?;
    let orientation = job.settings.orientation;
    let (vw, vh) = orientation.size(lw, lh);
    let (x0, y0) = (col * TILE, row * TILE);
    if x0 >= vw || y0 >= vh {
        return Err("tile outside the image".into());
    }
    // One texel more than the tile on the right and bottom (where the image goes on), for the
    // next tile to overlap: see `TileLayer::paint`.
    let (w, h) = ((TILE + 1).min(vw - x0), (TILE + 1).min(vh - y0));
    let (x, y, w, h) = orientation.inverse().rect((vw, vh), (x0, y0, w, h));
    let apron = region_apron(lw);
    let (rx, ry) = (x as i64 - apron as i64, y as i64 - apron as i64);
    let mut region = crate::imaging::tiles::render_region(&job.path, level, rx, ry, w + 2 * apron, h + 2 * apron)?;
    let edits = job.settings.retouches;
    if !edits.is_empty() {
        crate::imaging::tiles::retouch_region(&mut region.source, &job.path, level, (rx, ry), (lw, lh), &job.preview, edits)?;
    }
    let corrected = job.preview.retouched(edits);
    let preview = corrected.as_deref().unwrap_or(&job.preview);
    let mut tile =
        develop_region_to(&region.source, apron, (rx, ry), (lw, lh), preview, &job.settings, job.white, job.show, &job.space);
    match &job.proof {
        Some(pass) => {
            pass.finish(&mut tile, job.clip, || {
                develop_region_to(&region.source, apron, (rx, ry), (lw, lh), preview, &job.settings, job.white, job.show, &pass.gamut())
            });
        }
        None => crate::imaging::mark_clipping(&mut tile, job.clip.for_display(&job.space)),
    }
    Ok(tile)
}

impl Laika {
    /// Bring the tiles in line with what Develop's loupe shows. Called every frame.
    pub fn request_tiles(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.hdr_preview_mode() != crate::hdr_preview::Mode::Standard {
            return;
        }
        let Some(workers) = &self.tile_workers else { return };
        let id = self.selected;
        let ready = self.module == crate::app::Module::Develop && self.has_photos() && self.preview.photo == Some(id);
        let path = ready
            .then(|| match &self.catalog.photo(id).origin {
                Origin::File { path } | Origin::ApplePhotos { path, .. } => Some(path.clone()),
                Origin::Sample(_) => None,
            })
            .flatten();
        let (Some(path), Some(preview)) = (path, self.preview.prepared.clone()) else { return };
        // With the original offline (the photo is being edited from its smart preview) there
        // is nothing to cut tiles from: forget what was known of the file, so the preview
        // shows enlarged, and start afresh if it comes back.
        if self.original_offline() || !self.photo().settings.annotations.is_empty()
            || crate::imaging::cutout::active(&self.photo().settings)
        {
            let mut layer = self.loupe.layer.borrow_mut();
            if layer.photo.take().is_some() {
                layer.generation += 1;
                (layer.full, layer.shown) = (None, None);
                layer.needed.clear();
                for (_, (image, _)) in layer.tiles.drain() {
                    cx.drop_image(image, None);
                }
                let generation = layer.generation;
                workers.with_queue(|q| {
                    q.generation = generation;
                    q.jobs.clear();
                });
            }
            return;
        }
        let photo = self.catalog.photo(id);
        // (A profile pointed at in the browser shows in the tiles too.)
        let settings = self.view_settings(photo.settings);
        let white = preview.source.as_shot.unwrap_or(photo.white());
        let mut layer = self.loupe.layer.borrow_mut();
        // A new photo opens its original ahead of time; new settings start the tiles again.
        let (clip, show) = (self.clip_overlay, self.show_mode());
        let proof = self.proof_pass().filter(|_| show == Show::Photo);
        let space = crate::display::loupe_space(proof.as_ref());
        if layer.photo != Some(id) || layer.settings != settings || layer.clip != clip || layer.show != show || layer.proof != proof || layer.space != space {
            let new_photo = layer.photo != Some(id);
            layer.generation += 1;
            layer.photo = Some(id);
            layer.settings = settings;
            layer.clip = clip;
            layer.show = show;
            layer.proof = proof.clone();
            layer.space = space.clone();
            layer.needed.clear();
            for (_, (image, _)) in layer.tiles.drain() {
                cx.drop_image(image, None);
            }
            if new_photo {
                layer.full = None;
            }
            let generation = layer.generation;
            workers.with_queue(|q| {
                q.generation = generation;
                q.jobs.clear();
                if new_photo {
                    q.warm = Some((generation, path.clone()));
                }
            });
        }
        let (Some(full), Some(bounds)) = (layer.full, self.loupe.bounds.get()) else { return };
        // While the crop tool is open the loupe shows the whole straightened canvas, which
        // tiles don't cover; a straightened crop isn't tiled either.
        // Nor is a photo bent by a lens correction or a transform: its pixels no longer sit
        // on the original's grid, and the loupe shows the preview enlarged.
        let full = settings.orientation.size(full.0, full.1);
        let bent = !preview.warp(&settings).is_unwarped();
        layer.shown = if self.crop_tool.is_some() || bent || matches!(show, Show::Spots(_)) { None } else { Shown::of(&settings.crop, full, self.loupe.content.get()) };
        let Some(shown) = layer.shown.filter(|_| !self.loupe.show_before.get()) else { return };
        let t = self.loupe.live_transform(bounds.size).unwrap_or_else(|| self.viewport.read(cx).transform());
        let (bounds, t) = self.loupe.comparison.get().map_or((bounds, t), |layout| {
            let after = layout.panes(bounds)[1];
            (after, layout.pane_transform(bounds, after, t))
        });
        let needed = visible_tiles(t, bounds, shown, full, window.scale_factor());
        if needed == layer.needed {
            return;
        }
        layer.needed = needed.clone();
        let generation = layer.generation;
        let missing: Vec<Job> = needed
            .iter()
            .filter(|key| !layer.tiles.contains_key(key))
            .map(|&key| Job {
                asked: web_time::Instant::now(),
                generation,
                key,
                path: path.clone(),
                settings,
                clip,
                show,
                proof: proof.clone(),
                space: space.clone(),
                white,
                preview: preview.clone(),
            })
            .collect();
        // Drop tiles far from the view once there are too many.
        if layer.tiles.len() > MAX_TILES {
            let keep: HashSet<TileKey> = needed.iter().copied().collect();
            let level = needed.first().map(|k| k.0);
            let stale: Vec<TileKey> =
                layer.tiles.keys().filter(|k| !keep.contains(k) && Some(k.0) != level).copied().collect();
            for key in stale {
                if let Some((image, _)) = layer.tiles.remove(&key) {
                    cx.drop_image(image, None);
                }
            }
        }
        drop(layer);
        workers.with_queue(|q| {
            let in_flight = q.in_flight.clone();
            q.jobs = missing.into_iter().filter(|j| !in_flight.contains(&j.key)).collect();
        });
    }

    fn finish_tile(&mut self, output: Output, cx: &mut Context<Self>) {
        let mut layer = self.loupe.layer.borrow_mut();
        match output {
            Output::Opened { generation, full } => {
                if generation <= layer.generation && layer.full.is_none() {
                    match full {
                        Ok(size) => layer.full = Some(size),
                        Err(e) => eprintln!("full-resolution zoom unavailable: {e}"),
                    }
                }
            }
            Output::Tile { generation, key, developed } => {
                if generation != layer.generation {
                    return;
                }
                match developed {
                    Ok(developed) => {
                        let size = (developed.width, developed.height);
                        if let Some((old, _)) = layer.tiles.insert(key, (render_shown(developed), size)) {
                            cx.drop_image(old, None);
                        }
                    }
                    Err(e) => eprintln!("tile {key:?}: {e}"),
                }
            }
        }
        drop(layer);
        self.viewport.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Toggle between Fit and the configured click or keyboard zoom, anchored at the click.
    pub fn toggle_develop_zoom(&mut self, at: Option<gpui_pre::Point<Pixels>>, cx: &mut Context<Self>) {
        let setting = if at.is_some() { &crate::settings::CLICK_ZOOM } else { &crate::settings::SPACE_ZOOM };
        let target = self.prefs.value(setting).zoom(self.last_ratio);
        if matches!(self.zoom, Zoom::Fit | Zoom::Fill) && self.zoom != target {
            let local = at.zip(self.loupe.bounds.get()).map(|(p, b)| {
                let at = point((p.x - b.origin.x).as_f32(), (p.y - b.origin.y).as_f32());
                self.loupe.comparison.get().map_or(at, |layout| layout.camera_anchor(b.size, at))
            });
            self.set_zoom_at(target, local, cx);
        } else {
            self.set_zoom(Zoom::Fit, cx);
        }
    }

    /// A click or drag in the Navigator: show that part of the photo, zooming in from Fit.
    pub fn navigate_to(&mut self, at: gpui_pre::Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(nav), Some(bounds)) = (self.loupe.nav_bounds.get(), self.loupe.bounds.get()) else { return };
        let nx = (f32::from(at.x - nav.origin.x) / f32::from(nav.size.width)).clamp(0.0, 1.0);
        let ny = (f32::from(at.y - nav.origin.y) / f32::from(nav.size.height)).clamp(0.0, 1.0);
        if matches!(self.zoom, Zoom::Fit | Zoom::Fill) {
            self.set_zoom(Zoom::Ratio(self.last_ratio), cx);
        }
        let (cw, ch) = self.loupe.content.get();
        let t = self.viewport.read(cx).transform();
        let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let moved = mkit::viewport::ViewTransform {
            scale: t.scale,
            offset_x: vw / 2.0 - nx * cw * t.scale,
            offset_y: vh / 2.0 - ny * ch * t.scale,
        };
        self.viewport.update(cx, |v, cx| v.set_transform(moved, cx));
        cx.notify();
    }

    /// The scale for a fixed zoom ratio: `ratio` image pixels per device pixel at full
    /// resolution once the original's size is known, otherwise per preview pixel.
    pub fn ratio_scale(&self, ratio: u8) -> f32 {
        let sf = self.loupe.scale_factor.get().max(1.0);
        match self.full_per_world() {
            Some(per_world) => ratio as f32 * per_world / sf,
            None => ratio as f32,
        }
    }

    /// The zoom as Lightroom states it: percent of full resolution on device pixels.
    pub fn zoom_percent(&self, scale: f32) -> f32 {
        let sf = self.loupe.scale_factor.get().max(1.0);
        match self.full_per_world() {
            Some(per_world) => scale * sf / per_world * 100.0,
            None => scale * 100.0,
        }
    }

    /// Full-size pixels per preview pixel of what the loupe shows (the crop's width, if any).
    fn full_per_world(&self) -> Option<f32> {
        let layer = self.loupe.layer.borrow();
        let full = layer.full.filter(|_| layer.photo == Some(self.selected))?;
        let settings = self.photo().settings;
        let full = settings.orientation.size(full.0, full.1);
        let crop = settings.crop;
        let width = if self.crop_tool.is_some() { 1.0 } else { crop.width() };
        Some(width * full.0 as f32 / self.loupe.content.get().0)
    }
}

/// The tiles covering what's on screen, nearest the centre first. None while the preview is
/// sharp enough on its own (it isn't magnified on screen).
pub fn visible_tiles(
    t: mkit::viewport::ViewTransform,
    bounds: Bounds<Pixels>,
    shown: Shown,
    full: (u32, u32),
    scale_factor: f32,
) -> Vec<TileKey> {
    let device_per_world = t.scale * scale_factor;
    if device_per_world <= 1.05 {
        return Vec::new();
    }
    let full_per_world = shown.per_world;
    // Full-size pixels per device pixel; the level halves that until it's about one.
    let ratio = full_per_world / device_per_world;
    let max_level = (full_per_world.log2().floor() as u32).saturating_sub(1);
    let level = if ratio > 1.0 { (ratio.log2().floor() as u32).min(max_level) } else { 0 };
    let (lw, lh) = (full.0.div_ceil(1 << level), full.1.div_ceil(1 << level));
    let per_world = full_per_world / (1u32 << level) as f32;
    let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    // Pixels of this level for a world point.
    let level_px = |p: gpui_pre::Point<f32>| {
        let scale = (1u32 << level) as f32;
        ((shown.origin.0 + p.x * full_per_world) / scale, (shown.origin.1 + p.y * full_per_world) / scale)
    };
    let _ = per_world;
    let a = level_px(t.screen_to_world(point(0.0, 0.0)));
    let b = level_px(t.screen_to_world(point(vw, vh)));
    let to_tile = |v: f32, limit: u32| (v.max(0.0) as u32 / TILE).min(limit.saturating_sub(1) / TILE);
    let (c0, c1) = (to_tile(a.0, lw), to_tile(b.0, lw));
    let (r0, r1) = (to_tile(a.1, lh), to_tile(b.1, lh));
    if a.0 >= lw as f32 || a.1 >= lh as f32 || b.0 < 0.0 || b.1 < 0.0 {
        return Vec::new();
    }
    let centre = level_px(t.screen_to_world(point(vw / 2.0, vh / 2.0)));
    let (cx, cy) = (centre.0 / TILE as f32, centre.1 / TILE as f32);
    let mut keys: Vec<TileKey> = (r0..=r1).flat_map(|r| (c0..=c1).map(move |c| (level, c, r))).collect();
    keys.sort_by(|a, b| {
        let d = |k: &TileKey| (k.1 as f32 + 0.5 - cx).powi(2) + (k.2 as f32 + 0.5 - cy).powi(2);
        d(a).total_cmp(&d(b))
    });
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use mkit::viewport::ViewTransform;

    fn whole(content: (f32, f32), full: (u32, u32)) -> Shown {
        Shown::of(&crate::imaging::Crop::default(), full, content).unwrap()
    }

    /// Where there are no threads, one task does the tile workers' work. It does nothing
    /// until the queue is touched, opens the original when one is named, renders the tiles
    /// asked for one after another (but not one asked for before the view moved on), and
    /// ends when it is told to.
    #[gpui::test]
    async fn one_task_does_the_workers_work(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("laika-zoom-turn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("photo.png");
        let scene = crate::imaging::scene::sample(0).render(600, 400);
        image::RgbImage::from_raw(600, 400, scene.rgb.clone()).unwrap().save(&path).unwrap();
        let preview = Arc::new(Prepared::new(Arc::new(scene)));
        let job = |generation: u64, key: TileKey| Job {
            asked: web_time::Instant::now(),
            generation,
            key,
            path: path.clone(),
            settings: Settings::default(),
            clip: Default::default(),
            show: Show::Photo,
            proof: None,
            space: Target::SRGB,
            white: crate::imaging::DEFAULT_WHITE,
            preview: preview.clone(),
        };
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (send, mut receive) = mpsc::unbounded();
        let (turn, woken) = mpsc::unbounded();
        let _worker = cx.executor().spawn(work_in_turn(queue.clone(), send, woken, cx.executor()));
        // Let it get as far as it will, the steps aside it takes included.
        let settle = |cx: &mut gpui::TestAppContext| {
            for _ in 0..8 {
                cx.executor().advance_clock(BREATH);
                cx.run_until_parked();
            }
        };
        settle(cx);
        assert!(matches!(receive.try_recv(), Err(mpsc::TryRecvError::Empty)), "nothing was asked for, and it is still there");

        {
            let mut q = queue.0.lock().unwrap();
            q.generation = 2;
            q.warm = Some((2, path.clone()));
            q.jobs.extend([job(1, (0, 0, 0)), job(2, (0, 1, 0)), job(2, (0, 0, 0))]);
        }
        turn.unbounded_send(()).unwrap();
        settle(cx);
        let mut got = Vec::new();
        while let Ok(output) = receive.try_recv() {
            got.push(output);
        }
        assert_eq!(got.len(), 3, "the original opened and two tiles: the third was asked for by an older view");
        assert!(matches!(&got[0], Output::Opened { generation: 2, full: Ok((600, 400)) }));
        // In the order asked: the tile past the first column (what is left of 600 after 512),
        // then the first (a tile and the texel it shares with the next).
        let (Output::Tile { key: (0, 1, 0), developed: Ok(second), .. }, Output::Tile { key: (0, 0, 0), developed: Ok(first), .. }) = (&got[1], &got[2]) else {
            panic!("two tiles, in the order they were asked for");
        };
        assert_eq!(((second.width, second.height), (first.width, first.height)), ((88, 400), (513, 400)));
        assert!(queue.0.lock().unwrap().in_flight.is_empty());

        queue.0.lock().unwrap().stop = true;
        turn.unbounded_send(()).unwrap();
        settle(cx);
        assert!(matches!(receive.try_recv(), Err(mpsc::TryRecvError::Closed)), "told to stop, it has gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An upright crop: world (0, 0) is the crop's corner, so a view of the crop's top-left
    /// asks for the tiles there, not the photo's.
    #[test]
    fn a_crop_moves_the_tiles() {
        let full = (8256, 5504);
        let crop = crate::imaging::Crop { left: 0.5, top: 0.5, right: 1.0, bottom: 1.0, angle: 0.0 };
        // The cropped preview is 1800 wide for 4128 full-size pixels.
        let shown = Shown::of(&crop, full, (1800.0, 1200.0)).unwrap();
        let one = ViewTransform { scale: 4128.0 / 1800.0 / 2.0, offset_x: 0.0, offset_y: 0.0 };
        let tiles = visible_tiles(one, bounds(400.0, 300.0), shown, full, 2.0);
        // The crop starts at full-size pixel (4128, 2752): column 8, row 5.
        assert!(tiles.iter().all(|k| k.0 == 0 && k.1 >= 8 && k.2 >= 5), "{tiles:?}");
        assert!(Shown::of(&crate::imaging::Crop { angle: 1.0, ..crop }, full, (1800.0, 1200.0)).is_none());
    }

    fn bounds(w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(w), px(h)))
    }

    #[test]
    fn fit_needs_no_tiles_and_one_to_one_uses_full_size() {
        let (content, full) = ((1800.0, 1200.0), (8256, 5504));
        // Fit on a 900-point pane at 2× is about one preview pixel per device pixel.
        let fit = ViewTransform { scale: 0.5, offset_x: 0.0, offset_y: 0.0 };
        assert!(visible_tiles(fit, bounds(900.0, 600.0), whole(content, full), full, 2.0).is_empty());
        // 1:1 on device pixels: scale = full/preview/scale factor.
        let one = ViewTransform { scale: 8256.0 / 1800.0 / 2.0, offset_x: -1500.0, offset_y: -900.0 };
        let tiles = visible_tiles(one, bounds(900.0, 600.0), whole(content, full), full, 2.0);
        assert!(!tiles.is_empty() && tiles.iter().all(|k| k.0 == 0), "{tiles:?}");
        // 1800 device pixels across at 1:1 is 1800 image pixels: four or five tile columns.
        let columns: HashSet<u32> = tiles.iter().map(|k| k.1).collect();
        assert!((4..=5).contains(&columns.len()), "{columns:?}");
        // Half way between Fit and 1:1 uses the half-size level.
        let half = ViewTransform { scale: one.scale / 2.0, ..one };
        assert!(visible_tiles(half, bounds(900.0, 600.0), whole(content, full), full, 2.0).iter().all(|k| k.0 == 1));
    }

    #[test]
    fn tiles_come_centre_first() {
        let one = ViewTransform { scale: 8256.0 / 1800.0 / 2.0, offset_x: -1500.0, offset_y: -900.0 };
        let tiles = visible_tiles(one, bounds(900.0, 600.0), whole((1800.0, 1200.0), (8256, 5504)), (8256, 5504), 2.0);
        let centre = one.screen_to_world(point(450.0, 300.0));
        let per_world = 8256.0 / 1800.0;
        let (cx, cy) = ((centre.x * per_world) as u32 / TILE, (centre.y * per_world) as u32 / TILE);
        assert_eq!((tiles[0].1, tiles[0].2), (cx, cy));
    }
}
