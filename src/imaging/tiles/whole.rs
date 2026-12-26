//! Regions of a photo cut from a decode of the whole of it.
//!
//! The photo is decoded when its first region is asked for and kept, for every thread, until
//! another photo's is: one photo is zoomed into at a time, and a whole photo is a lot to keep.
//! A smaller level is the full-size pixels averaged, worked out when first asked for.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::Region;
use crate::imaging::SourceImage;
use crate::imaging::decode::decode_file;

/// A file as it was when it was decoded: its path and when it was last written (another editor
/// may save over it).
type Key = (PathBuf, Option<std::time::SystemTime>);

/// The photo last asked for, at each level asked for so far (level 0 first).
static KEPT: Mutex<Option<(Key, Vec<(u32, Arc<SourceImage>)>)>> = Mutex::new(None);

#[cfg(target_os = "linux")]
pub(super) fn evict_other(path: &Path) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if kept.as_ref().is_some_and(|((file, _), _)| file != path) {
        *kept = None;
    }
}

/// `path` at `level`, decoding or shrinking it if it isn't kept. Whoever else wants it
/// meanwhile waits here rather than decoding it again.
fn level(path: &Path, level: u32) -> Result<Arc<SourceImage>, String> {
    let key: Key = (path.to_path_buf(), std::fs::metadata(path).and_then(|m| m.modified()).ok());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if kept.as_ref().is_none_or(|(of, _)| *of != key) {
        *kept = Some((key, vec![(0, Arc::new(decode_file(path, None)?))]));
    }
    let levels = &mut kept.as_mut().expect("just decoded").1;
    if let Some((_, found)) = levels.iter().find(|(l, _)| *l == level) {
        return Ok(found.clone());
    }
    let full = levels[0].1.clone();
    let edge = (full.width.max(full.height) >> level.min(31)).max(1);
    let small = Arc::new(full.shrunk(edge).at_scale(1.0 / (1u64 << level.min(31)) as f32));
    levels.push((level, small.clone()));
    Ok(small)
}

pub fn level_size(path: &Path, at: u32) -> Result<(u32, u32), String> {
    level(path, at).map(|image| (image.width, image.height))
}

pub fn render_region(path: &Path, at: u32, x: i64, y: i64, w: u32, h: u32) -> Result<Region, String> {
    let image = level(path, at)?;
    let (iw, ih) = (image.width as i64, image.height as i64);
    let mut rgb = vec![0u8; w as usize * h as usize * 3];
    let mut linear = image.linear.as_ref().map(|_| vec![0f32; rgb.len()]);
    // The columns of the region that are on the image, and where they start in each.
    let (from, to) = (x.clamp(0, iw), (x + w as i64).clamp(0, iw));
    if from < to {
        let (into, count) = ((from - x) as usize * 3, (to - from) as usize * 3);
        for row in 0..h as i64 {
            let sy = y + row;
            if sy < 0 || sy >= ih {
                continue;
            }
            let (src, dst) = ((sy * iw + from) as usize * 3, row as usize * w as usize * 3 + into);
            rgb[dst..dst + count].copy_from_slice(&image.rgb[src..src + count]);
            if let (Some(out), Some(light)) = (linear.as_mut(), image.linear.as_ref()) {
                out[dst..dst + count].copy_from_slice(&light[src..src + count]);
            }
        }
    }
    let source = SourceImage { width: w, height: h, rgb, linear, as_shot: image.as_shot, scale: image.scale, shot: None, reference: None };
    Ok(Region { source })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A region is the file's own pixels where it is on the image and black where it isn't,
    /// a smaller level is the pixels averaged, and a file written again is read again.
    #[test]
    fn regions_are_cut_from_the_whole_photo() {
        let dir = std::env::temp_dir().join(format!("laika-tiles-whole-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("photo.png");
        let pixel = |x: u32, y: u32| [x as u8, 255 - y as u8, ((x + y) / 2) as u8];
        image::RgbImage::from_fn(200, 120, |x, y| image::Rgb(pixel(x, y))).save(&path).unwrap();

        assert_eq!(level_size(&path, 0).unwrap(), (200, 120));
        let tile = render_region(&path, 0, 40, 30, 64, 48).unwrap().source;
        assert_eq!((tile.width, tile.height, tile.scale), (64, 48, 1.0));
        for (x, y) in [(0u32, 0u32), (63, 47), (17, 5)] {
            let at = (y * 64 + x) as usize * 3;
            assert_eq!(tile.rgb[at..at + 3], pixel(40 + x, 30 + y), "at {x}, {y}");
        }
        // Off the image is black; what is on it is in its place.
        let corner = render_region(&path, 0, -8, -8, 32, 32).unwrap().source;
        assert_eq!(corner.rgb[..3], [0, 0, 0]);
        assert_eq!(corner.rgb[(31 * 32 + 31) * 3..], pixel(23, 23));
        let past = render_region(&path, 0, 190, 110, 32, 32).unwrap().source;
        assert_eq!(past.rgb[..3], pixel(190, 110));
        assert_eq!(past.rgb[(31 * 32 + 31) * 3..], [0, 0, 0]);
        assert!(render_region(&path, 0, 500, 500, 8, 8).unwrap().source.rgb.iter().all(|v| *v == 0));
        // Half size: each pixel the average of four.
        assert_eq!(level_size(&path, 1).unwrap(), (100, 60));
        let half = render_region(&path, 1, 0, 0, 100, 60).unwrap().source;
        assert_eq!(half.scale, 0.5);
        let mean = |x: u32, y: u32| {
            let four = [pixel(x, y), pixel(x + 1, y), pixel(x, y + 1), pixel(x + 1, y + 1)];
            [0, 1, 2].map(|c| (four.iter().map(|p| p[c] as f32).sum::<f32>() / 4.0 + 0.5) as u8)
        };
        assert_eq!(half.rgb[(10 * 100 + 20) * 3..(10 * 100 + 21) * 3], mean(40, 20));

        // Saved over: the next region is of the new file. (Its time of writing is what tells.)
        std::thread::sleep(std::time::Duration::from_millis(20));
        image::RgbImage::from_pixel(80, 50, image::Rgb([9, 8, 7])).save(&path).unwrap();
        assert_eq!(level_size(&path, 0).unwrap(), (80, 50));
        assert_eq!(render_region(&path, 0, 0, 0, 4, 4).unwrap().source.rgb[..3], [9, 8, 7]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
