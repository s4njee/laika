//! Regions of a photo through Core Image, which reads only what a region needs: a RAW is
//! demosaiced around the requested rectangle rather than as a whole, and a JPEG or HEIC is
//! decoded lazily. Each worker thread keeps the photos it has opened, so successive tiles of
//! one photo reuse the decoder.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceSRGB};
use objc2_core_image::{CIContext, CIImage, CIRAWFilter, kCIFormatRGBA8, kCIFormatRGBAf, kCIImageApplyOrientationProperty};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use super::Region;
use crate::imaging::{SourceImage, macos, raw};

struct Opened {
    image: Retained<CIImage>,
    /// Size of the oriented image at this level.
    size: (u32, u32),
    raw: bool,
    /// Not a RAW, but a file that holds more than 8-bit sRGB can: the decoder's own test.
    wide: bool,
}

/// A file as it was when it was opened: its path, the level, and when it was last written.
type OpenKey = (PathBuf, u32, Option<std::time::SystemTime>);

thread_local! {
    static CONTEXT: Retained<CIContext> = unsafe { CIContext::context() };
    // Photos this thread has opened, by path, level and when the file was last written (another
    // editor may save over it). A handful is plenty: tiles of the photo on screen dominate.
    static OPEN: RefCell<HashMap<OpenKey, Opened>> = RefCell::new(HashMap::new());
}

fn url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn open(path: &Path, level: u32) -> Result<Opened, String> {
    let scale = 1.0 / (1u32 << level) as f64;
    let raw = raw::is_raw(path);
    let image = if raw {
        // SAFETY: valid file URL; the filter and its output are checked for nil.
        let filter = unsafe { CIRAWFilter::filterWithImageURL(&url(path)) }.ok_or("not a RAW this Mac can read")?;
        if level > 0 {
            unsafe { filter.setScaleFactor(scale as f32) };
        }
        unsafe { filter.outputImage() }.ok_or("the RAW decoder produced nothing")?
    } else {
        let key = unsafe { kCIImageApplyOrientationProperty };
        let yes = NSNumber::new_bool(true);
        let values: [&AnyObject; 1] = [&yes];
        let options = NSDictionary::<NSString, AnyObject>::from_slices(&[key], &values);
        // SAFETY: valid URL and an options dictionary of the documented type.
        let image = unsafe { CIImage::imageWithContentsOfURL_options(&url(path), Some(&options)) }
            .ok_or("unreadable image")?;
        if level == 0 {
            image
        } else {
            let t = CGAffineTransform { a: scale, b: 0.0, c: 0.0, d: scale, tx: 0.0, ty: 0.0 };
            unsafe { image.imageByApplyingTransform_highQualityDownsample(t, true) }
        }
    };
    let extent = unsafe { image.extent() };
    let size = (extent.size.width.floor() as u32, extent.size.height.floor() as u32);
    if size.0 == 0 || size.1 == 0 {
        return Err("empty image".into());
    }
    let wide = !raw && macos::is_wide(path);
    Ok(Opened { image, size, raw, wide })
}

/// The size of `path` at `level`, oriented.
pub fn level_size(path: &Path, level: u32) -> Result<(u32, u32), String> {
    with_opened(path, level, |opened| Ok(opened.size))
}

fn with_opened<T>(path: &Path, level: u32, f: impl FnOnce(&Opened) -> Result<T, String>) -> Result<T, String> {
    OPEN.with(|open_images| {
        let mut map = open_images.borrow_mut();
        let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let key = (path.to_path_buf(), level, written);
        if !map.contains_key(&key) {
            if map.len() >= 6 {
                map.clear();
            }
            map.insert(key.clone(), open(path, level)?);
        }
        f(&map[&key])
    })
}

