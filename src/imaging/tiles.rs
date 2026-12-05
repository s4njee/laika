//! Full-resolution regions of a photo for zooming in, rendered tile by tile.
//!
//! Levels halve the resolution: level 0 is the full-size image, level 1 half size, and so on.
//!
//! On a Mac the regions come from Core Image ([`core_image`]), which reads only what a region
//! needs. Anywhere else the photo is decoded once, whole, and regions are cut from that
//! ([`whole`]): slower to the first tile and heavier on memory, but it asks nothing of the
//! system.

use std::path::Path;

use super::SourceImage;

#[cfg(target_os = "macos")]
mod core_image;
// (On a Mac only its tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod whole;

#[cfg(target_os = "macos")]
use core_image as source;
#[cfg(not(target_os = "macos"))]
use whole as source;

/// Pixels of one region: linear light (extended linear sRGB, not clamped) for RAW and for a
/// file that holds more than 8-bit sRGB can, 8-bit sRGB otherwise (as the preview path).
pub struct Region {
    pub source: SourceImage,
}

/// The size of `path` at `level`, oriented.
pub fn level_size(path: &Path, level: u32) -> Result<(u32, u32), String> {
    source::level_size(path, level)
}

/// Render the region `x, y, w, h` (in pixels of `level`, top-left origin) of `path`. Parts outside
/// the image come back black.
pub fn render_region(path: &Path, level: u32, x: i64, y: i64, w: u32, h: u32) -> Result<Region, String> {
    source::render_region(path, level, x, y, w, h)
}
