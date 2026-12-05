//! Exported files through the `image` crate: the pixels, and the colour space's profile.
//!
//! What ImageIO does besides is still to do here: none of the original's metadata goes into
//! the file, nor the catalog's title, caption, keywords and rating.

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::tiff::TiffEncoder;
use image::{ExtendedColorType, ImageEncoder};

use super::{Encoding, Format};
use crate::imaging::output::Rgb16;
use crate::imaging::space;

pub fn encode(image: &Rgb16, e: &Encoding) -> Result<Vec<u8>, String> {
    let (w, h) = image.dimensions();
    let deep = e.sixteen_bit && e.format.allows_16_bit();
    // 16-bit samples go to the encoders in this machine's byte order.
    let bytes: Vec<u8> = if deep {
        image.as_raw().iter().flat_map(|v| v.to_ne_bytes()).collect()
    } else {
        image.as_raw().iter().map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8).collect()
    };
    let kind = if deep { ExtendedColorType::Rgb16 } else { ExtendedColorType::Rgb8 };
    let mut out = std::io::Cursor::new(Vec::new());
    match e.format {
        Format::Jpeg => {
            let quality = (e.quality.clamp(0.0, 1.0) * 100.0).round().max(1.0) as u8;
            write(JpegEncoder::new_with_quality(&mut out, quality), e, &bytes, (w, h), kind)
        }
        Format::Png => write(PngEncoder::new(&mut out), e, &bytes, (w, h), kind),
        Format::Tiff => write(TiffEncoder::new(&mut out), e, &bytes, (w, h), kind),
    }?;
    Ok(out.into_inner())
}

fn write(mut encoder: impl ImageEncoder, e: &Encoding, bytes: &[u8], (w, h): (u32, u32), kind: ExtendedColorType) -> Result<(), String> {
    // Every file says which colours its numbers are, sRGB ones too.
    if let Some(icc) = space::named_icc(e.space) {
        encoder.set_icc_profile(icc).map_err(|e| e.to_string())?;
    }
    encoder.write_image(bytes, w, h, kind).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use image::{ImageDecoder, Rgb};

    use super::*;
    use crate::imaging::encode::{CatalogFields, MetadataOptions, MetadataScope};
    use crate::imaging::output::ColorSpace;

    fn encoding(format: Format, sixteen_bit: bool, space: ColorSpace) -> Encoding<'static> {
        let metadata = MetadataOptions { scope: MetadataScope::All, strip_location: false, strip_personal: false };
        Encoding { format, quality: 0.9, sixteen_bit, space, source: None, metadata, fields: CatalogFields::default() }
    }

    /// What was written, read back: its pixels, and the profile in it.
    fn read(bytes: &[u8]) -> (image::DynamicImage, Option<Vec<u8>>) {
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().unwrap();
        let mut decoder = reader.into_decoder().unwrap();
        let icc = decoder.icc_profile().unwrap();
        (image::DynamicImage::from_decoder(decoder).unwrap(), icc)
    }

    /// Each format comes back as it went in: PNG and TIFF to the last of their 16 bits or
    /// their 8, JPEG near enough and 8-bit whatever was asked, and each with the profile of
    /// the colour space it was written for.
    #[test]
    fn files_read_back_as_written_with_their_profile() {
        let image = Rgb16::from_fn(96, 64, |x, y| Rgb([(x * 600 + 1000) as u16, (y * 900 + 300) as u16, ((x + y) * 257) as u16]));
        let eight = |v: u16| ((v as u32 * 255 + 32767) / 65535) as u8;
        for (format, space) in [(Format::Png, ColorSpace::Srgb), (Format::Tiff, ColorSpace::AdobeRgb), (Format::Png, ColorSpace::DisplayP3), (Format::Tiff, ColorSpace::ProPhoto)] {
            let profile = space::named_icc(space).expect("a profile for every space");
            let (deep, icc) = read(&encode(&image, &encoding(format, true, space)).unwrap());
            assert_eq!(deep.as_rgb16().expect("16 bits").as_raw(), image.as_raw(), "{format:?}, 16 bits");
            assert_eq!(icc.as_deref(), Some(&profile[..]), "{format:?}, {space:?}");
            let (flat, icc) = read(&encode(&image, &encoding(format, false, space)).unwrap());
            let expected: Vec<u8> = image.as_raw().iter().map(|&v| eight(v)).collect();
            assert_eq!(flat.as_rgb8().expect("8 bits").as_raw(), &expected, "{format:?}, 8 bits");
            assert_eq!(icc.as_deref(), Some(&profile[..]));
        }
        let (jpeg, icc) = read(&encode(&image, &encoding(Format::Jpeg, true, ColorSpace::Srgb)).unwrap());
        let jpeg = jpeg.as_rgb8().expect("a JPEG is 8-bit").clone();
        assert_eq!(jpeg.dimensions(), (96, 64));
        let worst = jpeg.as_raw().iter().zip(image.as_raw()).map(|(a, b)| a.abs_diff(eight(*b))).max().unwrap();
        assert!(worst <= 12, "a JPEG at quality 90 is {worst} levels out");
        assert_eq!(icc, space::named_icc(ColorSpace::Srgb));
    }
}
