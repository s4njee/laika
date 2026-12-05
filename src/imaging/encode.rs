//! Writing exported files: JPEG, PNG or TIFF, 8 or 16 bits, tagged with (and embedding the ICC
//! profile of) the output colour space, and the original's metadata as the export asks for
//! it. Also renders watermark text.
//!
//! On a Mac that is ImageIO's work and Core Text's ([`image_io`]). Anywhere else the `image`
//! crate writes the pixels and the profile ([`plain`]): the original's metadata is not carried
//! into the file there yet, and there is no watermark text.

use std::path::Path;

use super::output::{ColorSpace, Rgb16};

#[cfg(target_os = "macos")]
mod image_io;
// (On a Mac only its tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod plain;

#[cfg(target_os = "macos")]
use image_io as writer;
#[cfg(not(target_os = "macos"))]
use plain as writer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Png,
    Tiff,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tif",
        }
    }

    /// JPEG is 8-bit only.
    pub fn allows_16_bit(self) -> bool {
        self != Format::Jpeg
    }
}

/// Which of the original's metadata goes into the export (Lightroom's choices).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataScope {
    All,
    /// Everything but camera details (make, model, lens, settings, maker notes).
    AllExceptCamera,
    CopyrightOnly,
}

#[derive(Clone, Debug, Default)]
pub struct CatalogFields {
    pub title: String,
    pub caption: String,
    pub keywords: Vec<String>,
    pub rating: u8,
}

#[derive(Clone, Debug)]
pub struct MetadataOptions {
    pub scope: MetadataScope,
    /// Drop GPS and IPTC location fields.
    pub strip_location: bool,
    /// Drop the owner's name, the camera and lens serial numbers and the creator.
    pub strip_personal: bool,
}


pub struct Encoding<'a> {
    pub format: Format,
    /// JPEG quality, 0–1.
    pub quality: f32,
    pub sixteen_bit: bool,
    pub space: ColorSpace,
    pub source: Option<&'a Path>,
    pub metadata: MetadataOptions,
    pub fields: CatalogFields,
}

/// Encode `image` (already in `space`) into a file's bytes.
pub fn encode(image: &Rgb16, e: &Encoding) -> Result<Vec<u8>, String> {
    writer::encode(image, e)
}

/// Insert an ICC profile (APP2 `ICC_PROFILE`) into a JPEG that has none, after its APP0/APP1
/// headers.
fn embed_jpeg_icc(jpeg: Vec<u8>, icc: &[u8]) -> Vec<u8> {
    if jpeg.len() < 4 || jpeg[0..2] != [0xFF, 0xD8] || icc.len() > 65_519 {
        return jpeg;
    }
    let mut at = 2;
    while at + 4 <= jpeg.len() && jpeg[at] == 0xFF {
        let marker = jpeg[at + 1];
        let length = u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]) as usize;
        if marker == 0xE2 && jpeg[at + 4..].starts_with(b"ICC_PROFILE\0") {
            return jpeg;
        }
        if marker != 0xE0 && marker != 0xE1 {
            break;
        }
        at += 2 + length;
    }
    let mut segment = vec![0xFF, 0xE2];
    segment.extend_from_slice(&((2 + 14 + icc.len()) as u16).to_be_bytes());
    segment.extend_from_slice(b"ICC_PROFILE\0\x01\x01");
    segment.extend_from_slice(icc);
    let mut out = Vec::with_capacity(jpeg.len() + segment.len());
    out.extend_from_slice(&jpeg[..at]);
    out.extend_from_slice(&segment);
    out.extend_from_slice(&jpeg[at..]);
    out
}

/// [`encode`] a JPEG at the highest quality that keeps it within `limit` bytes (to quality 0.1).
pub fn encode_within(image: &Rgb16, e: &Encoding, limit: usize) -> Result<Vec<u8>, String> {
    let first = encode(image, e)?;
    if first.len() <= limit || e.format != Format::Jpeg {
        return Ok(first);
    }
    let (mut lo, mut hi) = (0.1f32, e.quality);
    let mut best = None;
    for _ in 0..7 {
        let mid = (lo + hi) / 2.0;
        let bytes = encode(image, &Encoding { quality: mid, ..e.clone_shallow() })?;
        if bytes.len() <= limit {
            lo = mid;
            best = Some(bytes);
        } else {
            hi = mid;
        }
    }
    match best {
        Some(bytes) => Ok(bytes),
        None => {
            let smallest = encode(image, &Encoding { quality: 0.1, ..e.clone_shallow() })?;
            if smallest.len() <= limit {
                Ok(smallest)
            } else {
                Err(format!("can't fit within {} KB even at the lowest quality", limit / 1024))
            }
        }
    }
}

impl Encoding<'_> {
    fn clone_shallow(&self) -> Self {
        Encoding {
            format: self.format,
            quality: self.quality,
            sixteen_bit: self.sixteen_bit,
            space: self.space,
            source: self.source,
            metadata: self.metadata.clone(),
            fields: self.fields.clone(),
        }
    }
}

/// White `text` on transparent, `size` pixels tall, for a watermark. An error where there is
/// nothing to draw text with.
pub fn render_text(text: &str, size: f32) -> Result<image::RgbaImage, String> {
    #[cfg(target_os = "macos")]
    return Ok(writer::render_text(text, size));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, size);
        Err("Watermark text can't be drawn on this system yet. Use an image for the watermark.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn options() -> MetadataOptions {
        MetadataOptions { scope: MetadataScope::All, strip_location: true, strip_personal: true }
    }

    #[test]
    fn a_size_limit_lowers_quality() {
        let img = Rgb16::from_fn(400, 300, |x, y| Rgb([((x * 7919 + y * 104729) % 65535) as u16, (x * 150) as u16, (y * 200) as u16]));
        let e = Encoding { format: Format::Jpeg, quality: 0.95, sixteen_bit: false, space: ColorSpace::Srgb, source: None, metadata: options(), fields: CatalogFields::default() };
        let full = encode(&img, &e).unwrap().len();
        let limited = encode_within(&img, &e, full / 2).unwrap();
        assert!(limited.len() <= full / 2, "{} > {}", limited.len(), full / 2);
    }
}

