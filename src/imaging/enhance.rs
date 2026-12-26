//! Local photo enhancement. Models consume sRGB and the TIFF stores linear light.

use std::{
    io::{Seek, Write},
    path::Path,
};

use image::{ExtendedColorType, ImageEncoder, codecs::tiff::TiffEncoder};
use tract::prelude::*;

use super::{models::Model, output::Rgb16, space};
use crate::export::Progress;

const TILE: usize = 224;
const HALO: usize = 8;
const STEP: usize = TILE - 2 * HALO;
const MODEL_SCALE: usize = 3;

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    SuperResolution,
    Denoise,
}

impl Mode {
    pub(crate) fn model(self) -> Model {
        match self {
            Self::SuperResolution => Model::SuperResolution,
            Self::Denoise => Model::Denoise,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SuperResolution => "Super Resolution",
            Self::Denoise => "Denoise",
        }
    }
}

pub(crate) enum Enhancer {
    SuperResolution(SuperResolution),
    Denoise(Runnable),
}

impl Enhancer {
    pub(crate) fn load(mode: Mode, folder: &Path) -> Result<Self, String> {
        match mode {
            Mode::SuperResolution => SuperResolution::load(folder).map(Self::SuperResolution),
            Mode::Denoise => Model::Denoise.load(folder, DENOISE_TILE).map(Self::Denoise),
        }
    }

    pub(crate) fn process(
        &self,
        image: &Rgb16,
        progress: &Progress,
        mut advanced: impl FnMut(usize, usize),
    ) -> Result<Rgb16, String> {
        match self {
            Self::SuperResolution(model) => model.upscale(image, progress, advanced),
            Self::Denoise(model) => denoise(model, image, progress, &mut advanced),
        }
    }
}

pub(crate) struct SuperResolution(Runnable);

impl SuperResolution {
    pub(crate) fn load(folder: &Path) -> Result<Self, String> {
        Model::SuperResolution
            .load_with_channels(folder, TILE, 1)
            .map(Self)
    }

    /// The returned 16-bit samples are linear sRGB. Only the tile's interior is used.
    pub(crate) fn upscale(
        &self,
        image: &Rgb16,
        progress: &Progress,
        mut advanced: impl FnMut(usize, usize),
    ) -> Result<Rgb16, String> {
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return Err("There are no pixels to enhance.".into());
        }
        let out_width = width
            .checked_mul(2)
            .ok_or("Image is too wide for Super Resolution.")?;
        let out_height = height
            .checked_mul(2)
            .ok_or("Image is too tall for Super Resolution.")?;
        let samples = (out_width as usize)
            .checked_mul(out_height as usize)
            .and_then(|pixels| pixels.checked_mul(3))
            .filter(|&samples| samples <= (u32::MAX as usize - 1024 * 1024) / 2)
            .ok_or("The 2× result exceeds the TIFF file size limit.")?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(samples)
            .map_err(|_| "Not enough memory for the 2× result.")?;
        pixels.resize(samples, 0u16);
        let width = width as usize;
        let height = height as usize;
        let total = width.div_ceil(STEP) * height.div_ceil(STEP);
        let source = |x: isize, y: isize| {
            let x = x.clamp(0, width as isize - 1) as u32;
            let y = y.clamp(0, height as isize - 1) as u32;
            image.get_pixel(x, y).0.map(|v| f32::from(v) / 65535.0)
        };
        let mut input = vec![0.0; TILE * TILE];
        let mut done = 0;
        for top in (0..height).step_by(STEP) {
            for left in (0..width).step_by(STEP) {
                if progress.cancelled() {
                    return Err("Super Resolution cancelled.".into());
                }
                for (i, luma) in input.iter_mut().enumerate() {
                    let x = (left + i % TILE) as isize - HALO as isize;
                    let y = (top + i / TILE) as isize - HALO as isize;
                    *luma = luminance(source(x, y));
                }
                let input =
                    Tensor::from_slice(&[1, 1, TILE, TILE], &input).map_err(|e| e.to_string())?;
                let outputs = self.0.run([input]).map_err(|e| e.to_string())?;
                let (shape, tile) = outputs
                    .first()
                    .ok_or("Super Resolution returned no pixels.")?
                    .as_shape_and_slice::<f32>()
                    .map_err(|e| e.to_string())?;
                let edge = TILE * MODEL_SCALE;
                if shape != [1, 1, edge, edge] {
                    return Err("Super Resolution returned an unexpected tile size.".into());
                }
                for y in 0..2 * STEP.min(height - top) {
                    for x in 0..2 * STEP.min(width - left) {
                        let sx = (2 * left + x) as f32 * 0.5 - 0.25;
                        let sy = (2 * top + y) as f32 * 0.5 - 0.25;
                        let rgb = bilinear(sx, sy, source);
                        // Pixel centres are aligned between the model's native 3× grid and
                        // the 2× output. The same grid applies to every tile.
                        let tx = (2 * HALO + x) as f32 * 1.5 + 0.25;
                        let ty = (2 * HALO + y) as f32 * 1.5 + 0.25;
                        let [luma] =
                            bilinear(tx, ty, |x, y| [tile[y as usize * edge + x as usize]]);
                        if !luma.is_finite() {
                            return Err("Super Resolution returned an invalid pixel.".into());
                        }
                        let change = luma - luminance(rgb);
                        let at = ((2 * top + y) * out_width as usize + 2 * left + x) * 3;
                        for (dest, value) in pixels[at..at + 3].iter_mut().zip(rgb) {
                            *dest = (space::decode((value + change).clamp(0.0, 1.0)) * 65535.0)
                                .round() as u16;
                        }
                    }
                }
                done += 1;
                advanced(done, total);
            }
        }
        Rgb16::from_raw(out_width, out_height, pixels)
            .ok_or_else(|| "Invalid 2× dimensions.".into())
    }
}

