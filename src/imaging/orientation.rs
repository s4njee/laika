//! Quarter turns and reflections relative to the camera-oriented source.

use super::geometry::Crop;

/// The eight possible orientations of a rectangular image. The codes identify Laika's
/// develop edit; the source file's EXIF orientation is applied separately by its decoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Orientation {
    #[default]
    Normal = 1,
    FlipHorizontal = 2,
    HalfTurn = 3,
    FlipVertical = 4,
    Transpose = 5,
    Clockwise = 6,
    Transverse = 7,
    Counterclockwise = 8,
}

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

impl Orientation {
    const ALL: [Self; 8] = [
        Self::Normal,
        Self::FlipHorizontal,
        Self::HalfTurn,
        Self::FlipVertical,
        Self::Transpose,
        Self::Clockwise,
        Self::Transverse,
        Self::Counterclockwise,
    ];

    pub fn from_code(code: u64) -> Self {
        Self::ALL
            .iter()
            .copied()
            .find(|part| *part as u64 == code)
            .unwrap_or_default()
    }

    /// The matrix acting on coordinates measured from the centre, with y pointing down.
    fn matrix(self) -> [[i8; 2]; 2] {
        match self {
            Self::Normal => [[1, 0], [0, 1]],
            Self::FlipHorizontal => [[-1, 0], [0, 1]],
            Self::HalfTurn => [[-1, 0], [0, -1]],
            Self::FlipVertical => [[1, 0], [0, -1]],
            Self::Transpose => [[0, 1], [1, 0]],
            Self::Clockwise => [[0, -1], [1, 0]],
            Self::Transverse => [[0, -1], [-1, 0]],
            Self::Counterclockwise => [[0, 1], [-1, 0]],
        }
    }

    pub(crate) fn axes(self) -> [f32; 4] {
        let [[a, b], [c, d]] = self.matrix();
        [a as f32, b as f32, c as f32, d as f32]
    }

    pub fn swaps_axes(self) -> bool {
        (self as u8) >= Self::Transpose as u8
    }

    pub fn size<T>(self, w: T, h: T) -> (T, T) {
        if self.swaps_axes() { (h, w) } else { (w, h) }
    }

    pub fn inverse(self) -> Self {
        match self {
            Self::Clockwise => Self::Counterclockwise,
            Self::Counterclockwise => Self::Clockwise,
            _ => self,
        }
    }

    /// Apply `next` in the currently displayed orientation.
    pub fn followed_by(self, next: Self) -> Self {
        let [[a, b], [c, d]] = self.matrix();
        let [[e, f], [g, h]] = next.matrix();
        let combined = [
            [e * a + f * c, e * b + f * d],
            [g * a + h * c, g * b + h * d],
        ];
        Self::ALL
            .into_iter()
            .find(|part| part.matrix() == combined)
            .expect("an orthogonal image orientation")
    }

    #[inline]
    pub(crate) fn centered(self, x: f32, y: f32) -> (f32, f32) {
        match self {
            Self::Normal => (x, y),
            Self::FlipHorizontal => (-x, y),
            Self::HalfTurn => (-x, -y),
            Self::FlipVertical => (x, -y),
            Self::Transpose => (y, x),
            Self::Clockwise => (-y, x),
            Self::Transverse => (-y, -x),
            Self::Counterclockwise => (y, -x),
        }
    }

    pub fn crop(self, crop: Crop) -> Crop {
        let Crop {
            left,
            top,
            right,
            bottom,
            angle,
        } = crop;
        // Work directly with the box edges to keep full-frame crops exact.
        let (left, top, right, bottom, angle) = match self {
            Self::Normal => return crop,
            Self::FlipHorizontal => (1.0 - right, top, 1.0 - left, bottom, -angle),
            Self::HalfTurn => (1.0 - right, 1.0 - bottom, 1.0 - left, 1.0 - top, angle),
            Self::FlipVertical => (left, 1.0 - bottom, right, 1.0 - top, -angle),
            Self::Transpose => (top, left, bottom, right, -angle),
            Self::Clockwise => (1.0 - bottom, left, 1.0 - top, right, angle),
            Self::Transverse => (1.0 - bottom, 1.0 - right, 1.0 - top, 1.0 - left, -angle),
            Self::Counterclockwise => (top, 1.0 - right, bottom, 1.0 - left, angle),
        };
        Crop {
            left,
            top,
            right,
            bottom,
            angle,
        }
    }

