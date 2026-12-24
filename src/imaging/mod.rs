//! Image data, the develop pipeline and histograms. Nothing in here depends on GPUI.

pub mod color;
pub mod curve;
pub(crate) mod creative_lut;
pub mod decode;
pub mod calibration;
// The previous portable decoder remains available for reference tests on desktop.
#[cfg(all(test, not(target_family = "wasm")))]
pub mod camera_raw;
pub mod detail;
pub mod detect;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod face_index;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod models;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod enhance;
pub(crate) mod merge;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod image_index;
pub mod develop;
pub(crate) mod cutout;
pub(crate) mod annotation;
pub(crate) mod lettering;
pub(crate) mod camera_focus;
pub mod effects;
pub mod encode;
#[cfg(target_os = "windows")]
mod heif_windows;
pub mod exif;
pub mod geometry;
pub mod gpu;
pub(crate) mod hdr;
#[cfg(target_os = "linux")]
pub(crate) mod heif;
pub mod lens;
// A reader for the whole database format: parts of its API only its own tests use so far.
#[allow(dead_code)]
pub mod lensfun;
pub mod grading;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod masks;
pub mod mixer;
pub(crate) mod point_colour;
#[cfg(target_os = "macos")]
pub mod raw;
// Linux and Windows open files through FlashRaw. The browser gives it bytes.
#[cfg(not(target_os = "macos"))]
#[path = "flash_raw.rs"]
pub mod raw;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod raw_fixtures;
#[cfg(target_os = "macos")]
const _: () = assert!(matches!(crate::host::RAW_DECODER, Some(crate::host::RawDecoder::CoreImage)));
#[cfg(any(target_os = "linux", target_os = "windows"))]
const _: () = assert!(matches!(crate::host::RAW_DECODER, Some(crate::host::RawDecoder::FlashRaw)));
pub mod noise;
pub(crate) mod negative;
pub mod output;
pub mod orientation;
pub mod perspective;
pub mod profile;
pub mod proof;
pub mod proxy;
pub(crate) mod retouch;
pub mod scene;
pub mod space;
pub mod tiles;
pub mod tiff_xmp;
pub mod white;
pub(crate) mod view_aids;
#[cfg(target_os = "macos")]
pub mod xmp;
#[cfg(target_os = "linux")]
#[path = "portable_xmp.rs"]
pub mod xmp;
#[cfg(target_os = "macos")]
#[path = "portable_xmp.rs"]
#[allow(dead_code, unused_imports)]
pub(crate) mod sidecar_xmp;
#[cfg(target_os = "linux")]
pub(crate) use xmp as sidecar_xmp;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod xmp_names;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod metadata_file;

use std::sync::Arc;

pub use color::DEFAULT_WHITE;
pub use geometry::Crop;
pub use develop::{
    ClipOverlay, Developed, Histogram, Param, Settings, Show, auto_tone, develop, develop_region_showing,
    develop_region_to, develop_to, develop16_to, mark_clipping, region_apron,
};
// (The app develops into a colour space by name; tests still ask for sRGB the short way.)
#[cfg(test)]
pub use develop::{develop_showing, develop16};

/// A photo's pixels: 8-bit sRGB (row-major, three bytes per pixel), plus, where the file holds
/// more than those can, the same pixels as light.
///
/// `linear` is extended linear sRGB, three floats per pixel, not clamped: a colour outside sRGB
/// has a channel below 0 or above 1. Camera RAW has it (scene-linear, highlights above 1), and
/// so does any other file whose colour space is wider than sRGB or whose samples are deeper
/// than 8 bits. What tells a RAW from the rest is `as_shot`, the camera's As-shot white, which
/// only a RAW has: never whether there is `linear`.
#[derive(Clone)]
pub struct SourceImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    pub linear: Option<Vec<f32>>,
    pub as_shot: Option<(f32, f32)>,
    /// This image's size over the original's: 1 at full size, 0.3 for a preview a third as
    /// wide. Sharpening and noise reduction measure their radii in the original's pixels.
    pub scale: f32,
    /// What the file's EXIF says about the camera and lens, for the lens profile.
    pub shot: Option<Arc<lens::ShotInfo>>,
    /// The camera's own rendering of the photo (a RAW's embedded JPEG), small: what the
    /// camera-matching profile is fitted to.
    pub reference: Option<Arc<profile::Reference>>,
}

