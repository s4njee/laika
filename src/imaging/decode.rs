//! Decoding image files into develop sources. On macOS this goes through ImageIO, which reads
//! HEIC, the camera RAW formats macOS supports, and applies orientation and colour profiles.
//! On Linux, HEIC uses the system decoder and the `image` crate covers other raster formats.

use std::path::Path;

use super::SourceImage;

/// Below this size a RAW's embedded camera preview is used instead of a full RAW decode: it's far
/// faster and plenty for thumbnails. Nor is any other file read for more than its 8-bit sRGB
/// pixels that small.
const RAW_PREVIEW_EDGE: u32 = 600;

/// A decode's size over the original's (1 when the original's size can't be read).
#[cfg(target_os = "macos")]
fn scale_of(path: &Path, width: u32, height: u32) -> f32 {
    match super::macos::dimensions(path) {
        Some((w, h)) if w > 0 && h > 0 => (width.max(height) as f32 / w.max(h) as f32).min(1.0),
        _ => 1.0,
    }
}

/// Decode `path` with its long edge at most `max_edge` pixels (`None` for full size).
pub fn decode_file(path: &Path, max_edge: Option<u32>) -> Result<SourceImage, String> {
    let metadata = std::fs::metadata(path).map_err(|error| read_error(path, &error))?;
    if !metadata.is_file() {
        return Err(format!("Couldn't read “{}”. Choose a photo file and try again.", photo_name(path)));
    }
    #[cfg(not(target_family = "wasm"))]
    if is_jpeg_xl(path) {
        let data = std::fs::read(path).map_err(|error| read_error(path, &error))?;
        return decode_jpeg_xl(&data, max_edge).map_err(|error| decode_error(path, &error));
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if super::raw::is_raw(path) && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
        && let Some(source) = super::tiff_xmp::read_merged_dng(path, max_edge)
    {
        return source;
    }
    #[cfg(target_os = "macos")]
    {
        if super::raw::is_raw(path) && max_edge.is_none_or(|edge| edge > RAW_PREVIEW_EDGE) {
            let raw = super::raw::decode(path, max_edge).map_err(|error| decode_error(path, &error))?;
            let scale = scale_of(path, raw.width, raw.height);
            let built_in = super::raw::corrects_lens(path);
            let shot = super::macos::shot_info(path).map(|shot| std::sync::Arc::new(super::lens::ShotInfo { built_in, ..shot }));
            // The camera's own rendering, for the camera-matching profile.
            let reference = super::raw::camera_reference(path).map(std::sync::Arc::new);
            return Ok(SourceImage::from_linear(raw.width, raw.height, raw.linear, raw.as_shot)
                .at_scale(scale)
                .with_shot(shot)
                .with_reference(reference));
        }
        // A file that holds more than 8-bit sRGB can (Display P3, Adobe RGB, 16 bits) comes
        // with its pixels as light too. Having them doesn't make it a RAW: no As-shot white.
        let decoded = if max_edge.is_none_or(|edge| edge > RAW_PREVIEW_EDGE) {
            super::macos::decode_wide(path, max_edge)
        } else {
            super::macos::decode(path, max_edge)
        }.map_err(|error| decode_error(path, &error))?;
        let scale = scale_of(path, decoded.width, decoded.height);
        let shot = super::macos::shot_info(path).map(std::sync::Arc::new);
        Ok(SourceImage { width: decoded.width, height: decoded.height, rgb: decoded.rgb, linear: decoded.linear, as_shot: None, scale, shot, reference: None })
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Camera RAW through FlashRaw (`flash_raw.rs`): as on a Mac, a small decode is the
        // camera's embedded JPEG, and anything bigger the RAW itself, as light.
        #[cfg(not(target_family = "wasm"))]
        if super::raw::is_raw(path) {
            return match max_edge {
                Some(edge) if edge <= RAW_PREVIEW_EDGE => super::raw::preview(path, edge).map_err(|error| decode_error(path, &error)),
                _ => {
                    let raw = super::raw::decode(path, max_edge).map_err(|error| decode_error(path, &error))?;
                    let scale = super::raw::dimensions(path).map_or(1.0, |(w, h)| (raw.width.max(raw.height) as f32 / w.max(h).max(1) as f32).min(1.0));
                    let shot = super::raw::shot(path).map(std::sync::Arc::new);
                    let reference = super::raw::camera_reference(path).map(std::sync::Arc::new);
                    Ok(SourceImage::from_linear(raw.width, raw.height, raw.linear, raw.as_shot)
                        .at_scale(scale)
                        .with_shot(shot)
                        .with_reference(reference))
                }
            };
        }
        let bytes = std::fs::read(path).map_err(|error| read_error(path, &error))?;
        #[cfg(target_os = "linux")]
        if is_heif(path) {
            return decode_heif(&bytes, max_edge).map(|(source, _)| source).map_err(|error| match error {
                super::heif::Error::Unavailable => format!("Couldn't decode “{}”. {}", photo_name(path), super::heif::NEEDS_CODEC),
                super::heif::Error::Invalid(reason) => decode_error(path, &reason),
            });
        }
        #[cfg(target_os = "windows")]
        if is_heif(path) {
            return decode_heif(&bytes, max_edge).map(|(source, _)| source)
                .map_err(|error| decode_error(path, &error));
        }
        decode_bytes(&bytes, max_edge).map_err(|error| decode_error(path, &error))
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn is_heif(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("heic") || extension.eq_ignore_ascii_case("heif"))
}

#[cfg(target_os = "linux")]
pub(crate) fn decode_heif(bytes: &[u8], max_edge: Option<u32>) -> Result<(SourceImage, (u32, u32)), super::heif::Error> {
    let (image, profile) = super::heif::decode(bytes)?;
    let size = (image.width(), image.height());
    Ok((source_image(image, profile, bytes, max_edge), size))
}

#[cfg(target_os = "windows")]
pub(crate) fn decode_heif(bytes: &[u8], max_edge: Option<u32>) -> Result<(SourceImage, (u32, u32)), String> {
    let (image, profile) = super::heif_windows::decode(bytes)?;
    let size = (image.width(), image.height());
    Ok((source_image(image, profile, bytes, max_edge), size))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn heif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    #[cfg(target_os = "linux")]
    return super::heif::size(bytes).ok();
    #[cfg(target_os = "windows")]
    super::heif_windows::size(bytes)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn is_jpeg_xl(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jxl"))
}

#[cfg(not(target_family = "wasm"))]
fn jpeg_xl_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\x0a") || bytes.starts_with(b"\0\0\0\x0cJXL \x0d\x0a\x87\x0a")
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn jpeg_xl_dimensions(reader: impl std::io::Read) -> Option<(u32, u32)> {
    use image::ImageDecoder;
    let decoder = jxl_oxide::integration::JxlDecoder::new(reader).ok()?;
    Some(decoder.dimensions())
}

#[cfg(not(target_family = "wasm"))]
fn decode_jpeg_xl(bytes: &[u8], max_edge: Option<u32>) -> Result<SourceImage, String> {
    use image::ImageDecoder;
    let mut decoder = jxl_oxide::integration::JxlDecoder::new(bytes).map_err(|e| e.to_string())?;
    decoder.set_limits(image::Limits::default()).map_err(|e| e.to_string())?;
    let profile = decoder.icc_profile().map_err(|e| e.to_string())?;
    // The decoder applies codestream orientation while rendering.
    let image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    Ok(source_image(image, profile, bytes, max_edge))
}

fn photo_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
}

fn read_error(path: &Path, error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let name = photo_name(path);
    match error.kind() {
        ErrorKind::NotFound => format!("Couldn't find “{name}”. Reconnect its drive or use Locate missing photo in the Library."),
        ErrorKind::PermissionDenied => format!("Couldn't read “{name}” because access was denied. Check the file permissions, then try again."),
        _ => format!("Couldn't read “{name}” ({error}). Check that the file is accessible, then try again."),
    }
}

fn decode_error(path: &Path, error: &str) -> String {
    log::warn!("Couldn't decode {}: {error}", path.display());
    format!("Couldn't decode “{}”. Try another copy of the photo, or convert it to JPEG or TIFF in another app.", photo_name(path))
}

/// Decode a file's bytes with the `image` crate, its long edge at most `max_edge` pixels
/// (`None` for full size), turned the way its EXIF says.
///
/// As with ImageIO's decode, a file that holds more than 8-bit sRGB can (its profile is a
/// wider space's, or its samples are 16 bits) comes with its pixels as light too. A profile
/// that is not a matrix with tone curves is not read: those pixels are taken for sRGB.
// (On a Mac only the tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn decode_bytes(bytes: &[u8], max_edge: Option<u32>) -> Result<SourceImage, String> {
    use image::ImageDecoder;
    #[cfg(not(target_family = "wasm"))]
    if jpeg_xl_signature(bytes) {
        return decode_jpeg_xl(bytes, max_edge);
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let tiff = reader.format() == Some(image::ImageFormat::Tiff);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let profile = decoder.icc_profile().ok().flatten().or_else(|| {
        tiff.then(|| super::tiff_xmp::icc_profile(bytes)).flatten()
    });
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    Ok(source_image(image, profile, bytes, max_edge))
}

fn source_image(image: image::DynamicImage, profile: Option<Vec<u8>>, bytes: &[u8], max_edge: Option<u32>) -> SourceImage {
    let space = profile.and_then(|icc| super::space::Reader::of(&icc));
    let shot = super::exif::read(bytes).and_then(|shot| shot.info()).map(std::sync::Arc::new);
    let max_edge = max_edge.unwrap_or(u32::MAX);
    let deep = !matches!(image.color(), image::ColorType::L8 | image::ColorType::La8 | image::ColorType::Rgb8 | image::ColorType::Rgba8);
    if !deep && space.is_none() {
        return SourceImage::from_dynamic(&image, max_edge).with_shot(shot);
    }
    // Shrunk first, as code values and at the file's own depth, then each pixel to light.
    let (w, h) = (image.width(), image.height());
    let scaled = if w.max(h) > max_edge { image.resize(max_edge, max_edge, image::imageops::FilterType::Triangle) } else { image };
    let pixels = scaled.to_rgb16();
    let linear: Vec<f32> = match &space {
        Some(space) => pixels.pixels().flat_map(|p| space.linear(p.0)).collect(),
        None => {
            let table: Vec<f32> = (0..=u16::MAX).map(|v| super::develop::srgb_to_linear(f32::from(v) / 65535.0)).collect();
            pixels.as_raw().iter().map(|&v| table[usize::from(v)]).collect()
        }
    };
    let scale = pixels.width() as f32 / w.max(1) as f32;
    SourceImage::from_wide(pixels.width(), pixels.height(), linear).at_scale(scale).with_shot(shot)
}

/// Decode a file's bytes, going by its name for the kind of file it is: a camera RAW, where
/// those are read from bytes, or else a picture [`decode_bytes`]
/// reads. With the picture comes the size in pixels it has at full size.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn decode_named(name: &str, bytes: &[u8], max_edge: Option<u32>) -> Result<(SourceImage, (u32, u32)), String> {
    #[cfg(any(target_family = "wasm", all(test, target_os = "linux")))]
    if super::raw::is_raw(Path::new(name)) {
        return super::raw::decode_bytes(name, bytes, max_edge);
    }
    #[cfg(all(test, not(any(target_family = "wasm", target_os = "linux"))))]
    if super::camera_raw::is_raw(name) {
        return super::camera_raw::decode(bytes, max_edge);
    }
    let _ = name;
    let picture = decode_bytes(bytes, max_edge)?;
    let full = size_of(bytes).unwrap_or((picture.width, picture.height));
    Ok((picture, full))
}

/// A picture's size in pixels as it stands once turned the way its EXIF says, read from its
/// bytes without decoding them.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn size_of(bytes: &[u8]) -> Option<(u32, u32)> {
    use image::ImageDecoder;
    use image::metadata::Orientation;
    #[cfg(not(target_family = "wasm"))]
    if jpeg_xl_signature(bytes) {
        return jpeg_xl_dimensions(bytes);
    }
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    let on_its_side = matches!(decoder.orientation().ok()?, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
    Some(if on_its_side { (h, w) } else { (w, h) })
}

#[cfg(test)]
mod plain_tests {
    use super::*;

    #[test]
    fn missing_and_damaged_files_name_the_photo_and_the_next_step() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Photo.jpg");
        let missing = decode_file(&path, None).err().unwrap();
        assert!(missing.contains("Couldn't find “Photo.jpg”") && missing.contains("Locate missing photo"), "{missing}");
        std::fs::write(&path, b"invalid JPEG data").unwrap();
        let damaged = decode_file(&path, None).err().unwrap();
        assert!(damaged.contains("Couldn't decode “Photo.jpg”") && damaged.contains("Try another copy"), "{damaged}");
    }

    /// A PNG comes back pixel for pixel, a larger one shrunk says how much, a JPEG that says
    /// it was shot on its side is stood up, and what is no picture is an error.
    #[test]
    fn bytes_decode_upright_and_to_size() {
        let pixel = |x: u32, y: u32| image::Rgb([x as u8 * 3, y as u8 * 5, 90]);
        let picture = image::RgbImage::from_fn(60, 40, pixel);
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let whole = decode_bytes(png.get_ref(), None).unwrap();
        assert_eq!((whole.width, whole.height, whole.scale), (60, 40, 1.0));
        assert_eq!(whole.rgb, picture.as_raw().as_slice());
        assert!(whole.linear.is_none() && whole.as_shot.is_none());
        let small = decode_bytes(png.get_ref(), Some(30)).unwrap();
        assert_eq!((small.width, small.height, small.scale), (30, 20, 0.5));

        // Orientation 6: the camera was turned, and the picture is to be turned a quarter
        // clockwise to stand up. The tag goes in an EXIF block ahead of the JPEG's own data.
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(64, 32, |x, _| if x < 32 { image::Rgb([230, 30, 30]) } else { image::Rgb([30, 30, 230]) })
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut turned = vec![0xFF, 0xD8, 0xFF, 0xE1];
        turned.extend(((exif.len() + 2) as u16).to_be_bytes());
        turned.extend_from_slice(exif);
        turned.extend_from_slice(&jpeg.get_ref()[2..]);
        let upright = decode_bytes(&turned, None).unwrap();
        assert_eq!((upright.width, upright.height), (32, 64));
        assert_eq!((size_of(&turned), size_of(jpeg.get_ref()), size_of(b"not a picture")), (Some((32, 64)), Some((64, 32)), None));
        // What was the left half (red) is now the top.
        let at = |x: usize, y: usize| &upright.rgb[(y * 32 + x) * 3..(y * 32 + x) * 3 + 3];
        assert!(at(16, 8)[0] > 180 && at(16, 8)[2] < 80, "top is {:?}", at(16, 8));
        assert!(at(16, 56)[2] > 180 && at(16, 56)[0] < 80, "bottom is {:?}", at(16, 56));

        assert!(decode_bytes(b"not a picture", None).is_err());

        // A file in a wider space than sRGB, and one of 16 bits, come with their light: the
        // first with colours sRGB can't hold, the second finer than 8 bits can say.
        use image::ImageEncoder;
        let mut p3 = std::io::Cursor::new(Vec::new());
        let mut encoder = image::codecs::png::PngEncoder::new(&mut p3);
        encoder.set_icc_profile(crate::imaging::space::named_icc(crate::imaging::output::ColorSpace::DisplayP3).unwrap()).unwrap();
        encoder.write_image(&[255, 0, 0, 128, 128, 128], 2, 1, image::ExtendedColorType::Rgb8).unwrap();
        let wide = decode_bytes(p3.get_ref(), None).unwrap();
        let light = wide.linear.as_ref().expect("a Display P3 file's light");
        assert!(light[0] > 1.1 && light[1] < -0.02, "Display P3's red as sRGB light: {:?}", &light[..3]);
        assert!((light[3] - light[4]).abs() < 2e-3 && (light[3] - 0.2158).abs() < 3e-3, "its grey is grey: {:?}", &light[3..]);
        assert_eq!((wide.rgb[0], wide.as_shot), (255, None), "cut off at sRGB's edge for the 8-bit view, and no RAW");
        let mut deep = std::io::Cursor::new(Vec::new());
        image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_fn(64, 1, |x, _| image::Rgb([x as u16 * 10, 30000, 65535])).write_to(&mut deep, image::ImageFormat::Png).unwrap();
        let fine = decode_bytes(deep.get_ref(), None).unwrap();
        let light = fine.linear.as_ref().expect("a 16-bit file's light");
        assert!(light[3] > light[0] && light[6] > light[3], "steps finer than 8 bits are kept: {:?}", &light[..9]);
        assert!((light[2] - 1.0).abs() < 1e-4);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::imaging::macos::tests::{TempDir, tagged_halves};
    use crate::imaging::{Prepared, Settings, develop, proxy};

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];

    /// A Display P3 file comes with its pixels as light, and is no RAW for having them. Small
    /// decodes, which are for thumbnails, don't pay for them.
    #[test]
    fn a_wide_file_has_float_pixels_and_is_no_raw() {
        let dir = TempDir::new("decode-wide");
        let Some(png) = tagged_halves(&dir, "p3.png", "Display P3.icc", RED, GREEN) else {
            println!("note: skipping (sips couldn't tag a PNG as Display P3)");
            return;
        };
        for edge in [None, Some(1800), Some(RAW_PREVIEW_EDGE + 1)] {
            let source = decode_file(&png, edge).unwrap();
            let linear = source.linear.as_ref().unwrap_or_else(|| panic!("float pixels at {edge:?}"));
            assert_eq!(linear.len(), source.rgb.len());
            assert!(linear[0] > 1.2 && linear[1] < -0.03, "Display P3's red: {:?}", &linear[..3]);
            assert_eq!(source.as_shot, None, "not a RAW");
            assert!(source.reference.is_none());
            assert_eq!(&source.rgb[..3], &RED);
        }
        for edge in [Some(RAW_PREVIEW_EDGE), Some(256), Some(32)] {
            let source = decode_file(&png, edge).unwrap();
            assert!(source.linear.is_none() && source.as_shot.is_none(), "8-bit pixels alone at {edge:?}");
        }
        // Plain sRGB is as it was.
        let plain = dir.path("plain-p3.png");
        let source = decode_file(&plain, None).unwrap();
        assert!(source.linear.is_none() && source.as_shot.is_none());
    }

    /// A smart preview of a wide file that is no RAW: it loads, is still no RAW, and develops
    /// to the colour the original develops to.
    #[test]
    fn a_smart_preview_of_a_wide_file_loads_and_is_no_raw() {
        let dir = TempDir::new("proxy-wide");
        let Some(png) = tagged_halves(&dir, "p3.png", "Display P3.icc", RED, [40, 160, 220]) else {
            println!("note: skipping (sips couldn't tag a PNG as Display P3)");
            return;
        };
        let original = decode_file(&png, Some(proxy::EDGE)).unwrap();
        assert!(original.linear.is_some());
        let bytes = proxy::encode(&proxy::fit(original, proxy::EDGE)).unwrap();
        let original = decode_file(&png, Some(proxy::EDGE)).unwrap();
        for edge in [None, Some(1800), Some(48)] {
            let loaded = proxy::decode(&bytes, edge).unwrap();
            assert_eq!(loaded.as_shot, None, "not a RAW at {edge:?}");
            let linear = loaded.linear.as_ref().expect("its light");
            assert!(linear.iter().all(|v| v.is_finite() && *v >= 0.0), "a proxy holds nothing below 0");
            assert_eq!(linear.len(), loaded.rgb.len());
            // The red that is brighter than sRGB's is still that; the 8-bit view is sRGB's red.
            let at = (loaded.height as usize / 2 * loaded.width as usize + loaded.width as usize / 4) * 3;
            assert!(linear[at] > 1.15 && linear[at + 1] < 0.01, "{:?}", &linear[at..at + 3]);
            assert!(loaded.rgb[at] >= 253 && loaded.rgb[at + 1] <= 3 && loaded.rgb[at + 2] <= 3, "{:?}", &loaded.rgb[at..at + 3]);
        }
        // Developed, the proxy is the original to within what a JPEG costs.
        let loaded = proxy::decode(&bytes, None).unwrap();
        assert_eq!((loaded.width, loaded.height), (original.width, original.height));
        let white = crate::imaging::DEFAULT_WHITE;
        let [a, b] = [original, loaded].map(|source| develop(&Prepared::new(std::sync::Arc::new(source)), &Settings::default(), white));
        let w = a.width as usize;
        for (x, y) in [(w / 4, a.height as usize / 2), (w * 3 / 4, a.height as usize / 2)] {
            let (p, q) = (&a.bgra[(y * w + x) * 4..][..3], &b.bgra[(y * w + x) * 4..][..3]);
            assert!((0..3).all(|c| p[c].abs_diff(q[c]) <= 4), "at {x},{y}: the original develops to {p:?}, its proxy to {q:?}");
        }
    }
}
