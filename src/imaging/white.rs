//! Reading white balance from the photo (L23): the eyedropper's sample and Auto.
//!
//! Both work on the photo's own light, as its pixels have it before white balance (a RAW's or
//! a wide file's linear pixels, where a channel may be below 0 or above 1, or 8-bit ones), and ask
//! [`neutralising`] for the Temp and Tint that turn a colour grey. The eyedropper's colour is
//! the average of a few pixels under the pointer; Auto's is its estimate of what a grey
//! surface in the photo looks like.

use super::calibration::Calibration;
use super::color::neutralising;
use super::develop::{Settings, srgb_to_linear};
use super::geometry::{light_at, source_point};
use super::{Prepared, SourceImage, lens::LensGain, luma};

/// A channel this near to full (of the photo's own range) may have been clipped by the camera,
/// and a clipped colour says nothing about the light.
const TOO_BRIGHT: f32 = 0.97;
/// Below this the colour is mostly noise and rounding.
const TOO_DARK: f32 = 0.004;

/// What the eyedropper finds at a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    /// The Temp and Tint that make the sampled colour grey.
    White { temp: f32, tint: f32 },
    /// The sample is clipped, or too dark to tell a colour from.
    TooBright,
    TooDark,
}

/// The average light of the photo's own pixels under a block of `size` × `size` pixels of the
/// developed photo, centred on its pixel `at`. The developed photo is what `settings` make of
/// `prepared` (cropped, straightened and bent), so the block is found on the source through
/// the same geometry. `None` when the centre is off the photo.
pub fn sample(prepared: &Prepared, settings: &Settings, at: (usize, usize), size: usize) -> Option<[f32; 3]> {
    let positive = prepared.positive(settings);
    let source = positive.as_deref().unwrap_or(prepared).source.as_ref();
    sample_source(prepared, source, settings, at, size, None)
}

/// A calibration sample from the scan before inversion, in the same light used by
/// the conversion. The full-image geometry still maps the clicked display pixel.
pub(crate) fn sample_scan(prepared: &Prepared, settings: &Settings, at: (usize, usize), size: usize) -> Option<[f32; 3]> {
    let gain = prepared.capture_gain(settings, (prepared.width(), prepared.height()));
    sample_source(prepared, &prepared.source, settings, at, size, gain.as_ref())
}

fn sample_source(
    prepared: &Prepared, source: &SourceImage, settings: &Settings, at: (usize, usize), size: usize, gain: Option<&LensGain>,
) -> Option<[f32; 3]> {
    let dims = (source.width, source.height);
    let (w, h) = settings.orientation.size(dims.0, dims.1);
    let (ow, oh) = settings.crop.output_size(w, h);
    if at.0 >= ow as usize || at.1 >= oh as usize {
        return None;
    }
    let warp = prepared.warp(settings);
    let reach = (size.max(1) / 2) as i64;
    let (mut sum, mut count) = ([0.0f32; 3], 0u32);
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let (x, y) = (at.0 as i64 + dx, at.1 as i64 + dy);
            if x < 0 || y < 0 || x >= ow as i64 || y >= oh as i64 {
                continue;
            }
            let place = source_point(&settings.crop, &warp, x as f32, y as f32);
            let light = match &source.linear {
                Some(linear) => light_at(linear, dims, place),
                None => light_at(&source.rgb, dims, place).map(|p| p.map(|c| srgb_to_linear(c / 255.0))),
            };
            if let Some(light) = light {
                let gain = gain.map_or(1.0, |lens| lens.at(place.0, place.1));
                for c in 0..3 {
                    sum[c] += light[c] * gain;
                }
                count += 1;
            }
        }
    }
    (count > 0).then(|| sum.map(|c| c / count as f32))
}

/// The white balance that makes a sampled colour grey, on a photo balanced for `white`.
pub fn pick(settings: &Settings, white: (f32, f32), light: [f32; 3]) -> Pick {
    let top = light[0].max(light[1]).max(light[2]);
    if top >= TOO_BRIGHT {
        return Pick::TooBright;
    }
    // A channel at zero is black; one below it is a colour outside sRGB (the photo's light
    // keeps those). Neither is a grey under any light.
    if light[0].min(light[1]).min(light[2]) <= 0.0 || luma(light) < TOO_DARK {
        return Pick::TooDark;
    }
    // Calibration moves the primaries before white balance sees the light.
    let light = Calibration::new(settings).map_or(light, |c| c.moved(light));
    match neutralising(white, light) {
        Some((temp, tint)) => Pick::White { temp, tint },
        None => Pick::TooDark,
    }
}

