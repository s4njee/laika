//! Detail (L20): capture sharpening and noise reduction.
//!
//! Both work on a neighbourhood, so they are worked out once per develop as maps over the
//! source, which the pixel pipeline then reads:
//!
//! - **gain**: what to multiply each pixel's brightness by. Luminance noise reduction and
//!   sharpening both end up here.
//! - **chroma**: what to add to each pixel's colour (its red and blue, less its brightness).
//!   Colour noise reduction ends up here.
//! - the sharpening **mask**, which can also be shown on its own.
//!
//! Radii are in pixels of the original. A scaled-down preview applies them scaled down too,
//! and below about a third of a pixel a step is skipped: at Fit there is next to nothing to
//! see, as when a sharpened photo is shrunk, and the full effect shows at 1:1 and in exports.
//!
//! The shapes and strengths are Laika's own, not Lightroom's.

use super::develop::{Param, Settings};

/// Below this blur radius (in this image's pixels) a step does nothing worth its time.
const MIN_SIGMA: f32 = 0.3;

/// What the Detail panel asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailSettings {
    /// Sharpening: 0 to 1.5.
    pub amount: f32,
    /// In pixels of the original, 0.5 to 3.
    pub radius: f32,
    /// The rest are 0 to 1.
    pub detail: f32,
    pub masking: f32,
    pub luminance: f32,
    pub luminance_detail: f32,
    pub luminance_contrast: f32,
    pub color: f32,
    pub color_detail: f32,
    pub color_smoothness: f32,
}

impl DetailSettings {
    /// The panel's settings, or `None` when it would change nothing (no sharpening and no noise
    /// reduction, or the panel switched off).
    pub fn of(settings: &Settings) -> Option<Self> {
        let get = |p: Param| settings.get(p) / 100.0;
        let d = DetailSettings {
            amount: get(Param::SharpenAmount),
            radius: settings.get(Param::SharpenRadius),
            detail: get(Param::SharpenDetail),
            masking: get(Param::SharpenMasking),
            luminance: get(Param::NoiseLuminance),
            luminance_detail: get(Param::NoiseLuminanceDetail),
            luminance_contrast: get(Param::NoiseLuminanceContrast),
            color: get(Param::NoiseColor),
            color_detail: get(Param::NoiseColorDetail),
            color_smoothness: get(Param::NoiseColorSmoothness),
        };
        (settings.detail_on && (d.amount > 0.0 || d.luminance > 0.0 || d.color > 0.0)).then_some(d)
    }
}

/// The maps for one image. A map that would change nothing is left out.
#[derive(Default)]
pub struct DetailMaps {
    pub gain: Option<Vec<f32>>,
    pub chroma: Option<Vec<[f32; 2]>>,
}

#[cfg(test)]
fn luma_of(p: &[u8]) -> f32 {
    super::luma([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0])
}

/// Fill `out` row by row on all cores: `f` gets a row's index and its slice.
fn par_rows_f32(out: &mut [f32], width: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
    let rows = out.len() / width.max(1);
    let threads = super::cores().min(rows.max(1));
    let band = rows.div_ceil(threads).max(1);
    super::scope(|scope| {
        for (i, chunk) in out.chunks_mut(band * width).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (j, row) in chunk.chunks_mut(width).enumerate() {
                    f(i * band + j, row);
                }
            });
        }
    });
}

/// A Gaussian blur of `sigma` pixels. Edges repeat the border pixel.
pub(crate) fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma < 0.05 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let radius = (sigma * 3.0).ceil().max(1.0) as isize;
    let mut kernel: Vec<f32> = (-radius..=radius).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let total: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= total);
    let mut across = vec![0.0f32; src.len()];
    par_rows_f32(&mut across, w, |y, row| {
        let line = &src[y * w..(y + 1) * w];
        for (x, out) in row.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (k, weight) in kernel.iter().enumerate() {
                let at = (x as isize + k as isize - radius).clamp(0, w as isize - 1) as usize;
                sum += weight * line[at];
            }
            *out = sum;
        }
    });
    let mut out = vec![0.0f32; src.len()];
    par_rows_f32(&mut out, w, |y, row| {
        for (k, weight) in kernel.iter().enumerate() {
            let at = (y as isize + k as isize - radius).clamp(0, h as isize - 1) as usize;
            let line = &across[at * w..(at + 1) * w];
            for (out, value) in row.iter_mut().zip(line) {
                *out += weight * value;
            }
        }
    });
    out
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Keep a difference in proportion to how far it stands above `floor`: small ones (noise)
/// mostly go, large ones (edges) mostly stay.
fn keep(difference: f32, floor: f32) -> f32 {
    let (d, f) = (difference * difference, floor * floor);
    if d + f <= 0.0 { 0.0 } else { difference * d / (d + f) }
}