    /// Map an integer pixel rectangle into the oriented grid without scaling or rounding.
    pub(crate) fn rect(self, full: (u32, u32), rect: (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
        let (fw, fh) = full;
        let (x, y, w, h) = rect;
        match self {
            Self::Normal => (x, y, w, h),
            Self::FlipHorizontal => (fw - x - w, y, w, h),
            Self::HalfTurn => (fw - x - w, fh - y - h, w, h),
            Self::FlipVertical => (x, fh - y - h, w, h),
            Self::Transpose => (y, x, h, w),
            Self::Clockwise => (fh - y - h, x, h, w),
            Self::Transverse => (fh - y - h, fw - x - w, h, w),
            Self::Counterclockwise => (y, fw - x - w, h, w),
        }
    }

    pub(crate) fn develop(self, mut image: super::Developed) -> super::Developed {
        if self == Self::Normal {
            return image;
        }
        let (width, height) = self.size(image.width, image.height);
        let inverse = self.inverse();
        let mut pixels = vec![0; image.bgra.len()];
        super::par_rows(&mut pixels, width as usize * 4, |first, band| {
            for (row, bytes) in band.chunks_exact_mut(width as usize * 4).enumerate() {
                let y = (first + row) as u32;
                for (x, pixel) in bytes.chunks_exact_mut(4).enumerate() {
                    let (sx, sy, _, _) = inverse.rect((width, height), (x as u32, y, 1, 1));
                    let at = (sy as usize * image.width as usize + sx as usize) * 4;
                    pixel.copy_from_slice(&image.bgra[at..at + 4]);
                }
            }
        });
        image.width = width;
        image.height = height;
        image.bgra = pixels;
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::{DEFAULT_WHITE, Prepared, Settings, SourceImage, develop};

    #[test]
    fn turning_the_crop_keeps_its_source_pixels_and_turns_the_finished_photo() {
        use crate::imaging::{Param, geometry::Warp};
        let (w, h) = (64, 48);
        let rgb = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 3) as u8, (y * 5) as u8, (x + 2 * y) as u8]
            })
            .collect();
        let prepared = Prepared::new(std::sync::Arc::new(SourceImage {
            width: w,
            height: h,
            rgb,
            linear: None,
            as_shot: None,
            scale: 1.0,
            shot: None,
            reference: None,
        }));
        let mut original = Settings::default()
            .with(&[(Param::PerspVertical, -8.0), (Param::LensDistortion, 10.0)]);
        original.crop = Crop {
            left: 0.125,
            top: 0.125,
            right: 0.75,
            bottom: 0.875,
            angle: 5.0,
        };
        let original_warp = prepared.warp(&original);
        let pixels = develop(&prepared, &original, DEFAULT_WHITE);
        for orientation in Orientation::ALL {
            let mut settings = original;
            settings.orientation = orientation;
            settings.crop = orientation.crop(original.crop);
            let rendered = develop(&prepared, &settings, DEFAULT_WHITE);
            let expected = orientation.develop(develop(&prepared, &original, DEFAULT_WHITE));
            assert_eq!(
                (rendered.width, rendered.height),
                (expected.width, expected.height)
            );
            for (a, b) in rendered.bgra.iter().zip(expected.bgra) {
                assert!(a.abs_diff(b) <= 1, "{orientation:?}: {a} != {b}");
            }
            let warp = Warp::new(&settings, None, None, w as f32, h as f32);
            let (x, y) = (22.0, 30.0);
            let before = original_warp.to_canvas(x, y, original.crop.angle);
            let after = warp.to_canvas(x, y, settings.crop.angle);
            let source = warp.to_photo_at(after.0, after.1, settings.crop.angle);
            assert!((source.0 - x).abs() < 0.003 && (source.1 - y).abs() < 0.003);
            let oriented =
                orientation.centered(before.0 - w as f32 / 2.0, before.1 - h as f32 / 2.0);
            let (ow, oh) = warp.size();
            assert!((after.0 - ow / 2.0 - oriented.0).abs() < 0.003);
            assert!((after.1 - oh / 2.0 - oriented.1).abs() < 0.003);
        }
        assert_eq!(pixels.width, 40);
    }
}
