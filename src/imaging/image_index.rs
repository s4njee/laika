//! Local MobileNet image features and appearance measurements for Find Similar.

use std::{io::Cursor, path::Path, sync::Arc};

use image::{RgbImage, imageops::FilterType};
use tract_onnx::prelude::*;

use super::{SourceImage, models::Model};

const EDGE: usize = 224;
pub(crate) const IMAGE_DIMENSIONS: usize = 1280;

pub(crate) struct ImageEncoder(Arc<TypedRunnableModel>);

pub(crate) struct ImageDescriptor {
    pub vector: [u8; IMAGE_DIMENSIONS],
    pub norm: f32,
    pub horizontal: u64,
    pub vertical: u64,
    pub colour: [u8; 48],
    pub aspect: f32,
    pub detail: f32,
}

impl ImageEncoder {
    pub(crate) fn load(folder: &Path) -> Result<Self, String> {
        let bytes = Model::MobileNet.read(folder)?;
        let prepare = || {
            onnx()
                .model_for_read(&mut Cursor::new(bytes))?
                .with_input_fact(
                    0,
                    InferenceFact::dt_shape(f32::datum_type(), tvec!(1, 3, EDGE, EDGE)),
                )?
                // Use the pooled features before the trained classifier.
                .with_outputs_by_name(["mobilenetv20_features_pool0_fwd"])?
                .into_optimized()?
                .into_runnable_with_options(&Default::default())
        };
        prepare()
            .map(Self)
            .map_err(|error: tract_onnx::prelude::TractError| {
                format!("Couldn’t load the similarity model: {error:#}")
            })
    }

    pub(crate) fn encode(&self, source: SourceImage) -> Result<ImageDescriptor, String> {
        let aspect = source.width as f32 / source.height.max(1) as f32;
        let rgb = RgbImage::from_raw(source.width, source.height, source.rgb)
            .filter(|image| image.width() > 0 && image.height() > 0)
            .ok_or("Invalid image data")?;
        let square = image::imageops::resize(&rgb, EDGE as u32, EDGE as u32, FilterType::Triangle);
        let mean = [0.485, 0.456, 0.406];
        let std = [0.229, 0.224, 0.225];
        let input: Vec<f32> = (0..3)
            .flat_map(|c| {
                square
                    .pixels()
                    .map(move |pixel| (pixel[c] as f32 / 255.0 - mean[c]) / std[c])
            })
            .collect();
        let tensor = Tensor::from_shape(&[1, 3, EDGE, EDGE], &input).map_err(|e| e.to_string())?;
        let output = self
            .0
            .run(tvec!(tensor.into()))
            .map_err(|e| e.to_string())?;
        let output = output[0].try_as_plain_ram().map_err(|e| e.to_string())?;
        let features: &[f32; IMAGE_DIMENSIONS] = output
            .as_slice::<f32>()
            .map_err(|e| e.to_string())?
            .try_into()
            .map_err(|_| "Unexpected similarity feature dimensions")?;
        let maximum = features.iter().copied().fold(0.0f32, f32::max);
        if !maximum.is_finite()
            || maximum <= f32::EPSILON
            || features.iter().any(|v| !v.is_finite())
        {
            return Err("Invalid similarity features".into());
        }
        let vector =
            features.map(|value| (value * (255.0 / maximum)).round().clamp(0.0, 255.0) as u8);
        let norm = vector.iter().map(|&v| i32::from(v).pow(2)).sum::<i32>() as f32;
        let horizontal = difference_hash(&rgb, false);
        let vertical = difference_hash(&rgb, true);
        let colour = image::imageops::resize(&rgb, 4, 4, FilterType::Triangle)
            .into_raw()
            .try_into()
            .unwrap();
        let detail = edge_detail(&rgb);
        Ok(ImageDescriptor {
            vector,
            norm: norm.sqrt(),
            horizontal,
            vertical,
            colour,
            aspect,
            detail,
        })
    }
}

fn luma(pixel: &image::Rgb<u8>) -> i32 {
    (54 * i32::from(pixel[0]) + 183 * i32::from(pixel[1]) + 19 * i32::from(pixel[2])) / 256
}

fn difference_hash(rgb: &RgbImage, vertical: bool) -> u64 {
    let (width, height) = if vertical { (8, 9) } else { (9, 8) };
    let tiny = image::imageops::resize(rgb, width, height, FilterType::Triangle);
    let mut bits = 0;
    for row in 0..8 {
        for col in 0..8 {
            let (x, y) = if vertical {
                (col, row + 1)
            } else {
                (col + 1, row)
            };
            let rising = luma(tiny.get_pixel(col, row)) < luma(tiny.get_pixel(x, y));
            bits |= u64::from(rising) << (row * 8 + col);
        }
    }
    bits
}

fn edge_detail(rgb: &RgbImage) -> f32 {
    let image = image::imageops::resize(rgb, 128, 128, FilterType::Triangle);
    let mut energy = 0.0;
    for y in 1..127 {
        for x in 1..127 {
            let centre = 4 * luma(image.get_pixel(x, y));
            let neighbours = luma(image.get_pixel(x - 1, y))
                + luma(image.get_pixel(x + 1, y))
                + luma(image.get_pixel(x, y - 1))
                + luma(image.get_pixel(x, y + 1));
            energy += (centre - neighbours).pow(2) as f32;
        }
    }
    energy / (126.0 * 126.0)
}
