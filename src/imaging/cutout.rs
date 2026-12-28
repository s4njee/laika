//! A subject matte follows the same crop and warp as the developed photo.

use image::{ImageBuffer, Luma, Rgb, Rgba, RgbaImage, imageops::FilterType};
use serde_json::{Value, json};

use super::{
    Prepared, Settings,
    detect::Detect,
    develop::Developed,
    masks::{self, Field, Masks, Shape},
    output::{Rgb16, solid_overlay},
    space::Target,
};

type Alpha16 = ImageBuffer<Luma<u16>, Vec<u16>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Background {
    #[default]
    Transparent,
    Solid([u8; 3]),
    Blur,
}

impl Background {
    pub(crate) fn to_json(self) -> Value {
        match self {
            Self::Transparent => Value::Null,
            Self::Solid(colour) => json!({ "solid": colour }),
            Self::Blur => json!("blur"),
        }
    }

    pub(crate) fn from_json(value: &Value) -> Self {
        if value.as_str() == Some("blur") {
            return Self::Blur;
        }
        if let Some(values) = value["solid"].as_array()
            && let [r, g, b] = values.as_slice()
            && let (Some(r), Some(g), Some(b)) = (
                r.as_u64().and_then(|v| u8::try_from(v).ok()),
                g.as_u64().and_then(|v| u8::try_from(v).ok()),
                b.as_u64().and_then(|v| u8::try_from(v).ok()),
            )
        {
            return Self::Solid([r, g, b]);
        }
        Self::Transparent
    }

    fn solid(self) -> [u8; 3] {
        match self {
            Self::Solid(colour) => colour,
            _ => [255; 3],
        }
    }
}

pub(crate) fn is_subject(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Detected {
            what: Detect::CutoutSubject,
            ..
        }
    )
}

pub(crate) fn mask_index(masks: &Masks) -> Option<usize> {
    masks
        .masks
        .iter()
        .position(|mask| mask.components.iter().any(|part| is_subject(&part.shape)))
}

pub(crate) fn active(settings: &Settings) -> bool {
    if settings.masks.is_none() {
        return false;
    }
    let masks = settings.masks.get();
    mask_index(&masks).is_some_and(|index| masks.masks[index].on)
}

pub(crate) struct Matte(Alpha16);

impl Matte {
    pub(crate) fn build(
        settings: &Settings,
        prepared: &Prepared,
        (width, height): (u32, u32),
        stamp: &str,
    ) -> Result<Option<Self>, String> {
        if settings.masks.is_none() {
            return Ok(None);
        }
        let masks = settings.masks.get();
        let Some(mask) = mask_index(&masks)
            .and_then(|index| masks.masks.get(index))
            .filter(|mask| mask.on)
        else {
            return Ok(None);
        };
        let ready = mask
            .components
            .iter()
            .any(|component| match &component.shape {
                Shape::Detected {
                    what: Detect::CutoutSubject,
                    map: Some(id),
                    of,
                } => of == stamp && masks::map(*id).is_some(),
                _ => false,
            });
        if !ready {
            return Err("The cutout has no subject mask for this photo. Wait for the search or use Find Again in Masks.".into());
        }
        let warp = prepared.warp(settings);
        let (source_w, source_h) = warp.source_size();
        let positive = prepared.positive(settings);
        let guide = positive.as_deref().unwrap_or(prepared);
        let field = Field::new(
            &Masks {
                masks: vec![mask.clone()],
            },
            source_w / source_h.max(1.0),
            Some(&guide.source),
        );
        let (canvas_w, canvas_h) = warp.size();
        let (x0, y0) = (settings.crop.left * canvas_w, settings.crop.top * canvas_h);
        let rot = settings.crop.angle.to_radians().sin_cos();
        let mut alpha = Alpha16::new(width, height);
        super::par_lines(alpha.as_mut(), width as usize, |first, rows| {
            for (row, pixels) in rows.chunks_exact_mut(width as usize).enumerate() {
                let y = y0 + (first + row) as f32 + 0.5;
                for (x, pixel) in pixels.iter_mut().enumerate() {
                    let (sx, sy) = warp.to_photo(x0 + x as f32 + 0.5, y, rot);
                    if (0.0..=source_w).contains(&sx) && (0.0..=source_h).contains(&sy) {
                        *pixel = (field.weight(0, sx / source_w, sy / source_h) * 65535.0).round()
                            as u16;
                    }
                }
            }
        });
        Ok(Some(Self(alpha)))
    }

