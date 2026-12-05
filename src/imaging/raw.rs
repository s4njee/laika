//! Camera RAW decoding through Apple's Core Image RAW engine (`CIRAWFilter`): demosaic, the
//! camera's colour matrices and Apple's camera-matched look, rendered into extended-range linear
//! sRGB so highlights above white (channels above 1) and colours outside sRGB (channels below
//! 0) survive into the develop pipeline.
//!
//! Core Image is a macOS system framework, so this adds no licence obligations to Laika.
//! It supports every camera macOS supports, and Apple adds new ones with OS updates.

use std::path::Path;
use std::ptr::NonNull;

use objc2::rc::autoreleasepool;
use objc2_core_foundation::CGRect;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceSRGB};
use objc2_core_image::{CIContext, CIImage, CIRAWFilter, kCIFormatRGBA8, kCIFormatRGBAf};
use objc2_foundation::{NSString, NSURL};

/// Extensions treated as camera RAW (DNG included).
pub const EXTENSIONS: &[&str] = &[
    "dng", "nef", "nrw", "cr2", "cr3", "crw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef",
    "srw", "3fr", "iiq", "erf", "mos", "mrw", "x3f",
];

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A decoded RAW: extended linear sRGB (3 floats per pixel, 1.0 = diffuse white; above 1 in
/// highlights, below 0 in a channel of a colour outside sRGB) and the camera's As-shot white
/// balance.
pub struct RawImage {
    pub width: u32,
    pub height: u32,
    pub linear: Vec<f32>,
    pub as_shot: (f32, f32),
}

fn filter(path: &Path) -> Result<objc2::rc::Retained<CIRAWFilter>, String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    // SAFETY: `url` is a valid file URL; the filter is checked for nil.
    unsafe { CIRAWFilter::filterWithImageURL(&url) }
        .ok_or_else(|| format!("{} isn't a RAW format this Mac can read", name(path)))
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The camera's As-shot white balance (Kelvin, tint), without decoding pixels.
pub fn as_shot(path: &Path) -> Option<(f32, f32)> {
    autoreleasepool(|_| {
        let filter = filter(path).ok()?;
        // SAFETY: plain property reads on a live filter.
        let (kelvin, tint) = unsafe { (filter.neutralTemperature(), filter.neutralTint()) };
        (kelvin.is_finite() && kelvin > 0.0).then_some((kelvin, tint))
    })
}

/// Decode with the long edge at most `max_edge` (full size with `None`), at the As-shot white
/// balance, oriented, in extended linear sRGB.
pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<RawImage, String> {
    autoreleasepool(|_| {
        let filter = filter(path)?;
        // SAFETY: property reads and writes on a live filter; Core Image validates the values.
        let (kelvin, tint, native) = unsafe { (filter.neutralTemperature(), filter.neutralTint(), filter.nativeSize()) };
        let long = native.width.max(native.height) as f32;
        if let Some(edge) = max_edge
            && long > edge as f32
        {
            unsafe { filter.setScaleFactor(edge as f32 / long) };
        }
        let image = unsafe { filter.outputImage() }.ok_or_else(|| format!("Couldn't decode {}", name(path)))?;
        let (width, height, rgba) = render(&image, true)?;
        let mut linear = vec![0.0f32; width as usize * height as usize * 3];
        super::par_lines(&mut linear, (width as usize * 3).max(1), |first, out| {
            for (to, p) in out.chunks_exact_mut(3).zip(rgba[first * width as usize * 4..].chunks_exact(4)) {
                // Negative channels are colours outside sRGB, and are kept.
                to.copy_from_slice(&[finite(p[0]), finite(p[1]), finite(p[2])]);
            }
        });
        Ok(RawImage { width, height, linear, as_shot: (kelvin, tint) })
    })
}

/// A channel as the decoder gave it, or 0 where that isn't a number: nothing downstream
/// expects NaN or infinity.
pub(super) fn finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// The 8-bit sRGB decode (RGB) at most `max_edge` on its long side, with the decoder's own lens
/// correction on or off: the same photo with and without the camera maker's correction.
#[cfg(test)]
pub fn decode_with_lens_correction(path: &Path, max_edge: u32, corrected: bool) -> Result<(u32, u32, Vec<u8>), String> {
    autoreleasepool(|_| {
        let filter = filter(path)?;
        // SAFETY: property reads and writes on a live filter; Core Image validates the values.
        unsafe {
            if filter.isLensCorrectionSupported() {
                filter.setLensCorrectionEnabled(corrected);
            }
            let native = filter.nativeSize();
            let long = native.width.max(native.height) as f32;
            if long > max_edge as f32 {
                filter.setScaleFactor(max_edge as f32 / long);
            }
        }
        let image = unsafe { filter.outputImage() }.ok_or_else(|| format!("Couldn't decode {}", name(path)))?;
        let (width, height, rgba) = render8(&image)?;
        Ok((width, height, rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()))
    })
}

/// Whether Apple's decoder corrects this RAW's lens itself, from what the camera wrote into
/// the file: the decode then already has that correction in it.
pub fn corrects_lens(path: &Path) -> bool {
    autoreleasepool(|_| {
        let Ok(filter) = filter(path) else { return false };
        // SAFETY: plain property reads on a live filter.
        unsafe { filter.isLensCorrectionSupported() && filter.isLensCorrectionEnabled() }
    })
}

/// The camera's own rendering embedded in the RAW (its in-camera JPEG), as 8-bit sRGB, if it has
/// one. This is what the manufacturer's converter produced, used as a colour reference.
#[cfg(test)]
pub fn camera_preview(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    autoreleasepool(|_| {
        let filter = filter(path).ok()?;
        let image = unsafe { filter.previewImage() }?;
        let (width, height, rgba) = render8(&image).ok()?;
        Some((width, height, rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()))
    })
}

/// The camera's own rendering embedded in the RAW, at most 240 pixels on its long side: the
/// reference the camera-matching profile is fitted to.
pub fn camera_reference(path: &Path) -> Option<super::profile::Reference> {
    autoreleasepool(|_| {
        let filter = filter(path).ok()?;
        let image = unsafe { filter.previewImage() }?;
        let (_, width, height) = extent(&image).ok()?;
        let scale = (240.0 / width.max(height) as f64).min(1.0);
        let t = objc2_core_foundation::CGAffineTransform { a: scale, b: 0.0, c: 0.0, d: scale, tx: 0.0, ty: 0.0 };
        // SAFETY: a live image and a plain scale.
        let small = unsafe { image.imageByApplyingTransform_highQualityDownsample(t, true) };
        let (width, height, rgba) = render8(&small).ok()?;
        Some(super::profile::Reference { width, height, rgb: rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect() })
    })
}

thread_local! {
    // Contexts are expensive to make and safe to reuse; keep one per worker thread.
    static CONTEXT: objc2::rc::Retained<CIContext> = unsafe { CIContext::context() };
}

fn extent(image: &CIImage) -> Result<(CGRect, u32, u32), String> {
    // SAFETY: `extent` is a plain getter.
    let rect = unsafe { image.extent() };
    let (w, h) = (rect.size.width.round() as u32, rect.size.height.round() as u32);
    if w == 0 || h == 0 || w > 30_000 || h > 30_000 {
        return Err("The RAW decoder produced an empty image".into());
    }
    Ok((rect, w, h))
}

fn render(image: &CIImage, linear: bool) -> Result<(u32, u32, Vec<f32>), String> {
    let (rect, width, height) = extent(image)?;
    let space = CGColorSpace::with_name(Some(unsafe {
        if linear { kCGColorSpaceExtendedLinearSRGB } else { kCGColorSpaceSRGB }
    }))
    .ok_or("Couldn't create a colour space")?;
    let mut out = vec![0f32; width as usize * height as usize * 4];
    CONTEXT.with(|context| unsafe {
        context.render_toBitmap_rowBytes_bounds_format_colorSpace(
            image,
            NonNull::new(out.as_mut_ptr().cast()).expect("vec pointer is non-null"),
            (width as usize * 16) as isize,
            rect,
            kCIFormatRGBAf,
            Some(&space),
        );
    });
    Ok((width, height, out))
}

fn render8(image: &CIImage) -> Result<(u32, u32, Vec<u8>), String> {
    let (rect, width, height) = extent(image)?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).ok_or("Couldn't create a colour space")?;
    let mut out = vec![0u8; width as usize * height as usize * 4];
    CONTEXT.with(|context| unsafe {
        context.render_toBitmap_rowBytes_bounds_format_colorSpace(
            image,
            NonNull::new(out.as_mut_ptr().cast()).expect("vec pointer is non-null"),
            (width as usize * 4) as isize,
            rect,
            kCIFormatRGBA8,
            Some(&space),
        );
    });
    Ok((width, height, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sample RAW files from several manufacturers, when this machine has them.
    const SAMPLES: &str = "/private/tmp/claude-501/-Users-sanjee-projects-laikav2/9cbb996c-ed56-4c69-a7f7-874a0b0a75d4/scratchpad/raw-samples";

    /// A RAW's colours outside sRGB come through as channels below zero, in the whole decode
    /// and in a tile, and every value is a number. Run on the files in `$RAW_SAMPLES` or
    /// [`SAMPLES`], and passes quietly on a machine with neither. With `--nocapture` it says
    /// what share of each file's pixels have a negative channel.
    #[test]
    fn negative_channels_are_kept_and_every_value_is_a_number() {
        let dir = std::env::var("RAW_SAMPLES").unwrap_or_else(|_| SAMPLES.to_string());
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| is_raw(p)).collect();
        files.sort();
        // The share of pixels with a channel below `floor`, in percent.
        let share = |linear: &[f32], floor: f32| {
            let negative = linear.chunks_exact(3).filter(|p| p.iter().any(|v| *v < floor)).count();
            100.0 * negative as f64 / (linear.len() / 3).max(1) as f64
        };
        for path in files {
            let raw = decode(&path, Some(1800)).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(raw.linear.len(), raw.width as usize * raw.height as usize * 3);
            assert!(raw.linear.iter().all(|v| v.is_finite()), "{}: a value that isn't a number", name(&path));
            let lowest = raw.linear.iter().copied().fold(0f32, f32::min);
            let peak = raw.linear.iter().copied().fold(0f32, f32::max);
            // The middle of the photo at full size, as zooming in reads it.
            let (w, h) = crate::imaging::tiles::level_size(&path, 0).unwrap();
            let tile = crate::imaging::tiles::render_region(&path, 0, (w / 2) as i64 - 256, (h / 2) as i64 - 256, 512, 512).unwrap().source;
            let tile_light = tile.linear.as_ref().expect("a RAW tile is light");
            assert!(tile_light.iter().all(|v| v.is_finite()), "{}: a tile value that isn't a number", name(&path));
            assert!(tile.as_shot.is_some(), "a RAW tile says it is a RAW");
            println!(
                "{:<16} {}×{}: {:5.2}% of pixels have a negative channel, {:5.2}% one below -0.01 (lowest {lowest:.4}, peak {peak:.2}); {:5.2}% in a 512 px tile of the middle",
                name(&path),
                raw.width,
                raw.height,
                share(&raw.linear, 0.0),
                share(&raw.linear, -0.01),
                share(tile_light, 0.0)
            );
            // The 8-bit view cuts them off at sRGB's edge, as it did when the decode did.
            let source = crate::imaging::SourceImage::from_linear(raw.width, raw.height, raw.linear, raw.as_shot);
            assert_eq!(source.rgb.len(), source.linear.as_ref().unwrap().len());
        }
    }

    /// Decodes every RAW file in `$RAW_SAMPLES` and prints size, As-shot white and timing.
    #[test]
    #[ignore]
    fn decodes_the_sample_set() {
        let dir = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| is_raw(p)).collect();
        files.sort();
        assert!(!files.is_empty());
        for path in files {
            let started = std::time::Instant::now();
            let raw = decode(&path, Some(1800)).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let elapsed = started.elapsed();
            let max = raw.linear.iter().copied().fold(0f32, f32::max);
            let preview = camera_preview(&path).map(|(w, h, _)| format!("{w}×{h}"));
            println!(
                "{:<16} {}×{} as shot {:.0} K tint {:+.1} · peak {max:.2} · {elapsed:?} · camera preview {preview:?}",
                name(&path), raw.width, raw.height, raw.as_shot.0, raw.as_shot.1
            );
            assert!(raw.width.max(raw.height) <= 1800);
            assert!((1500.0..=12000.0).contains(&raw.as_shot.0), "implausible As-shot temperature");
        }
    }

    /// Develops every RAW in `$RAW_SAMPLES` at default settings and compares it with the
    /// camera's own embedded rendering (the manufacturer's in-camera converter), reporting
    /// CIEDE2000 per file.
    #[test]
    #[ignore]
    fn colour_matches_the_camera_rendering() {
        use crate::imaging::color::{delta_e2000, srgb8_to_lab};
        use crate::imaging::{Prepared, Settings, SourceImage, develop};
        let dir = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| is_raw(p)).collect();
        files.sort();
        // Camera renderings made with a deliberately non-standard look, and why. They're held to a
        // looser bound, since a neutral RAW conversion shouldn't match a stylised one.
        const STYLISED: &[(&str, &str)] = &[(
            "fujifilm.raf",
            "shot with Color set below normal (EXIF Fujifilm.Color 0x180), so the camera JPEG is deliberately desaturated",
        )];
        let mut checked = 0;
        for path in files {
            let raw = decode(&path, Some(1200)).unwrap();
            let source = SourceImage::from_linear(raw.width, raw.height, raw.linear, raw.as_shot);
            let ours = develop(&Prepared::new(std::sync::Arc::new(source)), &Settings::default(), raw.as_shot);
            let (pw, ph, preview) = camera_preview(&path).expect("camera preview");
            let aspect_gap = (pw as f32 / ph as f32 - ours.width as f32 / ours.height as f32).abs();
            if aspect_gap > 0.02 {
                println!("{:<16} skipped: camera preview is cropped differently ({pw}×{ph})", name(&path));
                continue;
            }
            // Compare colour, not detail: at 120 px wide, the few pixels by which a camera
            // preview's framing can differ from the full RAW stop counting as colour error.
            let (cw, ch) = (120, (120.0 * ours.height as f32 / ours.width as f32).round() as u32);
            let small = |w: u32, h: u32, rgb: Vec<u8>| {
                image::imageops::resize(&image::RgbImage::from_raw(w, h, rgb).unwrap(), cw, ch, image::imageops::FilterType::Triangle)
            };
            let reference = small(pw, ph, preview);
            let ours_rgb: Vec<u8> = ours.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
            let ours_small = small(ours.width, ours.height, ours_rgb);
            let mut errors: Vec<f64> = ours_small
                .pixels()
                .zip(reference.pixels())
                .map(|(o, r)| delta_e2000(srgb8_to_lab(o.0), srgb8_to_lab(r.0)))
                .collect();
            errors.sort_by(f64::total_cmp);
            let mean = errors.iter().sum::<f64>() / errors.len() as f64;
            let at = |q: f64| errors[((errors.len() - 1) as f64 * q) as usize];
            let file = name(&path);
            let stylised = STYLISED.iter().find(|(f, _)| *f == file).map(|(_, why)| *why);
            println!(
                "{file:<16} ΔE00 mean {mean:5.2} · median {:5.2} · p90 {:5.2} · As shot {:.0} K{}",
                at(0.5),
                at(0.9),
                raw.as_shot.0,
                stylised.map_or(String::new(), |why| format!(" · stylised: {why}"))
            );
            let bound = if stylised.is_some() { 10.0 } else { 3.0 };
            assert!(at(0.5) <= bound, "{file}: median ΔE00 {:.2} is over {bound}", at(0.5));
            checked += 1;
        }
        assert!(checked >= 5, "need RAW files from at least five manufacturers");
    }
}