/// The sharpening mask over `luma`: 1 where sharpening applies in full, 0 where Masking holds
/// it back. With no Masking everything is 1; as it rises, only stronger edges are let through,
/// until at 100 areas without an edge (a sky, skin) are left alone entirely.
pub fn sharpen_mask(luma: &[f32], w: usize, h: usize, scale: f32, masking: f32) -> Vec<f32> {
    if masking <= 0.0 || w < 3 || h < 3 {
        return vec![1.0; luma.len()];
    }
    // How steeply brightness changes, measured on a lightly blurred copy so noise doesn't count
    // as an edge, then spread a little so the mask covers the whole of an edge.
    let soft = gaussian(luma, w, h, (1.2 * scale).max(0.8));
    let mut slope = vec![0.0f32; luma.len()];
    par_rows_f32(&mut slope, w, |y, row| {
        let (above, below) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for (x, out) in row.iter_mut().enumerate() {
            let (left, right) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let dx = (soft[y * w + right] - soft[y * w + left]) / 2.0;
            let dy = (soft[below * w + x] - soft[above * w + x]) / 2.0;
            *out = (dx * dx + dy * dy).sqrt();
        }
    });
    let spread = gaussian(&slope, w, h, (1.5 * scale).max(0.8));
    // In terms of the original's pixels, so a preview masks what the full-size photo does.
    let (low, high) = (masking * 0.012, masking * 0.012 + 0.006 + masking * 0.02);
    spread.iter().map(|&s| smooth(low, high, s * scale)).collect()
}

