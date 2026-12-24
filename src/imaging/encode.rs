//! Writing exported files: JPEG, PNG or TIFF, 8 or 16 bits, tagged with (and embedding the ICC
//! profile of) the output colour space, and the original's metadata as the export asks for
//! it. Also renders watermark text.
//!
//! On a Mac the encoder uses ImageIO ([`image_io`]). Anywhere else the `image`
//! crate writes the pixels and the profile ([`plain`]). Linux also writes filtered metadata.

use std::path::Path;

use super::output::{ColorSpace, Rgb16};

#[cfg(target_os = "macos")]
mod image_io;
// (On a Mac only its tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod plain;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod portable_metadata;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod web;
#[cfg(not(target_family = "wasm"))]
mod jpeg_xl;
pub(crate) mod gain_map;

#[cfg(target_os = "macos")]
use image_io as writer;
#[cfg(not(target_os = "macos"))]
use plain as writer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "macos", target_os = "linux"),
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum Format {
    Jpeg,
    Png,
    Tiff,
    WebP,
    Avif,
    Jxl,
    Heic,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tif",
            Format::WebP => "webp",
            Format::Avif => "avif",
            Format::Jxl => "jxl",
            Format::Heic => "heic",
        }
    }

    pub fn allows_16_bit(self) -> bool {
        matches!(self, Format::Png | Format::Tiff | Format::Jxl)
    }

    pub(crate) fn allows_alpha(self) -> bool {
        matches!(self, Format::Png | Format::Tiff | Format::Jxl)
    }
}

/// Which of the original's metadata goes into the export (Lightroom's choices).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataScope {
    All,
    /// Everything but camera details (make, model, lens, settings, maker notes).
    AllExceptCamera,
    CopyrightOnly,
    None,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogFields {
    pub title: String,
    pub caption: String,
    pub keywords: Vec<String>,
    pub(crate) keywords_authoritative: bool,
    pub(crate) keyword_style: crate::metadata_policy::KeywordStyle,
    pub rating: u8,
    pub(crate) details: crate::photo_metadata::Values,
    pub(crate) location: Option<crate::geo::Location>,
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
    /// Lossy compression quality, 0–1.
    pub quality: f32,
    pub lossless: bool,
    pub sixteen_bit: bool,
    pub space: ColorSpace,
    pub source: Option<&'a Path>,
    pub metadata: MetadataOptions,
    pub fields: CatalogFields,
}

/// Encode `image` (already in `space`) into a file's bytes.
pub fn encode(image: &Rgb16, e: &Encoding) -> Result<Vec<u8>, String> {
    match e.format {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Format::WebP | Format::Avif => web::encode(image, e),
        #[cfg(not(target_family = "wasm"))]
        Format::Jxl => jpeg_xl::encode(image, None, e),
        Format::Heic => encode_heic(image, e),
        Format::Png | Format::Tiff | Format::Jpeg => writer::encode(image, e),
        #[allow(unreachable_patterns)]
        _ => Err("This export format is unavailable on this platform.".into()),
    }
}

pub(crate) fn heic_available() -> bool {
    #[cfg(target_os = "macos")]
    return image_io::heic_available();
    #[cfg(target_os = "linux")]
    return super::heif::encoder_available();
    #[cfg(target_os = "windows")]
    return super::heif_windows::encoder_available();
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    false
}

fn encode_heic(image: &Rgb16, e: &Encoding) -> Result<Vec<u8>, String> {
    if !heic_available() {
        return Err("HEIC export requires a system HEVC image encoder.".into());
    }
    #[cfg(target_os = "macos")]
    return objc2::rc::autoreleasepool(|_| image_io::encode(image, e));
    #[cfg(target_os = "linux")]
    {
        let metadata = portable_metadata::collect(e, image.dimensions())?;
        let profile = super::space::named_icc(e.space).ok_or("Colour profile unavailable")?;
        super::heif::encode(image, e.quality, &profile, &metadata.exif, &metadata.xmp)
    }
    #[cfg(target_os = "windows")]
    {
        if e.space != ColorSpace::Srgb {
            return Err("Windows HEIC export requires sRGB pixels.".into());
        }
        super::heif_windows::encode(image, e.quality)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (image, e);
        Err("HEIC export is unavailable on this platform.".into())
    }
}

pub(crate) fn encode_alpha(image: &Rgb16, alpha: &[u16], e: &Encoding) -> Result<Vec<u8>, String> {
    if !e.format.allows_alpha() || alpha.len() != image.as_raw().len() / 3 {
        return Err("Transparency requires a matching alpha channel and PNG, TIFF, or JPEG XL output.".into());
    }
    if e.format == Format::Jxl {
        #[cfg(not(target_family = "wasm"))]
        return jpeg_xl::encode(image, Some(alpha), e);
        #[cfg(target_family = "wasm")]
        return Err("JPEG XL export is unavailable on this platform.".into());
    }
    writer::encode_with_alpha(image, e, Some(alpha))
}