/// How finely Auto looks at the photo: its long side in blocks.
const AUTO_EDGE: u32 = 128;
/// How far from grey (in log red over green and log blue over green) still counts as near it.
const NEAR: f32 = 0.2;
/// The share of the photo that must be near grey as shot for Auto to stay around there.
const SPARSE: f32 = 0.04;

/// Auto white balance: the Temp and Tint that make the photo's own greys grey, on a photo
/// balanced for `white`. `None` when nothing in the photo can be measured.
///
/// It looks for the photo's greys. Each small block of the photo is a point: how its red and
/// its blue stand to its green. Grey surfaces under one light land on one spot, wherever the
/// light puts it, and coloured things scatter around. Starting from grey as shot, the estimate
/// moves to the middle of the points near it, again and again, looking more narrowly each
/// time: colours far from grey (a blue sky, grass) never count. Only when hardly anything is
/// near grey as shot does it look at the whole photo first. A photo that is one colour all
/// over (a sunset, a forest) is still pulled towards grey: the same mistake a camera's own
/// automatic setting makes.
pub fn auto(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Option<(f32, f32)> {
    let positive = prepared.positive(settings);
    let small = positive.as_deref().unwrap_or(prepared).source.shrunk(AUTO_EDGE);
    let calibration = Calibration::new(settings);
    // Each block: where its colour sits (log red over green, log blue over green), and its weight.
    let mut points: Vec<([f32; 2], f32)> = Vec::with_capacity(small.rgb.len() / 3);
    for i in 0..small.rgb.len() / 3 {
        let light = match &small.linear {
            Some(linear) => [linear[i * 3], linear[i * 3 + 1], linear[i * 3 + 2]],
            None => [0, 1, 2].map(|c| srgb_to_linear(small.rgb[i * 3 + c] as f32 / 255.0)),
        };
        let (top, low) = (light[0].max(light[1]).max(light[2]), light[0].min(light[1]).min(light[2]));
        let brightness = luma(light);
        // A block with a channel at or below zero (black, or a colour outside sRGB) is no grey.
        if top >= TOO_BRIGHT || low <= 0.0 || brightness < TOO_DARK * 4.0 {
            continue;
        }
        let light = calibration.as_ref().map_or(light, |c| c.moved(light));
        if light.iter().any(|&c| c <= 0.0) {
            continue;
        }
        // Brighter blocks are measured better, but a few bright ones mustn't decide alone.
        points.push(([(light[0] / light[1]).ln(), (light[2] / light[1]).ln()], brightness.sqrt()));
    }
    if points.len() < 16 {
        return None;
    }
    // The weighted middle of the points within `width` of `centre`, and how much of the
    // photo's weight that is.
    let all: f32 = points.iter().map(|p| p.1).sum();
    let near = |centre: [f32; 2], width: f32| {
        let (mut sum, mut total) = ([0.0f32; 2], 0.0f32);
        for &(p, weight) in &points {
            let d2 = (p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2);
            let k = weight * (-d2 / (2.0 * width * width)).exp();
            sum[0] += p[0] * k;
            sum[1] += p[1] * k;
            total += k;
        }
        (total > 1e-6).then(|| [sum[0] / total, sum[1] / total]).map(|middle| (middle, total / all))
    };
    let mut centre = [0.0f32; 2];
    // With next to nothing near grey as shot, the cast is a large one: look wide first.
    if near(centre, NEAR).is_none_or(|(_, share)| share < SPARSE) {
        for width in [0.6, 0.45, 0.3] {
            if let Some((middle, _)) = near(centre, width) {
                centre = middle;
            }
        }
    }
    // Then follow the crowd, looking more narrowly as it is found.
    for width in [NEAR, NEAR, NEAR, 0.14, 0.14, 0.1, 0.1, 0.08, 0.08, 0.08] {
        match near(centre, width) {
            Some((middle, _)) => centre = middle,
            None => break,
        }
    }
    // The grey the photo has, as a colour: green 1.
    neutralising(white, [centre[0].exp(), 1.0, centre[1].exp()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::color::{delta_e2000, srgb8_to_lab, white_balance_matrix};
    use crate::imaging::develop::{Param, develop, encode_srgb};
    use crate::imaging::{Crop, SourceImage};
    use std::sync::Arc;

    const W: usize = 240;
    const H: usize = 160;
    /// The grey card: a block in the scene, in output pixels.
    const CARD: (std::ops::Range<usize>, std::ops::Range<usize>) = (150..200, 60..110);

    fn noise(i: usize) -> f32 {
        let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
        x ^= x >> 15;
        x = x.wrapping_mul(0x2c1b_3c6d);
        x ^= x >> 12;
        (x & 0xffff) as f32 / 65535.0 - 0.5
    }

    /// A scene in true colours (linear): coloured and grey patches, a sweep through every hue,
    /// and an 18% grey card with a little noise on it.
    fn scene() -> Vec<f32> {
        let patches: [[f32; 3]; 6] =
            [[0.45, 0.08, 0.06], [0.08, 0.3, 0.1], [0.06, 0.1, 0.4], [0.5, 0.4, 0.05], [0.3, 0.3, 0.3], [0.6, 0.6, 0.6]];
        let mut out = Vec::with_capacity(W * H * 3);
        for y in 0..H {
            for x in 0..W {
                let i = y * W + x;
                let colour = if CARD.0.contains(&x) && CARD.1.contains(&y) {
                    [0.18f32; 3].map(|c| c * (1.0 + 0.06 * noise(i)))
                } else if y < 50 {
                    patches[x * 6 / W]
                } else {
                    // Every hue in turn, darker towards the bottom.
                    let hue = x as f32 / W as f32 * std::f32::consts::TAU;
                    let level = 0.35 - 0.25 * (y - 50) as f32 / (H - 50) as f32;
                    [0.0, 1.0, 2.0].map(|k| level * (1.0 + 0.6 * (hue + k * std::f32::consts::TAU / 3.0).cos()))
                };
                out.extend(colour);
            }
        }
        out
    }

    /// The scene as a camera set to the wrong light records it: every colour moved the way
    /// `temp` and `tint` move it, as a RAW (linear) or an 8-bit photo.
    fn shot(temp: f32, tint: f32, as_shot: (f32, f32), raw: bool) -> Prepared {
        let m = white_balance_matrix(as_shot, temp, tint);
        let linear: Vec<f32> = scene()
            .chunks_exact(3)
            .flat_map(|p| [0, 1, 2].map(|r| (m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2]).max(0.0)))
            .collect();
        let source = if raw {
            SourceImage::from_linear(W as u32, H as u32, linear, as_shot)
        } else {
            let rgb = linear.iter().map(|&v| (encode_srgb(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
            SourceImage { width: W as u32, height: H as u32, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
        };
        Prepared::new(Arc::new(source))
    }

    /// How far the card is from grey in the developed photo: ΔE 2000 between its average
    /// colour and the grey of the same lightness.
    fn card_error(prepared: &Prepared, settings: &Settings, white: (f32, f32), card: (std::ops::Range<usize>, std::ops::Range<usize>)) -> f64 {
        let d = develop(prepared, settings, white);
        let w = d.width as usize;
        let (mut sum, mut count) = ([0.0f64; 3], 0.0);
        for y in card.1.clone() {
            for x in card.0.clone() {
                let p = &d.bgra[(y * w + x) * 4..];
                let lab = srgb8_to_lab([p[2], p[1], p[0]]);
                for c in 0..3 {
                    sum[c] += lab[c];
                }
                count += 1.0;
            }
        }
        let lab = sum.map(|c| c / count);
        delta_e2000(lab, [lab[0], 0.0, 0.0])
    }

    /// The backlog's check: a click on a grey card leaves it grey within ΔE 2, whatever light
    /// the photo was wrongly balanced for, for RAW and for 8-bit photos, with both sample sizes.
    #[test]
    fn a_click_on_a_grey_card_makes_it_grey() {
        for raw in [true, false] {
            // An 8-bit photo is taken as shot in daylight, and from there the Temp slider has
            // less room towards hotter light than a cast of -60 needs.
            let casts = if raw {
                [(45.0, -12.0), (-60.0, 20.0), (25.0, 35.0), (-20.0, -30.0), (80.0, 0.0)]
            } else {
                [(45.0, -12.0), (-30.0, 20.0), (25.0, 35.0), (-20.0, -30.0), (60.0, 0.0)]
            };
            for (temp, tint) in casts {
                let as_shot = if raw { (4300.0, 8.0) } else { crate::imaging::DEFAULT_WHITE };
                let prepared = shot(temp, tint, as_shot, raw);
                let settings = Settings::default();
                let before = card_error(&prepared, &settings, as_shot, CARD);
                assert!(before > 5.0, "the cast shows before the click: {before}");
                for size in [3, 5] {
                    let light = sample(&prepared, &settings, (175, 85), size).unwrap();
                    let Pick::White { temp: t, tint: n } = pick(&settings, as_shot, light) else { panic!("a grey card can be measured") };
                    assert_eq!((t, n), (t.round(), n.round()), "whole slider steps");
                    let fixed = settings.with(&[(Param::Temp, t), (Param::Tint, n)]);
                    let after = card_error(&prepared, &fixed, as_shot, CARD);
                    assert!(after < 2.0, "raw {raw}, cast ({temp}, {tint}), {size}×{size}: ΔE {after} at ({t}, {n})");
                }
            }
        }
    }

    /// The sample is found through the crop, the straighten and a lens correction: a click on
    /// the card where it lands in the developed photo still reads the card.
    #[test]
    fn the_sample_follows_the_geometry() {
        let as_shot = (5200.0, 0.0);
        let prepared = shot(40.0, 15.0, as_shot, true);
        let mut settings = Settings::default().with(&[(Param::LensDistortion, 40.0)]);
        settings.crop = Crop { left: 0.3, top: 0.2, right: 0.95, bottom: 0.85, angle: 3.0 };
        // Find the card in the developed photo: the middle of it, by its pixels in the source.
        let warp = prepared.warp(&settings);
        let (ox, oy) = {
            let (cx, cy) = warp.to_canvas(175.0, 85.0, settings.crop.angle);
            ((cx - settings.crop.left * W as f32) as usize, (cy - settings.crop.top * H as f32) as usize)
        };
        let place = source_point(&settings.crop, &warp, ox as f32, oy as f32);
        assert!((place.0 - 175.0).abs() < 1.5 && (place.1 - 85.0).abs() < 1.5, "{place:?}");
        let light = sample(&prepared, &settings, (ox, oy), 5).unwrap();
        let Pick::White { temp, tint } = pick(&settings, as_shot, light) else { panic!() };
        let fixed = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
        let card = (ox - 8..ox + 8, oy - 8..oy + 8);
        assert!(card_error(&prepared, &fixed, as_shot, card) < 2.0);
        // Off the developed photo there is nothing to sample.
        let (ow, oh) = settings.crop.output_size(W as u32, H as u32);
        assert!(sample(&prepared, &settings, (ow as usize, 0), 5).is_none());
        assert!(sample(&prepared, &settings, (0, oh as usize), 5).is_none());
    }

    /// Calibration moves the primaries before white balance: the pick allows for it.
    #[test]
    fn the_pick_allows_for_calibration() {
        let as_shot = (5000.0, 0.0);
        let prepared = shot(50.0, -10.0, as_shot, true);
        let settings = Settings::default().with(&[(Param::CalRedHue, 70.0), (Param::CalBlueSaturation, -60.0), (Param::CalGreenHue, -40.0)]);
        let light = sample(&prepared, &settings, (175, 85), 5).unwrap();
        let Pick::White { temp, tint } = pick(&settings, as_shot, light) else { panic!() };
        let fixed = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
        assert!(card_error(&prepared, &fixed, as_shot, CARD) < 2.0);
        // Without allowing for it the card would be left coloured.
        let Pick::White { temp, tint } = pick(&Settings::default(), as_shot, light) else { panic!() };
        let naive = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
        assert!(card_error(&prepared, &naive, as_shot, CARD) > 2.0);
    }

    #[test]
    fn clipped_and_black_samples_are_refused() {
        let settings = Settings::default();
        let white = crate::imaging::DEFAULT_WHITE;
        assert_eq!(pick(&settings, white, [0.99, 0.6, 0.4]), Pick::TooBright);
        assert_eq!(pick(&settings, white, [1.4, 1.2, 1.1]), Pick::TooBright);
        assert_eq!(pick(&settings, white, [0.001, 0.001, 0.001]), Pick::TooDark);
        assert_eq!(pick(&settings, white, [0.2, 0.0, 0.1]), Pick::TooDark);
        // A grey is already grey.
        assert_eq!(pick(&settings, white, [0.3, 0.3, 0.3]), Pick::White { temp: 0.0, tint: 0.0 });
    }

    /// A photo with linear light that is no RAW (a wide-gamut or 16-bit file) is read like any
    /// other, where it holds colours outside sRGB too: those have a channel below zero, are no
    /// grey under any light, and are passed over, never turned into a white balance.
    #[test]
    fn a_wide_photo_with_colours_outside_srgb_is_read_like_any_other() {
        let white = crate::imaging::DEFAULT_WHITE;
        let settings = Settings::default();
        let m = white_balance_matrix(white, 30.0, 12.0);
        // The scene with its sweep of hues pushed outside sRGB, under a cast, nothing cut off.
        let linear: Vec<f32> = scene()
            .chunks_exact(3)
            .enumerate()
            .flat_map(|(i, p)| {
                let mean = (p[0] + p[1] + p[2]) / 3.0;
                let p = if i / W >= 50 { [0, 1, 2].map(|c| mean + 2.5 * (p[c] - mean)) } else { [p[0], p[1], p[2]] };
                [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2])
            })
            .collect();
        let outside = linear.chunks_exact(3).filter(|p| p.iter().any(|v| *v < 0.0)).count();
        assert!(outside > W * H / 8, "{outside} pixels outside sRGB");
        let prepared = Prepared::new(Arc::new(SourceImage::from_wide(W as u32, H as u32, linear)));
        assert!(prepared.source.as_shot.is_none());
        // The card is read and made grey, as on any photo.
        let before = card_error(&prepared, &settings, white, CARD);
        let light = sample(&prepared, &settings, (175, 85), 5).unwrap();
        let Pick::White { temp, tint } = pick(&settings, white, light) else { panic!("a grey card can be measured") };
        let after = card_error(&prepared, &settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]), white, CARD);
        assert!(before > 5.0 && after < 2.0, "ΔE {before} to {after} at ({temp}, {tint})");
        // A colour outside sRGB is no grey: refused, whatever its brightness.
        let place = (0..W).find(|&x| sample(&prepared, &settings, (x, 60), 3).is_some_and(|l| l.iter().any(|v| *v < 0.0))).expect("a colour outside sRGB");
        let vivid = sample(&prepared, &settings, (place, 60), 3).unwrap();
        assert_eq!(pick(&settings, white, vivid), Pick::TooDark, "{vivid:?}");
        assert_eq!(pick(&settings, white, [0.5, -0.02, 0.3]), Pick::TooDark);
        // Auto goes by the greys and comes to much the same.
        let (auto_temp, auto_tint) = auto(&prepared, &settings, white).expect("greys to go by");
        assert!(auto_temp.is_finite() && auto_tint.is_finite());
        let auto_after = card_error(&prepared, &settings.with(&[(Param::Temp, auto_temp), (Param::Tint, auto_tint)]), white, CARD);
        assert!(auto_after < 4.0 && auto_after < before / 3.0, "Auto: ΔE {before} to {auto_after} at ({auto_temp}, {auto_tint})");
    }

    /// A light the sliders can't reach is brought as close as they go, not refused.
    #[test]
    fn a_light_out_of_reach_goes_as_far_as_the_sliders() {
        let Pick::White { temp, tint } = pick(&Settings::default(), (5500.0, 0.0), [0.9, 0.3, 0.02]) else { panic!() };
        assert!(temp == -100.0 || tint.abs() == 100.0, "({temp}, {tint})");
        assert!(temp.abs() <= 100.0 && tint.abs() <= 100.0);
    }

    /// Auto finds the cast on a scene with greys in it, and leaves a balanced scene alone.
    #[test]
    fn auto_takes_a_cast_off_and_leaves_a_balanced_photo() {
        for raw in [true, false] {
            let as_shot = if raw { (5200.0, 5.0) } else { crate::imaging::DEFAULT_WHITE };
            let settings = Settings::default();
            let balanced = shot(0.0, 0.0, as_shot, raw);
            let (temp, tint) = auto(&balanced, &settings, as_shot).unwrap();
            assert!(temp.abs() <= 3.0 && tint.abs() <= 3.0, "a balanced photo stays: ({temp}, {tint})");
            for cast in [(40.0, -10.0), (-30.0, 15.0), (15.0, 25.0), (70.0, 10.0)] {
                let prepared = shot(cast.0, cast.1, as_shot, raw);
                let before = card_error(&prepared, &settings, as_shot, CARD);
                let (temp, tint) = auto(&prepared, &settings, as_shot).unwrap();
                let fixed = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
                let after = card_error(&prepared, &fixed, as_shot, CARD);
                assert!(after < 4.0 && after < before / 3.0, "raw {raw}, cast {cast:?}: ΔE {before} to {after} at ({temp}, {tint})");
            }
        }
    }

    /// What Auto makes of real camera files, beside what their cameras chose:
    /// `RAW_SAMPLES=<dir> cargo test auto_on_real_files -- --ignored --nocapture`
    /// (with `WHITE_OUT=<dir>` it also writes each photo as shot and as Auto leaves it).
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn auto_on_real_files() {
        let dir = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| crate::imaging::raw::is_raw(p)).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let source = crate::imaging::decode::decode_file(&path, Some(1200)).unwrap();
            let as_shot = source.as_shot.unwrap_or(crate::imaging::DEFAULT_WHITE);
            let prepared = Prepared::new(Arc::new(source));
            let settings = Settings::default();
            let started = std::time::Instant::now();
            let Some((temp, tint)) = auto(&prepared, &settings, as_shot) else {
                println!("{name:<16} nothing to read");
                continue;
            };
            let took = started.elapsed();
            println!(
                "{name:<16} as shot {:>5.0} K {:+4.0}   auto {:>6} {:>4}   (Temp {temp:+4.0}, Tint {tint:+4.0})   {took:.1?}",
                as_shot.0,
                as_shot.1,
                Param::Temp.format_for(temp, Some(as_shot)),
                Param::Tint.format_for(tint, Some(as_shot)),
            );
            if let Ok(out) = std::env::var("WHITE_OUT") {
                let save = |settings: &Settings, tag: &str| {
                    let d = develop(&prepared, settings, as_shot);
                    let rgb: Vec<u8> = d.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
                    let file = std::path::Path::new(&out).join(format!("{name}-{tag}.jpg"));
                    image::RgbImage::from_raw(d.width, d.height, rgb).unwrap().save(file).unwrap();
                };
                save(&settings, "as-shot");
                save(&settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]), "auto");
            }
        }
    }

    /// The backlog's check on a real photograph of a colour chart: a click on a grey patch.
    /// `CHART=<raw file> CHART_AT=<x>,<y> cargo test a_click_on_a_real_grey_patch -- --ignored --nocapture`
    /// with the patch's place as fractions of the photo's width and height.
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn a_click_on_a_real_grey_patch() {
        let path = std::path::PathBuf::from(std::env::var("CHART").expect("set CHART"));
        let at: Vec<f32> = std::env::var("CHART_AT").expect("set CHART_AT").split(',').map(|v| v.trim().parse().unwrap()).collect();
        let source = crate::imaging::decode::decode_file(&path, Some(1800)).unwrap();
        let as_shot = source.as_shot.unwrap_or(crate::imaging::DEFAULT_WHITE);
        let prepared = Prepared::new(Arc::new(source));
        let settings = Settings::default();
        let (x, y) = ((at[0] * prepared.width() as f32) as usize, (at[1] * prepared.height() as f32) as usize);
        let patch = (x - 6..x + 6, y - 6..y + 6);
        let before = card_error(&prepared, &settings, as_shot, patch.clone());
        for size in [3, 5] {
            let light = sample(&prepared, &settings, (x, y), size).unwrap();
            let Pick::White { temp, tint } = pick(&settings, as_shot, light) else { panic!("the patch can be read") };
            let fixed = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
            let after = card_error(&prepared, &fixed, as_shot, patch.clone());
            println!(
                "{size}×{size} at ({x}, {y}): {} {} (Temp {temp:+}, Tint {tint:+}); the patch is ΔE {before:.2} from grey as shot and {after:.2} after",
                Param::Temp.format_for(temp, Some(as_shot)),
                Param::Tint.format_for(tint, Some(as_shot)),
            );
            assert!(after < 2.0);
        }
        if let Some((temp, tint)) = auto(&prepared, &settings, as_shot) {
            let fixed = settings.with(&[(Param::Temp, temp), (Param::Tint, tint)]);
            println!("Auto: Temp {temp:+}, Tint {tint:+}; the patch is ΔE {:.2} from grey", card_error(&prepared, &fixed, as_shot, patch));
        }
    }

    #[test]
    fn auto_has_nothing_to_say_about_a_black_photo() {
        let source = SourceImage { width: 32, height: 32, rgb: vec![0; 32 * 32 * 3], linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        assert!(auto(&Prepared::new(Arc::new(source)), &Settings::default(), crate::imaging::DEFAULT_WHITE).is_none());
    }
}