impl SourceImage {
    pub fn from_dynamic(image: &image::DynamicImage, max_edge: u32) -> Self {
        let (w, h) = (image.width(), image.height());
        let scaled = if w.max(h) > max_edge {
            image.resize(max_edge, max_edge, image::imageops::FilterType::Triangle)
        } else {
            image.clone()
        };
        let rgb = scaled.to_rgb8();
        let scale = rgb.width() as f32 / w.max(1) as f32;
        Self { width: rgb.width(), height: rgb.height(), rgb: rgb.into_raw(), linear: None, as_shot: None, scale, shot: None, reference: None }
    }

    /// A RAW decode: keeps the linear pixels and derives the 8-bit sRGB view from them.
    pub fn from_linear(width: u32, height: u32, linear: Vec<f32>, as_shot: (f32, f32)) -> Self {
        Self { as_shot: Some(as_shot), ..Self::from_wide(width, height, linear) }
    }

    /// Linear pixels that didn't come from a RAW (a file wider or deeper than 8-bit sRGB):
    /// keeps them and derives the 8-bit sRGB view from them, without an As-shot white.
    pub fn from_wide(width: u32, height: u32, linear: Vec<f32>) -> Self {
        let mut rgb = vec![0u8; linear.len()];
        par_lines(&mut rgb, (width as usize * 3).max(1), |first, out| {
            let from = &linear[first * width as usize * 3..];
            for (byte, &v) in out.iter_mut().zip(from) {
                // What sRGB can't hold is cut off at its edge, a channel at a time.
                *byte = (develop::encode_srgb(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        });
        Self { width, height, rgb, linear: Some(linear), as_shot: None, scale: 1.0, shot: None, reference: None }
    }

    /// The same pixels, knowing the camera and lens they came from.
    pub fn with_shot(mut self, shot: Option<Arc<lens::ShotInfo>>) -> Self {
        self.shot = shot;
        self
    }

    /// The same pixels, with the camera's own rendering of them to match.
    pub fn with_reference(mut self, reference: Option<Arc<profile::Reference>>) -> Self {
        self.reference = reference;
        self
    }

    /// A small copy, at most `max_edge` pixels on its long side, each pixel the average of
    /// the block it stands for. It keeps what is known of the camera and its rendering.
    pub fn shrunk(&self, max_edge: u32) -> SourceImage {
        let (w, h) = (self.width as usize, self.height as usize);
        let factor = (w.max(h) as f32 / max_edge.max(1) as f32).max(1.0);
        let (ow, oh) = (((w as f32 / factor).round() as usize).max(1), ((h as f32 / factor).round() as usize).max(1));
        let mut rgb = Vec::with_capacity(ow * oh * 3);
        let mut linear = self.linear.as_ref().map(|_| Vec::with_capacity(ow * oh * 3));
        for oy in 0..oh {
            let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1));
            for ox in 0..ow {
                let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1));
                let count = ((y1 - y0) * (x1 - x0)) as f32;
                let (mut bytes, mut light) = ([0u32; 3], [0.0f32; 3]);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let at = (y * w + x) * 3;
                        for c in 0..3 {
                            bytes[c] += self.rgb[at + c] as u32;
                            if let Some(source) = &self.linear {
                                light[c] += source[at + c];
                            }
                        }
                    }
                }
                rgb.extend(bytes.map(|sum| (sum as f32 / count + 0.5) as u8));
                if let Some(out) = linear.as_mut() {
                    out.extend(light.map(|sum| sum / count));
                }
            }
        }
        SourceImage {
            width: ow as u32,
            height: oh as u32,
            rgb,
            linear,
            as_shot: self.as_shot,
            scale: self.scale * ow as f32 / w as f32,
            shot: self.shot.clone(),
            reference: self.reference.clone(),
        }
    }

    /// The same pixels, as a scaled-down view of a larger original.
    pub fn at_scale(mut self, scale: f32) -> Self {
        self.scale = if scale.is_finite() && scale > 0.0 { scale.min(1.0) } else { 1.0 };
        self
    }
}

