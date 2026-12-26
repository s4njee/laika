//! Render and measure exactly the file that the Export dialog would write.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_pre::RenderImage;

use crate::export::{self, After, Existing, ExportSettings, FileType, Item};

const EDGE: u32 = 720;

#[derive(PartialEq)]
pub(super) struct Key {
    pub(super) settings: ExportSettings,
    pub(super) photo: (u64, crate::catalog::PhotoId),
}

impl Key {
    pub(super) fn new(mut settings: ExportSettings, photo: (u64, crate::catalog::PhotoId)) -> Self {
        settings.folder.clear();
        settings.subfolder.clear();
        settings.template.clear();
        settings.custom_text.clear();
        settings.start_number = 1;
        settings.existing = Existing::Unique;
        settings.after = After::Nothing;
        settings.open_app = None;
        Self { settings, photo }
    }
}

pub(super) struct Preview {
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) dimensions: Option<(u32, u32)>,
    pub(super) bytes: u64,
    pub(super) video_frame: bool,
}

pub(super) fn render(item: &Item, settings: &ExportSettings) -> Result<Preview, String> {
    let format = item.file_type(settings);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if format != FileType::Original && let Some((info, edit)) = item.clip {
        let path = item.original_path().ok_or("The video original is unavailable.")?;
        let frame = crate::video::preview_frame(path, edit.range(info).start, edit.grade)?;
        return Ok(Preview {
            image: display(frame.width, frame.height, &frame.rgb),
            dimensions: None,
            bytes: 0,
            video_frame: true,
        });
    }
    if format == FileType::Original {
        let path = item
            .original_path()
            .ok_or("This photo has no original file.")?;
        let bytes = std::fs::metadata(path)
            .map_err(|error| error.to_string())?
            .len();
        let image = crate::catalog::load_source(&item.origin, Some(EDGE))
            .ok()
            .and_then(|source| display(source.width, source.height, &source.rgb));
        return Ok(Preview {
            image,
            dimensions: None,
            bytes,
            video_frame: false,
        });
    }

    let encoded = export::produce(item, settings, &AtomicBool::new(false))?;
    let decoded = decode_export(&encoded, format);
    let (image, dimensions) = match decoded {
        Some((dimensions, image)) => (Some(image), Some(dimensions)),
        None => (None, None),
    };
    Ok(Preview {
        image,
        dimensions,
        bytes: encoded.len() as u64,
        video_frame: false,
    })
}