/// The detail maps for an image `w` × `h` whose brightness is `luma` and whose pixels are `rgb`
/// (8-bit sRGB), at `scale` of the original's size.
pub fn maps(luma: &[f32], rgb: &[u8], w: usize, h: usize, scale: f32, d: &DetailSettings) -> DetailMaps {
    let mut out = DetailMaps::default();
    if w < 3 || h < 3 {
        return out;
    }
    let mut cleaned: Option<Vec<f32>> = None;

    // Luminance noise: split brightness into fine detail, medium detail and the rest, and keep
    // only as much of the first two as stands above the noise.
    let fine_sigma = 0.9 * scale * (1.0 + d.luminance);
    if d.luminance > 0.0 && fine_sigma >= MIN_SIGMA {
        let near = gaussian(luma, w, h, fine_sigma);
        let far = gaussian(luma, w, h, fine_sigma * 2.5);
        // More Detail lowers the floor, keeping finer texture (and more of the noise).
        let floor = 0.12 * d.luminance * (1.0 - 0.85 * d.luminance_detail);
        let mut result = vec![0.0f32; luma.len()];
        par_rows_f32(&mut result, w, |y, row| {
            for (x, value) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let (fine, medium) = (luma[i] - near[i], near[i] - far[i]);
                let kept = keep(medium, floor * 0.5);
                // Contrast gives back some of the medium detail that smoothing flattened.
                let medium = kept + d.luminance_contrast * 0.75 * (medium - kept);
                *value = far[i] + medium + keep(fine, floor);
            }
        });
        cleaned = Some(result);
    }

    // Sharpening: add back the difference between the photo and a blurred copy of it.
    let sigma = d.radius * scale;
    let mut sharpened: Option<Vec<f32>> = None;
    if d.amount > 0.0 && sigma >= MIN_SIGMA {
        let base = cleaned.as_deref().unwrap_or(luma);
        let blurred = gaussian(base, w, h, sigma);
        let mask = (d.masking > 0.0).then(|| sharpen_mask(base, w, h, scale, d.masking));
        // Less Detail holds back the smallest differences (noise) and caps the largest (halos).
        let floor = 0.02 * (1.0 - d.detail) * (1.0 - d.detail);
        let cap = 0.06 + 0.3 * d.detail;
        let mut result = vec![0.0f32; luma.len()];
        par_rows_f32(&mut result, w, |y, row| {
            for (x, value) in row.iter_mut().enumerate() {
                let i = y * w + x;
                let masked = mask.as_ref().map_or(1.0, |m| m[i]);
                if masked <= 0.0 {
                    *value = base[i];
                    continue;
                }
                let difference = base[i] - blurred[i];
                let cored = difference * difference.abs() / (difference.abs() + floor).max(1e-6);
                let limited = cap * (cored / cap).tanh();
                *value = base[i] + d.amount * 1.6 * limited * masked;
            }
        });
        sharpened = Some(result);
    }

    if let Some(result) = sharpened.or(cleaned) {
        // As a ratio, so it scales with whatever exposure and tone do to the pixel later.
        let gain = luma.iter().zip(&result).map(|(&before, &after)| {
            if before > 0.004 { (after / before).clamp(0.0, 4.0) } else { 1.0 }
        });
        out.gain = Some(gain.collect());
    }

    // Colour noise: blur the colour (not the brightness), except across real colour edges.
    let chroma_sigma = scale * (1.5 + 3.5 * d.color);
    if d.color > 0.0 && chroma_sigma >= MIN_SIGMA {
        let plane = |channel: usize| -> Vec<f32> {
            rgb.chunks_exact(3).zip(luma).map(|(p, &l)| p[channel] as f32 / 255.0 - l).collect()
        };
        let floor = 0.03 + 0.16 * (1.0 - d.color_detail);
        let denoise = |plane: Vec<f32>| -> Vec<f32> {
            let near = gaussian(&plane, w, h, chroma_sigma);
            // Smoothness reaches further, for the broad blotches a small blur leaves behind.
            let base = if d.color_smoothness > 0.0 {
                let far = gaussian(&plane, w, h, chroma_sigma * 2.5);
                let mix = 0.6 * d.color_smoothness;
                near.iter().zip(&far).map(|(n, f)| n + (f - n) * mix).collect()
            } else {
                near
            };
            plane.iter().zip(&base).map(|(&c, &b)| b + keep(c - b, floor) - c).collect()
        };
        let (red, blue) = (denoise(plane(0)), denoise(plane(2)));
        out.chroma = Some(red.into_iter().zip(blue).map(|(r, b)| [r, b]).collect());
    }
    out
}