/// A source plus the per-image data the develop pipeline reuses between edits: luminance and two
/// blurred copies of it for texture (fine detail) and clarity (local contrast).
pub struct Prepared {
    pub source: Arc<SourceImage>,
    pub(crate) luma: Vec<f32>,
    /// The two blurs, worked out when first asked for: see [`Self::fine`] and [`Self::coarse`].
    fine: std::sync::OnceLock<Vec<f32>>,
    coarse: std::sync::OnceLock<Vec<f32>>,
    /// The sharpening and noise reduction maps last worked out, and the settings they were for:
    /// a tone or colour edit develops again without redoing them.
    detail: std::sync::Mutex<Option<(detail::DetailSettings, Arc<detail::DetailMaps>)>>,
    /// The lens profile last looked up, with the lens it was looked up for (0: EXIF's).
    profile: std::sync::Mutex<Option<(u32, Option<Arc<lens::Profile>>)>>,
    /// The chromatic aberration measured from the pixels, once it has been asked for.
    fringe: std::sync::OnceLock<Option<[[f32; 5]; 2]>>,
    /// The camera-matching look fitted to this photo, once it has been asked for.
    camera_look: std::sync::OnceLock<Option<Arc<profile::Lut3>>>,
    /// What the GPU pipeline keeps for this photo: its pixels and maps as textures.
    pub(crate) gpu: gpu::Cache,
    retouched: std::sync::Mutex<Option<(retouch::Retouches, Arc<Prepared>)>>,
    positive: std::sync::Mutex<Option<PositiveCache>>,
    pub(crate) remove_patches: retouch::PatchCache,
}

struct PositiveCache {
    negative: negative::Negative,
    lens: Option<lens::LensGain>,
    prepared: Arc<Prepared>,
}

impl Prepared {
    /// Everything a develop reuses, worked out now: for a photo that will be developed again
    /// and again as it is edited.
    pub fn new(source: Arc<SourceImage>) -> Self {
        let prepared = Self::for_one_develop(source);
        prepared.fine();
        prepared.coarse();
        prepared
    }

    /// The brightness blurred a little: Texture's fine detail, and Defringe's edges.
    pub(crate) fn fine(&self) -> &[f32] {
        let (w, h) = (self.source.width as usize, self.source.height as usize);
        self.fine.get_or_init(|| blur(&self.luma, w, h, fine_radius(w)))
    }

    /// The brightness blurred widely: Clarity's local contrast.
    pub(crate) fn coarse(&self) -> &[f32] {
        let (w, h) = (self.source.width as usize, self.source.height as usize);
        self.coarse.get_or_init(|| blur(&self.luma, w, h, (w / 40).max(2)))
    }

    /// For a photo developed once (an export): the blurs are only worked out if its
    /// settings turn out to use them.
    pub fn for_one_develop(source: Arc<SourceImage>) -> Self {
        let (w, h) = (source.width as usize, source.height as usize);
        let mut brightness = vec![0.0f32; w * h];
        par_lines(&mut brightness, w.max(1), |first, out| {
            for (value, p) in out.iter_mut().zip(source.rgb[first * w * 3..].chunks_exact(3)) {
                *value = luma([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]);
            }
        });
        let luma = brightness;
        Self { source, luma, fine: Default::default(), coarse: Default::default(), detail: Default::default(), profile: Default::default(), fringe: Default::default(), camera_look: Default::default(), gpu: Default::default(), retouched: Default::default(), positive: Default::default(), remove_patches: Default::default() }
    }

    /// Reuse the corrected pixels and detail maps during later color and tone edits.
    pub(crate) fn retouched(&self, edits: retouch::Retouches) -> Option<Arc<Prepared>> {
        if edits.is_empty() || edits.get().iter().all(|item| !item.enabled || item.opacity == 0.0) {
            return None;
        }
        let mut cache = self.retouched.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((for_edits, prepared)) = &*cache && *for_edits == edits {
            return Some(prepared.clone());
        }
        let prepared = Arc::new(Self::for_one_develop(Arc::new(retouch::corrected(self, edits))));
        *cache = Some((edits, prepared.clone()));
        Some(prepared)
    }

    /// Convert once per film calibration. Colour, tone and detail work on the same
    /// positive pixels even when successive edits use the GPU.
    pub(crate) fn positive(&self, settings: &Settings) -> Option<Arc<Prepared>> {
        let negative = settings.negative?;
        let conversion = negative.active()?;
        let lens = self.capture_gain(settings, (self.width(), self.height()));
        let mut cache = self.positive.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = &*cache && value.negative == negative && value.lens == lens {
            return Some(value.prepared.clone());
        }
        let image = conversion.source(&self.source, lens.as_ref(), (0, 0));
        let prepared = Arc::new(Self::for_one_develop(Arc::new(image)));
        *cache = Some(PositiveCache { negative, lens, prepared: prepared.clone() });
        Some(prepared)
    }

    pub(crate) fn capture_gain(&self, settings: &Settings, (w, h): (u32, u32)) -> Option<lens::LensGain> {
        lens::LensGain::new(settings, self.correction(settings).as_ref(), (w as f32, h as f32))
    }

