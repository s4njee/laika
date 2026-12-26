//! Native-resolution RAW tiles, in upright coordinates, with room for demosaicing at the edges.

use super::{FlashRaw, Orientation, RawPixelData, SourceImage, as_shot_of, linear_options, open, upright, upright_size};
use flashraw::{DecodeOptions, OutputFormat, RandomAccess, Rect};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub(in crate::imaging) struct Decoder {
    raw: FlashRaw<'static>,
    whole: AtomicBool,
}

impl Decoder {
    pub(in crate::imaging) fn open(path: &Path) -> Result<Self, String> {
        let raw = open(path)?;
        let info = raw.frame_info();
        let crop = info.crop;
        let native_window = matches!(
            raw.capabilities().random_access,
            RandomAccess::Rows | RandomAccess::Strips { .. } | RandomAccess::Tiles { .. } | RandomAccess::Blocks
        ) && !crop.is_empty()
            && Rect::full(info.width, info.height).contains_rect(&crop);
        let size = if info.orientation.swaps_dimensions() {
            (crop.height, crop.width)
        } else {
            (crop.width, crop.height)
        };
        let whole = !native_window || size != upright_size(&raw);
        Ok(Self {
            raw,
            whole: AtomicBool::new(whole),
        })
    }

    pub(in crate::imaging) fn size(&self) -> Option<(u32, u32)> {
        (!self.whole.load(Ordering::Relaxed)).then(|| upright_size(&self.raw))
    }

    pub(in crate::imaging) fn render(&self, x: i64, y: i64, width: u32, height: u32) -> Option<SourceImage> {
        let size = self.size()?;
        if let Some(source) = self.read(x, y, width, height, size) {
            return Some(source);
        }
        // Use the shared whole-frame cache after discovering a tile that needs global context
        // or a file whose codec cannot supply this window.
        self.whole.store(true, Ordering::Relaxed);
        None
    }

    fn read(&self, x: i64, y: i64, width: u32, height: u32, (iw, ih): (u32, u32)) -> Option<SourceImage> {
        let info = self.raw.frame_info();
        let orientation = info.orientation;
        let as_shot = as_shot_of(info).unwrap_or(super::super::color::DEFAULT_WHITE);
        let mut light = vec![0.0; width as usize * height as usize * 3];
        let clamp = |coordinate: i64, end| coordinate.clamp(0, i64::from(end)) as u32;
        let visible = Rect::from_ltrb(
            clamp(x, iw),
            clamp(y, ih),
            clamp(x.saturating_add(i64::from(width)), iw),
            clamp(y.saturating_add(i64::from(height)), ih),
        )?;
        if visible.is_empty() {
            return Some(SourceImage::from_linear(width, height, light, as_shot));
        }
        let sensor = sensor_rect(visible, info.crop, orientation);
        // Include the CFA neighbourhood, even when the camera's crop starts inside the sensor.
        const BORDER: u32 = 48;
        let window = Rect::from_ltrb(
            sensor.x.saturating_sub(BORDER),
            sensor.y.saturating_sub(BORDER),
            sensor.right().saturating_add(BORDER).min(info.width),
            sensor.bottom().saturating_add(BORDER).min(info.height),
        )?;
        // FlashRaw estimates clipped-channel reconstruction from the available frame. Near
        // saturation, use the whole image so zoom levels and adjoining tiles agree.
        let mut probe = DecodeOptions::new(OutputFormat::NormalizedF32);
        probe.threads = Some(1);
        let preview = self.raw.decode_region(window, probe).ok()?;
        let RawPixelData::F32(values) = preview.data else { return None };
        if values.iter().any(|&value| value >= 0.90) {
            return None;
        }
        drop(values);

        let mut options = linear_options(&self.raw);
        options.crop = false;
        options.threads = Some(1);
        let frame = self.raw.decode_region(window, options).ok()?;
        if (frame.width, frame.height, frame.orientation) != (window.width, window.height, orientation) {
            return None;
        }
        let RawPixelData::F32(pixels) = frame.data else { return None };
        let stride = window.width as usize * 3;
        if pixels.len() != stride * window.height as usize {
            return None;
        }
        let dx = (sensor.x - window.x) as usize * 3;
        let dy = (sensor.y - window.y) as usize;
        let mut oriented = Vec::with_capacity(sensor.area() as usize * 3);
        for row in pixels.chunks_exact(stride).skip(dy).take(sensor.height as usize) {
            oriented.extend(
                row[dx..dx + sensor.width as usize * 3]
                    .iter()
                    .map(|&v| if v.is_finite() { v } else { 0.0 }),
            );
        }
        let image = image::Rgb32FImage::from_raw(sensor.width, sensor.height, oriented)?;
        let mut image = image::DynamicImage::ImageRgb32F(image);
        upright(&mut image, orientation);
        let image = image.into_rgb32f();
        let dx = (i64::from(visible.x) - x) as usize * 3;
        let dy = (i64::from(visible.y) - y) as usize;
        for (row, to) in image
            .as_raw()
            .chunks_exact(visible.width as usize * 3)
            .zip(light.chunks_exact_mut(width as usize * 3).skip(dy))
        {
            to[dx..dx + row.len()].copy_from_slice(row);
        }
        Some(SourceImage::from_linear(width, height, light, as_shot))
    }
}

/// Translate the rectangle's exclusive edges from the upright crop to the sensor buffer.
fn sensor_rect(rect: Rect, crop: Rect, orientation: Orientation) -> Rect {
    let (w, h) = (crop.width, crop.height);
    let edge = |x, y| match orientation {
        Orientation::Normal => (x, y),
        Orientation::FlipH => (w - x, y),
        Orientation::Rotate180 => (w - x, h - y),
        Orientation::FlipV => (x, h - y),
        Orientation::Transpose => (y, x),
        Orientation::Rotate90 => (y, h - x),
        Orientation::Transverse => (w - y, h - x),
        Orientation::Rotate270 => (w - y, x),
    };
    let (a, b) = edge(rect.x, rect.y);
    let (c, d) = edge(rect.right(), rect.bottom());
    Rect::new(crop.x + a.min(c), crop.y + b.min(d), a.abs_diff(c), b.abs_diff(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_rectangles_map_to_the_same_sensor_pixels() {
        let full = image::Rgb32FImage::from_fn(8, 6, |x, y| image::Rgb([x as f32, y as f32, 0.0]));
        let rect = Rect::new(1, 2, 3, 2);
        let origin = (16, 12);
        for exif in 1..=8 {
            let orientation = Orientation::from_exif(exif);
            let mut expected = image::DynamicImage::ImageRgb32F(full.clone());
            upright(&mut expected, orientation);
            let expected = expected.crop_imm(rect.x, rect.y, rect.width, rect.height).into_rgb32f();
            let sensor = sensor_rect(rect, Rect::new(origin.0, origin.1, 8, 6), orientation);
            let target = image::imageops::crop_imm(&full, sensor.x - origin.0, sensor.y - origin.1, sensor.width, sensor.height).to_image();
            let mut target = image::DynamicImage::ImageRgb32F(target);
            upright(&mut target, orientation);
            assert_eq!(target.into_rgb32f(), expected, "EXIF orientation {exif}");
        }
    }
}
