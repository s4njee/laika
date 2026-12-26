//! Detection and aligned face embeddings for the catalog index, independent of editing masks.

use std::{cmp::Ordering, path::Path};

use image::{
    Rgb, RgbImage,
    imageops::{FilterType, interpolate_bilinear},
};
use tract::prelude::*;

use super::{SourceImage, models::Model};

const DETECTION_EDGE: usize = 640;
const FACE_EDGE: usize = 112;
pub(crate) const DIMENSIONS: usize = 128;

pub(crate) struct FoundFace {
    pub bounds: [f32; 4],
    pub embedding: [f32; DIMENSIONS],
    pub thumbnail: Vec<u8>,
}

pub(crate) struct PeopleDetector {
    detect: Runnable,
    embed: Runnable,
}

struct Detection {
    bounds: [f32; 4],
    landmarks: [[f32; 2]; 5],
    confidence: f32,
}

impl PeopleDetector {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        Ok(Self {
            detect: Model::YuNet.load(path, DETECTION_EDGE)?,
            embed: Model::SFace.load(path, FACE_EDGE)?,
        })
    }

    pub(crate) fn faces(&self, source: SourceImage) -> Result<Vec<FoundFace>, String> {
        let picture = RgbImage::from_raw(source.width, source.height, source.rgb)
            .filter(|image| image.width() > 0 && image.height() > 0)
            .ok_or("Invalid image data")?;
        let factor = DETECTION_EDGE as f32 / picture.width().max(picture.height()) as f32;
        let width = (picture.width() as f32 * factor).round().max(1.0) as u32;
        let height = (picture.height() as f32 * factor).round().max(1.0) as u32;
        let scaled = image::imageops::resize(&picture, width, height, FilterType::Triangle);
        let mut square = RgbImage::new(DETECTION_EDGE as u32, DETECTION_EDGE as u32);
        image::imageops::replace(&mut square, &scaled, 0, 0);
        let detector_input = tensor(&square, [2, 1, 0])?;
        let outputs = self
            .detect
            .run([detector_input])
            .map_err(|error| error.to_string())?;
        let faces = detections(&outputs, width as f32, height as f32)?;
        faces
            .into_iter()
            .map(|face| {
                let points = face.landmarks.map(|[x, y]| [x / factor, y / factor]);
                let aligned = align(&picture, points).ok_or("Invalid face landmarks")?;
                let outputs = self
                    .embed
                    .run([tensor(&aligned, [0, 1, 2])?])
                    .map_err(|error| error.to_string())?;
                let mut embedding: [f32; DIMENSIONS] = outputs
                    .first()
                    .ok_or("Missing face embedding")?
                    .as_slice::<f32>()
                    .map_err(|error| error.to_string())?
                    .try_into()
                    .map_err(|_| "Unexpected face embedding dimensions")?;
                let norm = embedding.iter().map(|v| v * v).sum::<f32>().sqrt();
                if !norm.is_finite() || norm <= f32::EPSILON {
                    return Err("Invalid face embedding".into());
                }
                for v in &mut embedding {
                    *v /= norm;
                }
                let crop = image::imageops::resize(&aligned, 80, 80, FilterType::Triangle);
                let mut thumbnail = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut thumbnail, 78)
                    .encode_image(&crop)
                    .map_err(|error| error.to_string())?;
                let [x, y, right, bottom] = face.bounds;
                Ok(FoundFace {
                    bounds: [
                        x / width as f32,
                        y / height as f32,
                        right / width as f32,
                        bottom / height as f32,
                    ],
                    embedding,
                    thumbnail,
                })
            })
            .collect()
    }
}

fn tensor(image: &RgbImage, order: [usize; 3]) -> Result<Tensor, String> {
    let values: Vec<f32> = order
        .into_iter()
        .flat_map(|channel| image.pixels().map(move |px| px[channel] as f32))
        .collect();
    Tensor::from_slice(
        &[1, 3, image.height() as usize, image.width() as usize],
        &values,
    )
    .map_err(|error| error.to_string())
}