/// Render the region `x, y, w, h` (in pixels of `level`, top-left origin) of `path`. Parts outside
/// the image come back black.
pub fn render_region(path: &Path, level: u32, x: i64, y: i64, w: u32, h: u32) -> Result<Region, String> {
    autoreleasepool(|_| {
        with_opened(path, level, |opened| {
            let extent = unsafe { opened.image.extent() };
            // Core Image's origin is bottom-left.
            let bounds = CGRect {
                origin: CGPoint {
                    x: extent.origin.x + x as f64,
                    y: extent.origin.y + extent.size.height - (y + h as i64) as f64,
                },
                size: CGSize { width: w as f64, height: h as f64 },
            };
            let pixels = w as usize * h as usize;
            let source = if opened.raw || opened.wide {
                let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceExtendedLinearSRGB })).ok_or("colour space")?;
                let mut out = vec![0f32; pixels * 4];
                CONTEXT.with(|context| unsafe {
                    context.render_toBitmap_rowBytes_bounds_format_colorSpace(
                        &opened.image,
                        NonNull::new(out.as_mut_ptr().cast()).expect("non-null"),
                        (w as usize * 16) as isize,
                        bounds,
                        kCIFormatRGBAf,
                        Some(&space),
                    )
                });
                // Negative channels are colours outside sRGB, and are kept.
                let source = if opened.raw {
                    let linear = out.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]].map(raw::finite)).collect();
                    // The As-shot white isn't read for a tile: this only says it is a RAW.
                    SourceImage::from_linear(w, h, linear, (0.0, 0.0))
                } else {
                    let linear = out.chunks_exact(4).flat_map(|p| macos::opaque([p[0], p[1], p[2], p[3]])).collect();
                    SourceImage::from_wide(w, h, linear)
                };
                source.at_scale(1.0 / (1u32 << level) as f32)
            } else {
                let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).ok_or("colour space")?;
                let mut out = vec![0u8; pixels * 4];
                CONTEXT.with(|context| unsafe {
                    context.render_toBitmap_rowBytes_bounds_format_colorSpace(
                        &opened.image,
                        NonNull::new(out.as_mut_ptr().cast()).expect("non-null"),
                        (w as usize * 4) as isize,
                        bounds,
                        kCIFormatRGBA8,
                        Some(&space),
                    )
                });
                let rgb = out.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0 / (1u32 << level) as f32, shot: None, reference: None }
            };
            Ok(Region { source })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::decode::decode_file;
    use crate::imaging::macos::tests::{TempDir, sips, tagged};

    /// A tile of a wide file is the same pixels a decode of the whole file has there: light
    /// with its colours outside sRGB, and no RAW. Plain 8-bit sRGB tiles stay 8-bit.
    #[test]
    fn a_tile_of_a_wide_file_agrees_with_the_whole_decode() {
        let dir = TempDir::new("tiles-wide");
        let (plain, p3) = (dir.path("plain.png"), dir.path("p3.png"));
        // Smooth, and saturated enough that most of it is outside sRGB once read as Display P3.
        image::RgbImage::from_fn(256, 192, |x, y| image::Rgb([x as u8, 255 - y as u8, ((x + y) / 2) as u8])).save(&plain).unwrap();
        if !tagged(&plain, "Display P3.icc", &p3) {
            println!("note: skipping (sips couldn't tag a PNG as Display P3)");
            return;
        }
        assert_eq!(level_size(&p3, 0).unwrap(), (256, 192));
        let whole = decode_file(&p3, None).unwrap();
        let light = whole.linear.as_ref().expect("the whole file's light");
        let (x0, y0, w, h) = (40usize, 30usize, 100usize, 80usize);
        let tile = render_region(&p3, 0, x0 as i64, y0 as i64, w as u32, h as u32).unwrap().source;
        assert_eq!((tile.width, tile.height, tile.scale), (100, 80, 1.0));
        assert_eq!(tile.as_shot, None, "not a RAW");
        let found = tile.linear.as_ref().expect("the tile's light");
        let (mut worst, mut worst_byte, mut outside) = (0f32, 0u8, 0);
        for y in 0..h {
            for x in 0..w {
                let (t, s) = ((y * w + x) * 3, ((y0 + y) * 256 + x0 + x) * 3);
                outside += found[t..t + 3].iter().any(|v| *v < 0.0 || *v > 1.0) as usize;
                for c in 0..3 {
                    worst = worst.max((found[t + c] - light[s + c]).abs());
                    worst_byte = worst_byte.max(tile.rgb[t + c].abs_diff(whole.rgb[s + c]));
                }
            }
        }
        println!("tile against whole: light differs by at most {worst}, the 8-bit pixels by {worst_byte}; {outside} of {} pixels are outside sRGB", w * h);
        assert!(worst < 0.004, "light differs by {worst}");
        assert!(worst_byte <= 1, "8-bit pixels differ by {worst_byte}");
        assert!(outside > w * h / 4, "the tile keeps colours outside sRGB: {outside}");
        // Off the image is black, and a smaller level is still light and still no RAW.
        let corner = render_region(&p3, 0, -8, -8, 32, 32).unwrap().source;
        assert!(corner.linear.as_ref().unwrap()[..3].iter().all(|v| *v == 0.0) && corner.rgb[..3] == [0, 0, 0]);
        let last = (31 * 32 + 31) * 3;
        assert!((corner.linear.as_ref().unwrap()[last] - light[(23 * 256 + 23) * 3]).abs() < 0.004);
        let half = render_region(&p3, 1, 0, 0, 128, 96).unwrap().source;
        assert!(half.linear.is_some() && half.as_shot.is_none() && half.scale == 0.5);

        // The same numbers read as sRGB: nothing 8 bits don't hold, so 8-bit tiles as before.
        let srgb = render_region(&plain, 0, x0 as i64, y0 as i64, w as u32, h as u32).unwrap().source;
        assert!(srgb.linear.is_none() && srgb.as_shot.is_none());
        assert_eq!(&srgb.rgb[..3], &[40, 225, 35]);
        // Sixteen bits of sRGB are deep: light again, within the 8-bit pixels' rounding.
        let (deep, tiff) = (dir.path("deep.png"), dir.path("deep.tiff"));
        image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(256, 64, |x, y| image::Rgb([x as u16 * 255, 65535 - x as u16 * 200, y as u16 * 1000]))
            .save(&deep)
            .unwrap();
        if sips(&["-s", "format", "tiff", deep.to_str().unwrap(), "--out", tiff.to_str().unwrap()]) {
            let whole = decode_file(&tiff, None).unwrap();
            let tile = render_region(&tiff, 0, 0, 0, 256, 64).unwrap().source;
            let (found, light) = (tile.linear.as_ref().expect("a deep file's light"), whole.linear.as_ref().unwrap());
            let worst = found.iter().zip(light).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            println!("16-bit tile against whole: light differs by at most {worst}");
            assert!(worst < 0.002 && tile.as_shot.is_none(), "{worst}");
        }
    }

    /// Timing on a 45 MP RAW from `$BIG_RAW`: how long a tile takes, cold and warm.
    #[test]
    #[ignore]
    fn tiles_of_a_45_megapixel_raw() {
        let path = PathBuf::from(std::env::var("BIG_RAW").expect("set BIG_RAW"));
        let t = std::time::Instant::now();
        let (w, h) = level_size(&path, 0).unwrap();
        println!("open {w}×{h}: {:?}", t.elapsed());
        for (i, (x, y)) in [(w / 2, h / 2), (w / 2 + 512, h / 2), (w / 2, h / 2 + 512), (100, 100), (w - 700, h - 700)]
            .into_iter()
            .enumerate()
        {
            let t = std::time::Instant::now();
            let region = render_region(&path, 0, x as i64, y as i64, 640, 640).unwrap();
            let mean: f32 = region.source.linear.as_ref().unwrap().iter().sum::<f32>() / (640.0 * 640.0 * 3.0);
            println!("tile {i} at {x},{y}: {:?} (mean {mean:.3})", t.elapsed());
        }
        let t = std::time::Instant::now();
        render_region(&path, 1, 1000, 1000, 640, 640).unwrap();
        println!("level 1 tile: {:?}", t.elapsed());
    }
}