/// The maps for `rgb` alone, working out its brightness first.
#[cfg(test)]
pub fn maps_of(rgb: &[u8], w: usize, h: usize, scale: f32, d: &DetailSettings) -> DetailMaps {
    let luma: Vec<f32> = rgb.chunks_exact(3).map(luma_of).collect();
    maps(&luma, rgb, w, h, scale, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::noise;

    const W: usize = 160;
    const H: usize = 96;

    /// A noisy frame: a flat dark left half and a flat light right half, meeting at an edge.
    fn frame(noise_level: f32, colour_noise: f32) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(W * H * 3);
        for y in 0..H {
            for x in 0..W {
                let base = if x < W / 2 { 0.3 } else { 0.7 };
                let grain = (noise::hash(x as u32, y as u32) - 0.5) * 2.0 * noise_level;
                for c in 0..3u32 {
                    let colour = (noise::hash(x as u32 + 977 * (c + 1), y as u32 + 131) - 0.5) * 2.0 * colour_noise;
                    rgb.push(((base + grain + colour).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                }
            }
        }
        rgb
    }

    fn settings(values: &[(Param, f32)]) -> DetailSettings {
        DetailSettings::of(&Settings::default().with(values)).expect("something to do")
    }

    /// How much a map's values vary over the flat left part, away from the edge and the border.
    fn spread(values: impl Fn(usize) -> f32) -> f32 {
        let mut samples = Vec::new();
        for y in 12..H - 12 {
            for x in 12..W / 2 - 16 {
                samples.push(values(y * W + x));
            }
        }
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        (samples.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_blur_keeps_brightness_and_spreads_a_point() {
        let flat = vec![0.4f32; W * H];
        assert!(gaussian(&flat, W, H, 2.3).iter().all(|v| (v - 0.4).abs() < 1e-5));
        let mut point = vec![0.0f32; W * H];
        point[40 * W + 80] = 1.0;
        let blurred = gaussian(&point, W, H, 1.5);
        assert!((blurred.iter().sum::<f32>() - 1.0).abs() < 1e-4, "nothing gained or lost");
        assert!(blurred[40 * W + 80] < 0.2 && blurred[40 * W + 82] > 0.01 && blurred[40 * W + 90] < 1e-6);
        assert!((blurred[40 * W + 82] - blurred[42 * W + 80]).abs() < 1e-6, "the same in every direction");
        assert_eq!(gaussian(&point, W, H, 0.0), point);
    }

    #[test]
    fn nothing_to_do_is_nothing() {
        assert!(DetailSettings::of(&Settings::default()).is_none(), "a new photo isn't sharpened or denoised");
        // Radius, Detail and the rest alone do nothing: there has to be an amount.
        assert!(DetailSettings::of(&Settings::default().with(&[(Param::SharpenRadius, 2.0), (Param::SharpenMasking, 60.0)])).is_none());
        let mut off = Settings::default().with(&[(Param::SharpenAmount, 80.0)]);
        assert!(DetailSettings::of(&off).is_some());
        off.detail_on = false;
        assert!(DetailSettings::of(&off).is_none());
        // A small preview is too coarse for a one-pixel radius: nothing is worked out.
        let rgb = frame(0.02, 0.0);
        let d = settings(&[(Param::SharpenAmount, 80.0), (Param::NoiseLuminance, 50.0), (Param::NoiseColor, 10.0)]);
        let small = maps_of(&rgb, W, H, 0.15, &d);
        assert!(small.gain.is_none() && small.chroma.is_none());
    }

    /// The backlog's check: with Masking at 100, flat areas (a sky) are left exactly as they
    /// were, while the edge is still sharpened. Without Masking the flat areas' noise is
    /// sharpened too.
    #[test]
    fn masking_leaves_flat_areas_untouched_and_keeps_the_edge() {
        let rgb = frame(0.012, 0.0);
        let luma: Vec<f32> = rgb.chunks_exact(3).map(luma_of).collect();
        let open = maps_of(&rgb, W, H, 1.0, &settings(&[(Param::SharpenAmount, 100.0)])).gain.unwrap();
        let masked = maps_of(&rgb, W, H, 1.0, &settings(&[(Param::SharpenAmount, 100.0), (Param::SharpenMasking, 100.0)])).gain.unwrap();
        // Flat sky, well away from the edge: untouched to the last bit with the mask.
        let mut flat = 0;
        for y in 8..H - 8 {
            for x in (8..W / 2 - 14).chain(W / 2 + 14..W - 8) {
                assert_eq!(masked[y * W + x], 1.0, "sharpened at {x}, {y}");
                flat += 1;
            }
        }
        assert!(flat > 8000);
        assert!(spread(|i| open[i]) > 0.01, "without the mask the noise is sharpened");
        // The edge itself is steeper either way: darker on its dark side, lighter on its light.
        for gain in [&open, &masked] {
            let (dark, light) = (gain[48 * W + W / 2 - 1], gain[48 * W + W / 2]);
            assert!(dark < 0.97 && light > 1.02, "{dark} {light}");
        }
        // The mask itself, as the preview shows it: black on the flats, white on the edge.
        let mask = sharpen_mask(&luma, W, H, 1.0, 1.0);
        assert!(mask[48 * W + 20] == 0.0 && mask[48 * W + W - 20] == 0.0 && mask[48 * W + W / 2] > 0.95);
        assert!(sharpen_mask(&luma, W, H, 1.0, 0.0).iter().all(|&m| m == 1.0));
        // Less Masking lets more through.
        let half = sharpen_mask(&luma, W, H, 1.0, 0.3);
        assert!(half.iter().sum::<f32>() > mask.iter().sum::<f32>());
    }

    #[test]
    fn more_amount_and_radius_sharpen_more_and_detail_holds_back_noise() {
        let rgb = frame(0.012, 0.0);
        let edge = |values: &[(Param, f32)]| {
            let gain = maps_of(&rgb, W, H, 1.0, &settings(values)).gain.unwrap();
            gain[48 * W + W / 2] - gain[48 * W + W / 2 - 1]
        };
        assert!(edge(&[(Param::SharpenAmount, 120.0)]) > edge(&[(Param::SharpenAmount, 40.0)]) * 1.5);
        let reach = |radius: f32| {
            let gain = maps_of(&rgb, W, H, 1.0, &settings(&[(Param::SharpenAmount, 100.0), (Param::SharpenRadius, radius)])).gain.unwrap();
            (gain[48 * W + W / 2 + 4] - 1.0).abs()
        };
        assert!(reach(3.0) > reach(0.6) + 0.01, "a larger radius reaches further from the edge");
        let noise = |detail: f32| {
            let gain = maps_of(&rgb, W, H, 1.0, &settings(&[(Param::SharpenAmount, 100.0), (Param::SharpenDetail, detail)])).gain.unwrap();
            spread(|i| gain[i])
        };
        assert!(noise(0.0) < noise(100.0) * 0.6, "low Detail sharpens less of the noise");
    }

    #[test]
    fn luminance_noise_reduction_smooths_flats_and_keeps_the_edge() {
        let rgb = frame(0.03, 0.0);
        let luma: Vec<f32> = rgb.chunks_exact(3).map(luma_of).collect();
        let after = |values: &[(Param, f32)]| -> Vec<f32> {
            let gain = maps_of(&rgb, W, H, 1.0, &settings(values)).gain.unwrap();
            luma.iter().zip(&gain).map(|(l, g)| l * g).collect()
        };
        let before = spread(|i| luma[i]);
        let half = after(&[(Param::NoiseLuminance, 50.0)]);
        let full = after(&[(Param::NoiseLuminance, 100.0)]);
        assert!(spread(|i| half[i]) < before * 0.5, "{} of {before}", spread(|i| half[i]));
        assert!(spread(|i| full[i]) < spread(|i| half[i]));
        // The edge is still an edge: most of the step within a few pixels even at full strength,
        // and nearly all of it at half.
        let step = |image: &[f32]| image[48 * W + W / 2 + 3] - image[48 * W + W / 2 - 4];
        assert!(step(&full) > 0.33 && step(&half) > 0.37, "the edge kept {} and {} of 0.4", step(&full), step(&half));
        // Detail keeps more of the grain; Contrast keeps more of the medium-sized variation.
        let detailed = after(&[(Param::NoiseLuminance, 100.0), (Param::NoiseLuminanceDetail, 100.0)]);
        assert!(spread(|i| detailed[i]) > spread(|i| full[i]) * 1.3);
        let contrasty = after(&[(Param::NoiseLuminance, 100.0), (Param::NoiseLuminanceContrast, 100.0)]);
        assert!(spread(|i| contrasty[i]) > spread(|i| full[i]));
    }

    #[test]
    fn colour_noise_reduction_takes_colour_speckle_and_leaves_brightness() {
        let rgb = frame(0.0, 0.06);
        let luma: Vec<f32> = rgb.chunks_exact(3).map(luma_of).collect();
        let red = |i: usize| rgb[i * 3] as f32 / 255.0 - luma[i];
        let d = settings(&[(Param::NoiseColor, 60.0)]);
        let found = maps_of(&rgb, W, H, 1.0, &d);
        assert!(found.gain.is_none(), "colour noise reduction doesn't touch brightness");
        let chroma = found.chroma.unwrap();
        let before = spread(red);
        let after = spread(|i| red(i) + chroma[i][0]);
        assert!(after < before * 0.4, "{after} of {before}");
        // A real colour edge survives: a red half next to a blue half.
        let mut split = Vec::new();
        for _ in 0..H {
            for x in 0..W {
                split.extend_from_slice(if x < W / 2 { &[200, 60, 60] } else { &[60, 60, 200] });
            }
        }
        let luma: Vec<f32> = split.chunks_exact(3).map(luma_of).collect();
        let chroma = maps(&luma, &split, W, H, 1.0, &d).chroma.unwrap();
        let red = |i: usize| split[i * 3] as f32 / 255.0 - luma[i] + chroma[i][0];
        let step = |reach: usize| red(48 * W + W / 2 - 1 - reach) - red(48 * W + W / 2 + reach);
        assert!(step(2) > 0.3 && step(8) > 0.42, "the colour edge kept {} near and {} further out of 0.47", step(2), step(8));
    }
}