    /// The sharpening and noise reduction maps for `settings`, or `None` when they ask for none.
    pub(crate) fn detail_maps(&self, settings: &Settings) -> Option<Arc<detail::DetailMaps>> {
        let wanted = detail::DetailSettings::of(settings)?;
        let mut cache = self.detail.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((made_for, maps)) = &*cache
            && *made_for == wanted
        {
            return Some(maps.clone());
        }
        let (w, h) = (self.source.width as usize, self.source.height as usize);
        let maps = Arc::new(detail::maps(&self.luma, &self.source.rgb, w, h, self.source.scale, &wanted));
        *cache = Some((wanted, maps.clone()));
        Some(maps)
    }

    /// The photo's lens profile: the lens `chosen` (an id in the database), or with 0 the one
    /// the file's EXIF names. `None` when the database has no such lens.
    pub fn profile(&self, chosen: u32) -> Option<Arc<lens::Profile>> {
        let mut cache = self.profile.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((made_for, profile)) = &*cache
            && *made_for == chosen
        {
            return profile.clone();
        }
        let (w, h) = (self.source.width as f32, self.source.height as f32);
        let profile = lens::profile(self.source.shot.as_deref(), chosen, w.max(h) / w.min(h).max(1.0)).map(Arc::new);
        *cache = Some((chosen, profile.clone()));
        profile
    }

    /// The look that brings this photo to the camera's own rendering of it, when the file
    /// carries one and the two can be compared.
    pub fn camera_look(&self) -> Option<Arc<profile::Lut3>> {
        self.camera_look
            .get_or_init(|| profile::fit_camera(&self.source, self.source.reference.as_deref()?).map(Arc::new))
            .clone()
    }

    /// The table for the profile `settings` name and how much of it to apply, or `None`
    /// when there is nothing to apply: the default profile, an Amount of 0, or the camera's
    /// profile on a photo that has no camera rendering to match.
    pub(crate) fn look(&self, settings: &Settings) -> Option<(Arc<profile::Lut3>, f32)> {
        let amount = settings.get(Param::ProfileAmount) / 100.0;
        if amount == 0.0 || settings.profile == profile::DEFAULT {
            return None;
        }
        let table = if settings.profile == profile::CAMERA { self.camera_look() } else { profile::table(settings.profile) };
        Some((table?, amount))
    }

    /// The RAW decoder has already applied the camera's own lens corrections to these pixels.
    pub fn lens_corrected(&self) -> bool {
        self.source.shot.as_ref().is_some_and(|shot| shot.built_in)
    }

    /// The profile's corrections for this shot, when `settings` ask for a profile and the
    /// pixels don't already have the camera's own.
    pub(crate) fn correction(&self, settings: &Settings) -> Option<lensfun::Correction> {
        (settings.lens.on && settings.lens.profile && !self.lens_corrected())
            .then(|| self.profile(settings.lens.lens))
            .flatten()
            .map(|p| p.correction)
    }

    /// The geometry `settings` ask for on this photo, at `w` × `h` pixels (this source's own
    /// size, or the original's when the same photo is developed in tiles).
    pub fn warp_at(&self, settings: &Settings, w: f32, h: f32) -> geometry::Warp {
        if settings.lens.on || settings.transform.on {
            let correction = self.correction(settings);
            // Without a profile's measurements, go by the photo itself.
            let fringe = (settings.lens.on && settings.lens.remove_ca && correction.is_none_or(|c| c.tca.is_none()))
                .then(|| *self.fringe.get_or_init(|| lens::measure_fringe(&self.source)))
                .flatten();
            geometry::Warp::new(settings, correction.as_ref(), fringe, w, h)
        } else {
            geometry::Warp::new(settings, None, None, w, h)
        }
    }

    pub fn warp(&self, settings: &Settings) -> geometry::Warp {
        self.warp_at(settings, self.source.width as f32, self.source.height as f32)
    }

    pub fn width(&self) -> u32 {
        self.source.width
    }

    pub fn height(&self) -> u32 {
        self.source.height
    }
}

pub(crate) fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The texture blur's radius for an image `width` pixels wide.
pub(crate) fn fine_radius(width: usize) -> usize {
    (width / 500).max(1)
}

/// Three box-blur passes per axis approximate a Gaussian of roughly `radius`.
pub(crate) fn blur(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut a = src.to_vec();
    let mut b = vec![0.0; src.len()];
    // Every line is blurred on its own, so the lines are shared out between the cores.
    let lines = |from: &[f32], to: &mut [f32], length: usize| {
        par_lines(to, length, |first, out| {
            for (i, line) in out.chunks_mut(length).enumerate() {
                let at = (first + i) * length;
                box_line(&from[at..at + length], line, radius);
            }
        });
    };
    for _ in 0..3 {
        lines(&a, &mut b, w);
        transpose(&b, &mut a, w, h);
        lines(&a, &mut b, h);
        transpose(&b, &mut a, h, w);
    }
    a
}