/// Interleave colour and transparency samples in the order the encoder expects.
pub(crate) fn sample8(sample: u16) -> u8 {
    ((u32::from(sample) * 255 + 32767) / 65535) as u8
}

fn samples(
    image: &Rgb16, alpha: Option<&[u16]>, deep: bool, premultiply: bool,
    order: fn(u16) -> [u8; 2],
) -> Vec<u8> {
    let channels = if alpha.is_some() { 4 } else { 3 };
    let mut bytes = Vec::with_capacity(image.as_raw().len() / 3 * channels * if deep { 2 } else { 1 });
    let mut push = |sample: u16| {
        if deep {
            bytes.extend_from_slice(&order(sample));
        } else {
            bytes.push(sample8(sample));
        }
    };
    if let Some(alpha) = alpha {
        for (pixel, &a) in image.pixels().zip(alpha) {
            for &sample in &pixel.0 {
                push(if a == 0 { 0 } else if premultiply {
                    ((u32::from(sample) * u32::from(a) + 32767) / 65535) as u16
                } else { sample });
            }
            push(a);
        }
    } else {
        for &sample in image.as_raw() {
            push(sample);
        }
    }
    bytes
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn set_keyword_metadata(
    packet: &mut super::xmp::Xmp, keywords: &[String], style: crate::metadata_policy::KeywordStyle,
) {
    if !keywords.is_empty() {
        packet.set_bag("dc:subject", &crate::keywords::metadata_terms(keywords, style));
    }
    if keywords.iter().any(|word| word.contains('|')) {
        packet.set_bag("lr:hierarchicalSubject", keywords);
    }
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
    let minimum = 0.01f32.min(e.quality);
    let (mut lo, mut hi) = (minimum, e.quality);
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
            let smallest = encode(image, &Encoding { quality: minimum, ..e.clone_shallow() })?;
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
            lossless: self.lossless,
            sixteen_bit: self.sixteen_bit,
            space: self.space,
            source: self.source,
            metadata: self.metadata.clone(),
            fields: self.fields.clone(),
        }
    }
}

/// Rasterise white IBM Plex text on transparent pixels for a watermark.
pub fn render_text(text: &str, size: f32) -> Result<image::RgbaImage, String> {
    use super::lettering::{self, Alignment, Style};
    lettering::rasterise(text, Style {
        family: lettering::DEFAULT_FONT, size, colour: [255; 4], alignment: Alignment::Left, shadow: false,
    }, None).ok_or_else(|| "The watermark contains no visible text.".into())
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
        let e = Encoding { format: Format::Jpeg, quality: 0.95, lossless: false, sixteen_bit: false, space: ColorSpace::Srgb, source: None, metadata: options(), fields: CatalogFields::default() };
        let full = encode(&img, &e).unwrap().len();
        let limited = encode_within(&img, &e, full / 2).unwrap();
        assert!(limited.len() <= full / 2, "{} > {}", limited.len(), full / 2);
    }
}


#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn exported_photos_keep_hierarchical_keywords() {
    let temp = tempfile::tempdir().unwrap();
    let pixels = Rgb16::from_pixel(8, 8, image::Rgb([23_000; 3]));
    for format in [Format::Jpeg, Format::Png, Format::Tiff, Format::WebP] {
        let mut options = Encoding {
            format,
            quality: 0.9,
            lossless: false,
            sixteen_bit: false,
            space: ColorSpace::Srgb,
            source: None,
            metadata: MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false },
            fields: CatalogFields {
                title: "Lagoon".into(),
                rating: 4,
                keywords: vec!["Places|Iceland|Jökulsárlón".into(), "ice".into()],
                ..Default::default()
            },
        };
        let path = temp.path().join(format!("lagoon.{}", format.extension()));
        std::fs::write(&path, encode(&pixels, &options).unwrap()).unwrap();
        let packet = crate::metadata::read_packet(&path).unwrap();
        assert_eq!(packet.list("lr:hierarchicalSubject").unwrap_or_default(), ["Places|Iceland|Jökulsárlón", "ice"], "{format:?}");
        assert_eq!(packet.list("dc:subject").unwrap_or_default(), ["Jökulsárlón", "ice"], "{format:?}");
        assert_eq!(packet.get("dc:title").as_deref(), Some("Lagoon"), "{format:?}");
        assert_eq!(packet.get("xmp:Rating").as_deref(), Some("4"), "{format:?}");
        options.metadata.scope = MetadataScope::CopyrightOnly;
        std::fs::write(&path, encode(&pixels, &options).unwrap()).unwrap();
        let packet = crate::metadata::read_packet(&path).unwrap();
        assert!(packet.list("lr:hierarchicalSubject").is_none(), "{format:?}");
    }
}