    pub(crate) fn values(&self) -> &[u16] {
        self.0.as_raw()
    }

    /// The frame and its padding are opaque, while the photo keeps its subject matte.
    pub(crate) fn pad(self, (width, height): (u32, u32), (x, y): (u32, u32)) -> Self {
        if self.0.dimensions() == (width, height) {
            return self;
        }
        let mut alpha = Alpha16::from_pixel(width, height, Luma([u16::MAX]));
        image::imageops::replace(&mut alpha, &self.0, i64::from(x), i64::from(y));
        Self(alpha)
    }

    pub(crate) fn resize(self, width: u32, height: u32) -> Self {
        if self.0.dimensions() == (width, height) {
            self
        } else {
            Self(image::imageops::resize(
                &self.0,
                width,
                height,
                FilterType::Lanczos3,
            ))
        }
    }

    /// Filter premultiplied pixels so a smaller transparent export keeps background
    /// colours from bleeding across the new edge.
    pub(crate) fn resize_image(self, image: Rgb16, width: u32, height: u32) -> (Rgb16, Self) {
        if image.dimensions() == (width, height) {
            return (image, self);
        }
        let premultiply = |sample: u16, alpha: u16| mix(sample, 0, alpha);
        let (old_w, old_h) = image.dimensions();
        let rgba = ImageBuffer::from_fn(old_w, old_h, |x, y| {
            let [r, g, b] = image.get_pixel(x, y).0;
            let a = self.0.get_pixel(x, y)[0];
            Rgba([premultiply(r, a), premultiply(g, a), premultiply(b, a), a])
        });
        drop(image);
        drop(self);
        let resized = image::imageops::resize(&rgba, width, height, FilterType::Lanczos3);
        let mut alpha = Alpha16::new(width, height);
        let mut rgb = Rgb16::new(width, height);
        for ((photo, opacity), &[r, g, b, a]) in rgb
            .pixels_mut()
            .zip(alpha.pixels_mut())
            .zip(resized.pixels().map(|p| &p.0))
        {
            let unassociate = |value: u16| {
                if a == 0 {
                    0
                } else {
                    ((u32::from(value) * 65535 + u32::from(a) / 2) / u32::from(a)).min(65535) as u16
                }
            };
            *photo = Rgb([r, g, b].map(unassociate));
            *opacity = Luma([a]);
        }
        (rgb, Self(alpha))
    }

    /// A cutout exported to a format without alpha uses a white background.
    pub(crate) fn flatten(
        &self,
        photo: &mut Rgb16,
        background: Background,
        target: &Target,
        hdr: bool,
    ) {
        let blurred = if background == Background::Blur {
            Some(blur(photo))
        } else {
            None
        };
        let solid = solid_overlay(background.solid(), target, hdr).0;
        for (i, (pixel, &alpha)) in photo.pixels_mut().zip(self.values()).enumerate() {
            if alpha < u16::MAX {
                let replacement = blurred.as_ref().map_or(solid, |blur| {
                    let at = i * 3;
                    [
                        blur.as_raw()[at],
                        blur.as_raw()[at + 1],
                        blur.as_raw()[at + 2],
                    ]
                });
                pixel.0 =
                    std::array::from_fn(|channel| mix(pixel[channel], replacement[channel], alpha));
            }
        }
    }

    pub(crate) fn preview(&self, photo: &mut Developed, background: Background, target: &Target) {
        let (width, height) = (photo.width, photo.height);
        let blurred = if background == Background::Blur {
            RgbaImage::from_raw(width, height, photo.bgra.clone()).map(|image| blur(&image))
        } else {
            None
        };
        let solid = target.from_srgb_codes(background.solid());
        let light = target.from_srgb_codes([225; 3]);
        let dark = target.from_srgb_codes([179; 3]);
        let tile = (width.min(height) / 48).max(6) as usize;
        for (i, (pixel, &alpha)) in photo
            .bgra
            .chunks_exact_mut(4)
            .zip(self.values())
            .enumerate()
        {
            if alpha == u16::MAX {
                continue;
            }
            let replacement = match background {
                Background::Transparent => {
                    let grid = (i % width as usize / tile) + (i / width as usize / tile);
                    if grid % 2 == 0 { light } else { dark }
                }
                Background::Solid(_) => solid,
                Background::Blur => blurred.as_ref().map_or(solid, |blur| {
                    let at = i * 4;
                    [
                        blur.as_raw()[at + 2],
                        blur.as_raw()[at + 1],
                        blur.as_raw()[at],
                    ]
                }),
            };
            for c in 0..3 {
                pixel[c] = mix(u16::from(pixel[c]), u16::from(replacement[2 - c]), alpha) as u8;
            }
        }
    }
}

