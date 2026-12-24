//! Full-resolution regions of a photo for zooming in, rendered tile by tile.
//!
//! Levels halve the resolution: level 0 is the full-size image, level 1 half size, and so on.
//!
//! On a Mac the regions come from Core Image ([`core_image`]), which reads only what a region
//! needs. Linux can develop native-resolution RAW regions from independently readable sensor
//! data. Other files use a shared full-image decode ([`whole`]).

use std::path::Path;

use super::SourceImage;

#[cfg(target_os = "macos")]
mod core_image;
#[cfg(target_os = "linux")]
mod linux;
// (On a Mac only its tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod whole;

#[cfg(target_os = "macos")]
use core_image as source;
#[cfg(target_os = "linux")]
use linux as source;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use whole as source;

/// Pixels of one region: linear light (extended linear sRGB, not clamped) for RAW and for a
/// file that holds more than 8-bit sRGB can, 8-bit sRGB otherwise (as the preview path).
pub struct Region {
    pub source: SourceImage,
}

/// The size of `path` at `level`, oriented.
pub fn level_size(path: &Path, level: u32) -> Result<(u32, u32), String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if super::tiff_xmp::is_merged_dng(path) {
        return whole::level_size(path, level);
    }
    source::level_size(path, level)
}

/// Render the region `x, y, w, h` (in pixels of `level`, top-left origin) of `path`. Parts outside
/// the image come back black.
pub fn render_region(path: &Path, level: u32, x: i64, y: i64, w: u32, h: u32) -> Result<Region, String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if super::tiff_xmp::is_merged_dng(path) {
        return whole::render_region(path, level, x, y, w, h);
    }
    source::render_region(path, level, x, y, w, h)
}

pub(crate) fn retouch_region(
    image: &mut SourceImage, path: &Path, level: u32, origin: (i64, i64), full: (u32, u32),
    guide: &super::Prepared, edits: super::retouch::Retouches,
) -> Result<(), String> {
    super::retouch::apply(image, (origin.0 as i32, origin.1 as i32), full, guide, edits, |rect| {
        let source = render_region(path, level, i64::from(rect.x), i64::from(rect.y), rect.width, rect.height)?.source;
        Ok(super::retouch::Donor::read(rect, &source, (rect.x, rect.y)))
    })
}