/// For timing: do the steps [`par_lines`] shares out on one core, as they were done before L28.
#[cfg(test)]
pub(crate) static ONE_AT_A_TIME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How many threads per-pixel work is shared out between. In a browser it is one: this build
/// has no threads to start there.
#[cfg(any(target_os = "macos", target_os = "linux"))]
static RESERVED_CORES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn set_reserved_cores(cores: u32) {
    RESERVED_CORES.store(cores, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn cores() -> usize {
    if cfg!(target_family = "wasm") {
        return 1;
    }
    let available = std::thread::available_parallelism().map_or(4, |n| n.get());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let available = available.saturating_sub(RESERVED_CORES.load(std::sync::atomic::Ordering::Relaxed) as usize);
    available.max(1)
}

/// `std::thread::scope`, for sharing work out. In a browser, where no thread can be started,
/// a job is run where it is spawned.
#[cfg(not(target_family = "wasm"))]
pub(crate) use std::thread::scope;

#[cfg(target_family = "wasm")]
pub(crate) use inline::scope;

#[cfg(target_family = "wasm")]
mod inline {
    pub(crate) struct Scope;
    pub(crate) struct Handle<T>(T);

    impl Scope {
        pub(crate) fn spawn<T>(&self, job: impl FnOnce() -> T) -> Handle<T> {
            Handle(job())
        }
    }

    impl<T> Handle<T> {
        pub(crate) fn join(self) -> std::thread::Result<T> {
            Ok(self.0)
        }
    }

    pub(crate) fn scope<T>(f: impl FnOnce(&Scope) -> T) -> T {
        f(&Scope)
    }
}

/// Below this many values, [`par_lines`] works on the calling thread.
const SMALL_WORK: usize = 1 << 19;

/// Run `f` over bands of whole lines of `out` (each `length` long) on all cores. `f` gets
/// the index of its band's first line.
pub(crate) fn par_lines<T: Send>(out: &mut [T], length: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let count = out.len() / length.max(1);
    let threads = cores().min(count.max(1));
    #[cfg(test)]
    let threads = if ONE_AT_A_TIME.load(std::sync::atomic::Ordering::Relaxed) { 1 } else { threads };
    // A thumbnail's worth of work is done sooner than threads can be started for it.
    if threads <= 1 || out.len() < SMALL_WORK {
        return f(0, out);
    }
    let band = count.div_ceil(threads).max(1);
    scope(|scope| {
        for (i, part) in out.chunks_mut(band * length.max(1)).enumerate() {
            let f = &f;
            scope.spawn(move || f(i * band, part));
        }
    });
}

fn box_line(src: &[f32], dst: &mut [f32], r: usize) {
    let n = src.len();
    let at = |i: isize| src[i.clamp(0, n as isize - 1) as usize];
    let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
    let norm = 1.0 / (2 * r + 1) as f32;
    for i in 0..n {
        dst[i] = sum * norm;
        sum += at(i as isize + r as isize + 1) - at(i as isize - r as isize);
    }
}

fn transpose(src: &[f32], dst: &mut [f32], w: usize, h: usize) {
    // Written a line of the result at a time, so the lines can be shared out too.
    par_lines(dst, h, |first, out| {
        for (i, line) in out.chunks_mut(h).enumerate() {
            let x = first + i;
            for (y, value) in line.iter_mut().enumerate() {
                *value = src[y * w + x];
            }
        }
    });
}

/// Run `f` over horizontal bands of `buffer` on all cores. `f` gets the first row index of its
/// band and the band's bytes; the results come back in band order.
pub(crate) fn par_rows<T: Send>(
    buffer: &mut [u8],
    row_bytes: usize,
    f: impl Fn(usize, &mut [u8]) -> T + Sync,
) -> Vec<T> {
    let rows = buffer.len() / row_bytes.max(1);
    let threads = cores().min(rows.max(1));
    let band_rows = rows.div_ceil(threads).max(1);
    scope(|scope| {
        let handles: Vec<_> = buffer
            .chunks_mut(band_rows * row_bytes)
            .enumerate()
            .map(|(i, band)| {
                let f = &f;
                scope.spawn(move || f(i * band_rows, band))
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("band worker panicked")).collect()
    })
}