fn detections(outputs: &[Tensor], width: f32, height: f32) -> Result<Vec<Detection>, String> {
    let slices: Vec<_> = outputs
        .iter()
        .map(|value| value.as_slice::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    if slices.len() != 12 {
        return Err("Unexpected YuNet output count".into());
    }
    let mut candidates = Vec::new();
    for (i, stride) in [8, 16, 32].into_iter().enumerate() {
        let columns = DETECTION_EDGE / stride;
        let size = columns * columns;
        let [classes, objects, boxes, landmarks] =
            [slices[i], slices[i + 3], slices[i + 6], slices[i + 9]];
        if [classes.len(), objects.len(), boxes.len(), landmarks.len()]
            != [size, size, size * 4, size * 10]
        {
            return Err("Unexpected YuNet output dimensions".into());
        }
        let scale = stride as f32;
        for (index, (&class, &object)) in classes.iter().zip(objects).enumerate() {
            let confidence = (class.clamp(0.0, 1.0) * object.clamp(0.0, 1.0)).sqrt();
            if !(0.82..=1.0).contains(&confidence) {
                continue;
            }
            let (col, row) = ((index % columns) as f32, (index / columns) as f32);
            let offset = &boxes[index * 4..][..4];
            let cx = (col + offset[0]) * scale;
            let cy = (row + offset[1]) * scale;
            let w = offset[2].exp() * scale;
            let h = offset[3].exp() * scale;
            let bounds = [
                (cx - w / 2.0).clamp(0.0, width),
                (cy - h / 2.0).clamp(0.0, height),
                (cx + w / 2.0).clamp(0.0, width),
                (cy + h / 2.0).clamp(0.0, height),
            ];
            if area(bounds) < 100.0 || bounds.iter().any(|v| !v.is_finite()) {
                continue;
            }
            let points = &landmarks[index * 10..][..10];
            let landmarks = std::array::from_fn(|n| {
                [
                    (col + points[2 * n]) * scale,
                    (row + points[2 * n + 1]) * scale,
                ]
            });
            candidates.push(Detection {
                bounds,
                landmarks,
                confidence,
            });
        }
    }
    candidates.sort_unstable_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(Ordering::Equal)
    });
    let mut faces: Vec<Detection> = Vec::new();
    for candidate in candidates {
        if faces
            .iter()
            .all(|kept| overlap(candidate.bounds, kept.bounds) < 0.30)
        {
            faces.push(candidate);
            if faces.len() == 80 {
                break;
            }
        }
    }
    // Stable ordering within a photo makes review and manual naming predictable.
    faces.sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
    Ok(faces)
}

fn area([left, top, right, bottom]: [f32; 4]) -> f32 {
    (right - left).max(0.0) * (bottom - top).max(0.0)
}

fn overlap(a: [f32; 4], b: [f32; 4]) -> f32 {
    let intersection = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    intersection / (area(a) + area(b) - intersection)
}

fn align(image: &RgbImage, points: [[f32; 2]; 5]) -> Option<RgbImage> {
    // SFace's five reference landmarks in its 112×112 input.
    const TARGET: [[f32; 2]; 5] = [
        [38.2946, 51.6963],
        [73.5318, 51.5014],
        [56.0252, 71.7366],
        [41.5493, 92.3655],
        [70.7299, 92.2041],
    ];
    let mean = |points: [[f32; 2]; 5]| {
        std::array::from_fn::<_, 2, _>(|axis| points.iter().map(|p| p[axis]).sum::<f32>() / 5.0)
    };
    let [mx, my] = mean(TARGET);
    let [sx, sy] = mean(points);
    // Least-squares similarity transform from each output pixel to the source image.
    let (mut a, mut b, mut norm) = (0.0, 0.0, 0.0);
    for ([x, y], [u, v]) in TARGET.into_iter().zip(points) {
        let (x, y, u, v) = (x - mx, y - my, u - sx, v - sy);
        a += x * u + y * v;
        b += x * v - y * u;
        norm += x * x + y * y;
    }
    let (a, b) = (a / norm, b / norm);
    if !a.is_finite() || !b.is_finite() || a.hypot(b) < 0.05 {
        return None;
    }
    Some(RgbImage::from_fn(
        FACE_EDGE as u32,
        FACE_EDGE as u32,
        |x, y| {
            let (x, y) = (x as f32 - mx, y as f32 - my);
            interpolate_bilinear(image, a * x - b * y + sx, b * x + a * y + sy)
                .unwrap_or(Rgb([0; 3]))
        },
    ))
}