fn display(width: u32, height: u32, rgb: &[u8]) -> Option<Arc<RenderImage>> {
    let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
    for rgb in rgb.chunks_exact(3) {
        bgra.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
    }
    crate::imaging::space::display().convert_bgra(&mut bgra, width as usize);
    let pixels = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

type Decoded = ((u32, u32), Arc<RenderImage>);

fn decode_export(bytes: &[u8], format: FileType) -> Option<Decoded> {
    use crate::imaging::decode as source;
    if format == FileType::Jxl {
        let dims = source::size_of(bytes)?;
        let scaled = source::decode_bytes(bytes, Some(EDGE)).ok()?;
        return Some((dims, display(scaled.width, scaled.height, &scaled.rgb)?));
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    if format == FileType::Heic {
        let (scaled, dims) = source::decode_heif(bytes, Some(EDGE)).ok()?;
        return Some((dims, display(scaled.width, scaled.height, &scaled.rgb)?));
    }
    decode(bytes)
}

#[cfg(target_os = "macos")]
fn decode(bytes: &[u8]) -> Option<Decoded> {
    let (dimensions, preview) = crate::imaging::macos::encoded_thumbnail(bytes, EDGE)?;
    Some((
        dimensions,
        display(preview.width, preview.height, &preview.rgb)?,
    ))
}

#[cfg(not(target_os = "macos"))]
fn decode(bytes: &[u8]) -> Option<Decoded> {
    use image::ImageDecoder;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let dimensions = decoder.dimensions();
    let profile = decoder.icc_profile().ok().flatten();
    let image = image::DynamicImage::from_decoder(decoder)
        .ok()?
        .thumbnail(EDGE, EDGE);
    let (width, height) = (image.width(), image.height());
    let rgb = if let Some(reader) = profile
        .as_deref()
        .and_then(crate::imaging::space::Reader::of)
    {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for pixel in image.to_rgb16().pixels() {
            rgb.extend(reader.linear(pixel.0).map(|channel| {
                (crate::imaging::develop::encode_srgb(channel).clamp(0.0, 1.0) * 255.0).round()
                    as u8
            }));
        }
        rgb
    } else {
        image.to_rgb8().into_raw()
    };
    Some((dimensions, display(width, height, &rgb)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Catalog, Origin},
        imaging::{
            annotation::frame::{Colour, Framing, Ratio, Trim},
            output::Resize,
        },
    };

    #[test]
    fn preview_shows_the_chosen_encoding_dimensions_and_byte_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("detail.png");
        image::RgbImage::from_fn(320, 240, |x, y| {
            image::Rgb([
                (x * 17 % 256) as u8,
                (x * y % 256) as u8,
                (y * 45 % 256) as u8,
            ])
        })
        .save(&path)
        .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        let item = Item::of(&photo);
        let mut settings = ExportSettings {
            quality: 18,
            resize: Some(Resize::LongEdge(160)),
            ..Default::default()
        };
        let low = render(&item, &settings).unwrap();
        assert!(low.image.is_some());
        assert_eq!(low.dimensions, Some((160, 120)));
        settings.quality = 95;
        let high = render(&item, &settings).unwrap();
        assert!(high.bytes > low.bytes);
        let output = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
        assert_eq!(high.bytes, output.len() as u64);
        assert_eq!(high.dimensions, low.dimensions);
        assert!(
            Key::new(settings.clone(), (1, photo.id))
                == Key::new(
                    ExportSettings {
                        folder: dir.path().into(),
                        template: "custom".into(),
                        ..settings
                    },
                    (1, photo.id),
                )
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn modern_codec_previews_read_the_encoded_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gradient.png");
        image::RgbImage::from_fn(333, 257, |x, y| {
            image::Rgb([(x * 255 / 332) as u8, (y * 255 / 256) as u8, 44])
        })
        .save(&path)
        .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        let item = Item::of(&photo);
        for file_type in [FileType::Jxl, FileType::Heic] {
            if !file_type.offered() {
                assert_eq!(
                    ExportSettings {
                        file_type,
                        ..Default::default()
                    }
                    .offered()
                    .file_type,
                    FileType::Jpeg
                );
                continue;
            }
            let settings = ExportSettings {
                file_type,
                quality: 75,
                ..Default::default()
            };
            let preview = render(&item, &settings).unwrap();
            assert_eq!(preview.dimensions, Some((333, 257)), "{file_type:?}");
            assert!(preview.image.is_some(), "{file_type:?}");
            assert!(preview.bytes > 0);
            let bytes = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
            if file_type == FileType::Jxl {
                assert_eq!(preview.bytes, bytes.len() as u64);
            }
            let output = dir
                .path()
                .join(format!("export.{}", file_type.extension("gradient.png")));
            if file_type == FileType::Heic {
                assert_eq!(&bytes[4..8], b"ftyp");
            }
            std::fs::write(&output, bytes).unwrap();
            let decoded = crate::imaging::decode::decode_file(&output, None).unwrap();
            assert_eq!((decoded.width, decoded.height), (333, 257));
            assert!(decoded.rgb[(120 * 333 + 280) * 3] > decoded.rgb[(120 * 333 + 30) * 3] + 100);
        }
    }

    #[test]
    fn framed_preview_matches_the_encoded_canvas_and_keeps_the_photo_uncropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gradient.png");
        image::RgbImage::from_fn(180, 90, |x, _| image::Rgb([x as u8, 85, 125]))
            .save(&path)
            .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path };
        photo.settings = Default::default();
        let item = Item::of(&photo);
        let mut settings = ExportSettings {
            file_type: FileType::Png,
            resize: Some(Resize::Dimensions(90, 160)),
            framing: Framing {
                ratio: Ratio::Story,
                padding_colour: Colour([17, 32, 45]),
                border: Trim {
                    width: 2,
                    colour: Colour([55, 70, 85]),
                },
                mat: Trim {
                    width: 3,
                    colour: Colour([235, 221, 208]),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let bytes = export::produce(&item, &settings, &cancel).unwrap();
        let finished = render(&item, &settings).unwrap();
        assert_eq!(finished.dimensions, Some((90, 160)));
        assert_eq!(finished.bytes, bytes.len() as u64);
        let pixels = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(pixels.get_pixel(45, 40).0, [17, 32, 45]);
        assert_eq!(pixels.get_pixel(45, 55).0, [55, 70, 85]);
        assert_eq!(pixels.get_pixel(45, 57).0, [235, 221, 208]);
        let plain = ExportSettings {
            resize: Some(Resize::LongEdge(80)),
            framing: Framing::default(),
            ..settings.clone()
        };
        let plain = image::load_from_memory(&export::produce(&item, &plain, &cancel).unwrap())
            .unwrap()
            .into_rgb8();
        for (x, y) in [(0, 0), (79, 0), (0, 39), (79, 39)] {
            assert_eq!(pixels.get_pixel(x + 5, y + 60), plain.get_pixel(x, y));
        }

        let prior = Key::new(settings.clone(), (1, photo.id));
        settings.framing.blur = true;
        assert!(prior != Key::new(settings.clone(), (1, photo.id)));
        let blurred = export::produce(&item, &settings, &cancel).unwrap();
        let pixels = image::load_from_memory(&blurred).unwrap().into_rgb8();
        assert_ne!(pixels.get_pixel(45, 40).0, [17, 32, 45]);
        assert!(pixels.get_pixel(10, 40)[0] < pixels.get_pixel(79, 40)[0]);
        assert_eq!(pixels.get_pixel(45, 56).0, [55, 70, 85]);
    }
}