fn mix(foreground: u16, background: u16, alpha: u16) -> u16 {
    let a = u32::from(alpha);
    ((u32::from(foreground) * a + u32::from(background) * (65535 - a) + 32767) / 65535) as u16
}

fn blur<P>(image: &ImageBuffer<P, Vec<P::Subpixel>>) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: image::Pixel + 'static,
    P::Subpixel: image::Primitive + 'static,
{
    let (w, h) = image.dimensions();
    let small = image::imageops::resize(
        image,
        (w / 24).max(1),
        (h / 24).max(1),
        FilterType::Triangle,
    );
    let blurred = image::imageops::blur(&small, 2.0);
    image::imageops::resize(&blurred, w, h, FilterType::Triangle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, Origin};
    use crate::export::{self, ExportSettings, FileType, Item};
    use crate::imaging::{
        Crop,
        detect::Map,
        masks::{Blend, Component, Dab, Mask, MaskSet, Stroke},
        output::{ColorSpace, Resize},
    };
    use std::sync::{Arc, atomic::AtomicBool};

    fn fixture(dir: &std::path::Path) -> Item {
        let file = dir.join("photo.png");
        image::RgbImage::from_pixel(96, 64, Rgb([24, 40, 72]))
            .save(&file)
            .unwrap();
        let mut photo = Catalog::sample().photos()[0].clone();
        photo.origin = Origin::File { path: file };
        photo.settings = Default::default();
        let id = masks::put_map(Map {
            width: 96,
            height: 64,
            data: (0..96 * 64)
                .map(|index| match index % 96 {
                    0..32 => 0,
                    32..64 => 128,
                    _ => 255,
                })
                .collect(),
        });
        photo.settings.masks = MaskSet::of(Masks {
            masks: vec![Mask {
                preset: None,
                name: "Cutout subject".into(),
                on: true,
                invert: false,
                adjust: Default::default(),
                components: vec![Component {
                    shape: Shape::Detected {
                        what: Detect::CutoutSubject,
                        map: Some(id),
                        of: photo.origin.cache_key(),
                    },
                    blend: Blend::Add,
                    invert: false,
                }],
            }],
        });
        Item::of(&photo)
    }

    #[test]
    fn transparent_cutout_exports_png_and_tiff_at_either_bit_depth() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        let cancel = AtomicBool::new(false);
        for file_type in [FileType::Png, FileType::Tiff] {
            for sixteen_bit in [false, true] {
                let settings = ExportSettings {
                    file_type,
                    sixteen_bit,
                    color_space: ColorSpace::DisplayP3,
                    resize: Some(Resize::LongEdge(48)),
                    ..Default::default()
                };
                let bytes = export::produce(&item, &settings, &cancel).unwrap();
                let decoded = image::load_from_memory(&bytes).unwrap();
                assert!(
                    decoded.color().has_alpha(),
                    "{file_type:?}, deep {sixteen_bit}"
                );
                assert_eq!(
                    decoded.color().bits_per_pixel(),
                    if sixteen_bit { 64 } else { 32 }
                );
                let photo = decoded.into_rgba16();
                assert_eq!(photo.dimensions(), (48, 32));
                assert_eq!(photo.get_pixel(5, 15).0, [0; 4]);
                assert!((i32::from(photo.get_pixel(24, 15)[3]) - 32896).abs() <= 257);
                assert_eq!(photo.get_pixel(42, 15)[3], 65535);
                assert!(photo.get_pixel(42, 15)[0] < 18000);
            }
        }
    }

    #[test]
    fn framed_cutout_keeps_subject_alpha_and_opaque_padding() {
        use crate::imaging::annotation::frame::{Colour, Framing, Ratio, Trim};

        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        let settings = ExportSettings {
            file_type: FileType::Png,
            resize: Some(Resize::LongEdge(60)),
            framing: Framing {
                ratio: Ratio::Square,
                padding_colour: Colour([20, 130, 180]),
                border: Trim {
                    width: 3,
                    colour: Colour([240, 90, 30]),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let bytes = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
        let photo = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(photo.dimensions(), (60, 60));
        assert_eq!(photo.get_pixel(0, 0).0, [20, 130, 180, 255]);
        assert_eq!(photo.get_pixel(0, 30).0, [240, 90, 30, 255]);
        assert_eq!(photo.get_pixel(5, 30).0, [0; 4]);
        assert!((i16::from(photo.get_pixel(30, 30)[3]) - 128).abs() <= 1);
        assert_eq!(photo.get_pixel(50, 30)[3], 255);

        let mut settings = settings;
        settings.framing.blur = true;
        let bytes = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
        let photo = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(photo.get_pixel(5, 30)[3], 0);
        assert_eq!(photo.get_pixel(2, 0), photo.get_pixel(58, 0));
        assert_eq!(photo.get_pixel(2, 0)[3], 255);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn jpeg_xl_cutout_keeps_sixteen_bit_alpha() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        let settings = ExportSettings {
            file_type: FileType::Jxl,
            lossless: true,
            sixteen_bit: true,
            ..Default::default()
        };
        let bytes = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
        let decoder = jxl_oxide::integration::JxlDecoder::new(bytes.as_slice()).unwrap();
        let pixels = image::DynamicImage::from_decoder(decoder).unwrap();
        assert_eq!(pixels.color(), image::ColorType::Rgba16);
        let rgba = pixels.into_rgba16();
        assert_eq!(rgba.get_pixel(5, 10).0, [0; 4]);
        assert_eq!(rgba.get_pixel(48, 10)[3], 32896);
        assert_eq!(rgba.get_pixel(85, 10)[3], 65535);
    }

    #[test]
    fn brush_refines_cutout_in_source_coordinates_after_crop() {
        let dir = tempfile::tempdir().unwrap();
        let mut item = fixture(dir.path());
        let mut masks = (*item.settings.masks.get()).clone();
        masks.masks[0].components.push(Component {
            shape: Shape::Brush {
                strokes: vec![Arc::new(Stroke {
                    radius: 0.09,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    dabs: vec![Dab {
                        x: 0.8,
                        y: 0.5,
                        like: None,
                    }],
                })],
            },
            blend: Blend::Subtract,
            invert: false,
        });
        item.settings.masks = MaskSet::of(masks);
        item.settings.crop = Crop {
            left: 0.5,
            right: 1.0,
            top: 0.25,
            bottom: 0.75,
            angle: 0.0,
        };
        let settings = ExportSettings {
            file_type: FileType::Png,
            ..Default::default()
        };
        let bytes = export::produce(&item, &settings, &AtomicBool::new(false)).unwrap();
        let photo = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(photo.dimensions(), (48, 32));
        assert_eq!(photo.get_pixel(28, 15)[3], 0);
        assert_eq!(photo.get_pixel(46, 30)[3], 255);
        assert!((i32::from(photo.get_pixel(5, 16)[3]) - 128).abs() <= 1);
    }

    #[test]
    fn cutout_preview_checks_the_source_and_flattens_opaque_backgrounds() {
        let dir = tempfile::tempdir().unwrap();
        let mut item = fixture(dir.path());
        let prepared = Prepared::new(Arc::new(
            crate::catalog::load_source(&item.origin, None).unwrap(),
        ));
        let mut preview = super::super::develop(&prepared, &item.settings, item.white);
        let alpha = Matte::build(
            &item.settings,
            &prepared,
            (96, 64),
            &item.origin.cache_key(),
        )
        .unwrap()
        .unwrap();
        assert!(Matte::build(&item.settings, &prepared, (96, 64), "a different photo").is_err());
        alpha.preview(&mut preview, Background::Transparent, &Target::SRGB);
        assert_eq!(&preview.bgra[..4], &[225, 225, 225, 255]);
        assert_eq!(&preview.bgra[6 * 4..7 * 4], &[179, 179, 179, 255]);

        let cancel = AtomicBool::new(false);
        let jpeg = export::produce(&item, &ExportSettings::default(), &cancel).unwrap();
        let jpeg = image::load_from_memory(&jpeg).unwrap().into_rgb8();
        assert!(jpeg.get_pixel(6, 28)[0] > 240);
        assert!(jpeg.get_pixel(85, 28)[0] < 100);

        item.settings.cutout_background = Background::Solid([210, 32, 130]);
        let png = ExportSettings {
            file_type: FileType::Png,
            ..Default::default()
        };
        let opaque =
            image::load_from_memory(&export::produce(&item, &png, &cancel).unwrap()).unwrap();
        assert!(!opaque.color().has_alpha());
        assert_eq!(opaque.into_rgb8().get_pixel(5, 10).0, [210, 32, 130]);
    }
}