const DENOISE_TILE: usize = 768;

fn denoise(
    model: &Runnable,
    image: &Rgb16,
    progress: &Progress,
    advanced: &mut impl FnMut(usize, usize),
) -> Result<Rgb16, String> {
    const HALO: usize = 48;
    const OVERLAP: usize = 32;
    const CORE: usize = DENOISE_TILE - 2 * HALO;
    const STEP: usize = CORE - OVERLAP;
    const PLANE: usize = DENOISE_TILE * DENOISE_TILE;

    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err("There are no pixels to enhance.".into());
    }
    let (width, height) = (w as usize, h as usize);
    let tiles_x = (width.saturating_sub(CORE)).div_ceil(STEP) + 1;
    let tiles_y = (height.saturating_sub(CORE)).div_ceil(STEP) + 1;
    let mut pixels = vec![0u16; image.as_raw().len()];
    let mut tensor = vec![0.0f32; 3 * PLANE];
    let weight = |at: usize, start: usize, length: usize| {
        if start > 0 && at < OVERLAP {
            (at as f32 + 0.5) / OVERLAP as f32
        } else if start + CORE < length && at >= STEP {
            (CORE as f32 - at as f32 - 0.5) / OVERLAP as f32
        } else {
            1.0
        }
    };
    for row in 0..tiles_y {
        for col in 0..tiles_x {
            if progress.cancelled() {
                return Err("Denoise cancelled.".into());
            }
            let (left, top) = (col * STEP, row * STEP);
            for y in 0..DENOISE_TILE {
                let sy = (top + y).saturating_sub(HALO).min(height - 1) as u32;
                for x in 0..DENOISE_TILE {
                    let sx = (left + x).saturating_sub(HALO).min(width - 1) as u32;
                    let rgb = image.get_pixel(sx, sy).0;
                    for (channel, sample) in rgb.into_iter().enumerate() {
                        tensor[channel * PLANE + y * DENOISE_TILE + x] =
                            f32::from(sample) / 65535.0;
                    }
                }
            }
            let tensor = Tensor::from_slice(&[1, 3, DENOISE_TILE, DENOISE_TILE], &tensor)
                .map_err(|e| e.to_string())?;
            let outputs = model.run([tensor]).map_err(|e| e.to_string())?;
            let (shape, values) = outputs
                .first()
                .ok_or("Denoise returned no pixels.")?
                .as_shape_and_slice::<f32>()
                .map_err(|e| e.to_string())?;
            if shape != [1, 3, DENOISE_TILE, DENOISE_TILE] {
                return Err("Denoise returned an unexpected tile size.".into());
            }
            for y in 0..CORE.min(height - top) {
                let wy = weight(y, top, height);
                for x in 0..CORE.min(width - left) {
                    let w = wy * weight(x, left, width);
                    let src = (y + HALO) * DENOISE_TILE + x + HALO;
                    let dest = ((top + y) * width + left + x) * 3;
                    for channel in 0..3 {
                        let v = values[channel * PLANE + src];
                        if !v.is_finite() {
                            return Err("Denoise returned an invalid pixel.".into());
                        }
                        let linear = space::decode(v.clamp(0.0, 1.0));
                        pixels[dest + channel] = pixels[dest + channel]
                            .saturating_add((linear * w * 65535.0).round() as u16);
                    }
                }
            }
            advanced(row * tiles_x + col + 1, tiles_x * tiles_y);
        }
    }
    Rgb16::from_raw(w, h, pixels).ok_or_else(|| "Invalid denoised dimensions.".into())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    #[ignore = "requires the pinned model in LAIKA_ENHANCE_TEST_MODELS"]
    fn pinned_denoiser_reduces_noise_in_a_flat_patch_at_the_same_size() {
        let folder = std::env::var_os("LAIKA_ENHANCE_TEST_MODELS").unwrap();
        let denoiser = Enhancer::load(Mode::Denoise, Path::new(&folder)).unwrap();
        let noisy = Rgb16::from_fn(96, 78, |x, y| {
            let code = |channel: u32| {
                let noise = ((((x + channel * 7) * 41) ^ ((y + channel * 11) * 161))
                    .wrapping_mul(x * y + 23)
                    % 141) as i32
                    - 70;
                (32_768 + noise * 72) as u16
            };
            image::Rgb([code(0), code(1), code(2)])
        });
        let clean = denoiser
            .process(&noisy, &Progress::default(), |_, _| {})
            .unwrap();
        assert_eq!(clean.dimensions(), noisy.dimensions());
        let expected = space::decode(0.5) * 65535.0;
        let mut input_error = 0.0;
        let mut output_error = 0.0;
        for y in 12..66 {
            for x in 12..84 {
                for c in 0..3 {
                    let before = space::decode(noisy.get_pixel(x, y)[c] as f32 / 65535.0) * 65535.0;
                    input_error += (before - expected).powi(2);
                    output_error += (clean.get_pixel(x, y)[c] as f32 - expected).powi(2);
                }
            }
        }
        assert!(
            output_error < 0.75 * input_error,
            "{output_error} vs {input_error}"
        );
    }

    #[test]
    fn linear_tiff_keeps_16_bit_samples_and_a_linear_profile() {
        let pixels = Rgb16::from_raw(2, 1, vec![1000, 16400, 32000, 50000, 60000, 65000]).unwrap();
        let mut encoded = Cursor::new(Vec::new());
        write_linear_tiff(&pixels, &mut encoded).unwrap();
        let bytes = encoded.into_inner();
        let decoded =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Tiff).unwrap();
        assert_eq!(decoded.as_rgb16().unwrap(), &pixels);
        let icc = crate::imaging::tiff_xmp::icc_profile(&bytes).expect("embedded ICC profile");
        let profile = moxcms::ColorProfile::new_from_slice(&icc).unwrap();
        for trc in [profile.red_trc, profile.green_trc, profile.blue_trc] {
            assert!(
                matches!(trc, Some(moxcms::ToneReprCurve::Parametric(gamma)) if gamma == [1.0])
            );
        }
    }

    #[test]
    #[ignore = "requires the pinned model in LAIKA_ENHANCE_TEST_MODELS"]
    fn pinned_model_enhances_across_an_odd_sized_tile_boundary() {
        let folder = std::env::var_os("LAIKA_ENHANCE_TEST_MODELS").unwrap();
        let model = SuperResolution::load(Path::new(&folder)).unwrap();
        let pixels = Rgb16::from_fn((STEP + 13) as u32, 25, |x, y| {
            let luminance = (25_000 + x * 100 + y * 80) as u16;
            image::Rgb([luminance, luminance + 1300, luminance + 2800])
        });
        let mut progress_events = Vec::new();
        let progress = Progress::default();
        let enhanced = model
            .upscale(&pixels, &progress, |done, total| {
                progress_events.push((done, total));
            })
            .unwrap();
        assert_eq!(progress_events, [(1, 2), (2, 2)]);
        assert_eq!(enhanced.dimensions(), (pixels.width() * 2, 50));
        let seam = (2 * STEP) as u32;
        for column in seam - 2..=seam + 2 {
            let before = enhanced.get_pixel(column - 1, 20).0;
            let after = enhanced.get_pixel(column, 20).0;
            assert!(
                after
                    .into_iter()
                    .zip(before)
                    .all(|(a, b)| a.abs_diff(b) < 1500)
            );
        }
        progress
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            model
                .upscale(&pixels, &progress, |_, _| panic!("cancelled work advanced"))
                .is_err()
        );
    }
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn bilinear<const N: usize>(x: f32, y: f32, pixel: impl Fn(isize, isize) -> [f32; N]) -> [f32; N] {
    let i = x.floor() as isize;
    let j = y.floor() as isize;
    let fx = x - i as f32;
    let fy = y - j as f32;
    let [a, b, c, d] = [
        pixel(i, j),
        pixel(i + 1, j),
        pixel(i, j + 1),
        pixel(i + 1, j + 1),
    ];
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        top + (bottom - top) * fy
    })
}

pub(crate) fn write_linear_tiff(image: &Rgb16, writer: impl Write + Seek) -> Result<(), String> {
    let mut profile = moxcms::ColorProfile::new_srgb();
    let linear = || Some(moxcms::ToneReprCurve::Parametric(vec![1.0]));
    profile.red_trc = linear();
    profile.green_trc = linear();
    profile.blue_trc = linear();
    profile.cicp = None;
    let icc = profile.encode().map_err(|e| e.to_string())?;
    let mut tiff = TiffEncoder::new(writer);
    tiff.set_icc_profile(icc).map_err(|e| e.to_string())?;
    tiff.write_image(
        bytemuck::cast_slice(image.as_raw()),
        image.width(),
        image.height(),
        ExtendedColorType::Rgb16,
    )
    .map_err(|e| e.to_string())
}
