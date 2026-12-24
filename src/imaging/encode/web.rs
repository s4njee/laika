//! WebP and AVIF exports share the portable metadata filters.

use image::{ExtendedColorType, ImageEncoder};

use super::{Encoding, Format, portable_metadata};
use crate::imaging::output::{ColorSpace, Rgb16};
use crate::imaging::space;

pub(super) fn encode(image: &Rgb16, settings: &Encoding) -> Result<Vec<u8>, String> {
    let (width, height) = image.dimensions();
    let metadata = portable_metadata::collect(settings, (width, height))?;
    let pixels: Vec<u8> = image.as_raw().iter().map(|&sample| ((u32::from(sample) * 255 + 32_767) / 65_535) as u8).collect();
    let quality = (settings.quality.clamp(0.0, 1.0) * 100.0).round().max(1.0);
    match settings.format {
        Format::WebP => {
            let icc = space::named_icc(settings.space).ok_or("Could not create the WebP colour profile")?;
            let encoded = webpx::Encoder::new_rgb(&pixels, width, height)
                .quality(quality)
                .icc_profile(&icc)
                .encode(webpx::Unstoppable)
                .map_err(|error| error.to_string())?;
            let with_exif = if metadata.exif.is_empty() {
                encoded
            } else {
                webpx::embed_exif(&encoded, &metadata.exif).map_err(|error| error.to_string())?
            };
            if metadata.xmp.is_empty() {
                Ok(with_exif)
            } else {
                webpx::embed_xmp(&with_exif, &metadata.xmp).map_err(|error| error.to_string())
            }
        }
        Format::Avif => {
            if settings.space != ColorSpace::Srgb {
                return Err("AVIF export requires sRGB pixels".into());
            }
            let mut encoded = Vec::new();
            let mut encoder = image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut encoded, 8, quality as u8);
            if !metadata.exif.is_empty() {
                encoder.set_exif_metadata(metadata.exif).map_err(|error| error.to_string())?;
            }
            encoder.write_image(&pixels, width, height, ExtendedColorType::Rgb8).map_err(|error| error.to_string())?;
            Ok(encoded)
        }
        _ => unreachable!("only WebP and AVIF use this encoder"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::encode::{CatalogFields, MetadataOptions, MetadataScope};

    #[test]
    fn web_formats_round_trip_with_quality_and_metadata() {
        let image = Rgb16::from_fn(192, 128, |x, y| {
            let mixed = (x * 197 + y * 113) ^ (x * y * 29);
            image::Rgb([mixed as u16, (mixed * 3) as u16, (mixed * 13) as u16])
        });
        let folder = tempfile::tempdir().unwrap();
        for format in [Format::WebP, Format::Avif] {
            let mut settings = Encoding {
                format,
                quality: 0.35,
                lossless: false,
                sixteen_bit: false,
                space: ColorSpace::Srgb,
                source: None,
                metadata: MetadataOptions { scope: MetadataScope::All, strip_location: true, strip_personal: true },
                fields: CatalogFields { title: "Web photo".into(), ..CatalogFields::default() },
            };
            let small = super::encode(&image, &settings).unwrap();
            settings.quality = 0.90;
            let large = super::encode(&image, &settings).unwrap();
            assert!(small.len() < large.len(), "{format:?} quality 35/90: {}/{}", small.len(), large.len());
            let path = folder.path().join(format!("Export.{}", format.extension()));
            std::fs::write(&path, &large).unwrap();
            let source = crate::imaging::decode::decode_file(&path, None).unwrap();
            assert_eq!((source.width, source.height), (192, 128));
            if format == Format::WebP {
                assert!(webpx::get_icc_profile(&large).unwrap().is_some());
                let packet = webpx::get_xmp(&large).unwrap().unwrap();
                assert!(String::from_utf8_lossy(&packet).contains("Web photo"));
                assert!(webpx::get_exif(&large).unwrap().is_some());
            }
        }
    }
}
