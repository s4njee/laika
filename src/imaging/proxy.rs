//! The pixels of a smart preview: a small stand-in for a photo's original that develops the
//! same way. Where they are kept and when they are used is `crate::smart_preview`'s business;
//! this is only the encoding.
//!
//! # Format (version 1)
//!
//! One file, integers little-endian:
//!
//! | bytes | what |
//! |-------|------|
//! | 8     | the magic `SPSMART1` |
//! | 4 + n | a length, then the header as JSON |
//! | 4 + n | a length, then the pixels as a baseline 8-bit JPEG, no chroma subsampling |
//! | 4 + n | a length, then the camera's own rendering as a JPEG (length 0 without one) |
//!
//! The header says how to read the pixels and carries what a decode of the original would
//! have known besides them:
//!
//! - `version`: 1.
//! - `kind`: how the pixels are stored. `"linear"` for a source that has linear light (camera
//!   RAW, and any file wider or deeper than 8-bit sRGB), `"srgb"` for 8-bit pixels. It does
//!   not say whether the photo is a RAW: `as_shot` does.
//! - `width`, `height`: of the pixels, at most [`EDGE`] on the long side.
//! - `scale`: the pixels' width over the original's, as `SourceImage::scale`.
//! - `peak` (linear only): the scene-linear value the brightest code stands for.
//! - `as_shot`: the camera's As-shot white as `[kelvin, tint]`: a RAW. Null for any other file.
//! - `shot`: the EXIF the lens profile is looked up with, or null.
//!
//! An `"srgb"` proxy's JPEG is the photo's 8-bit pixels as they are. A `"linear"` one holds
//! scene-linear light, which runs past 1 where highlights can still be recovered, under a
//! curve: the sRGB transfer curve up to 1 and a logarithm above it, joined with the same
//! slope, scaled so that `peak` is code 255. Eight bits under that curve are spent the way
//! the eye would spend them, and what is above white keeps about half of them. This is the
//! same trade Lightroom's smart previews make (lossy DNG: 8-bit JPEG under a curve).
//!
//! The curve starts at 0, so a proxy holds no channel below it: of a colour outside sRGB it
//! keeps what is above 1 and loses what is below 0. The original has the whole colour; codes
//! spent below zero would be taken from every photo's shadows for the sake of a few.

use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageFormat};
use serde_json::{Value, json};

use super::SourceImage;
use super::lens::ShotInfo;
use super::profile::Reference;

/// A smart preview's long side, at most. Lightroom's are this size.
pub const EDGE: u32 = 2560;

const MAGIC: &[u8; 8] = b"SPSMART1";
const VERSION: u64 = 1;
/// JPEG quality of the pixels: a 2560 px photo comes to about a megabyte, and developing it
/// stays within a couple of levels of developing the original (see the tests).
const QUALITY: u8 = 90;
/// The camera's rendering is only compared block by block, and is tiny either way.
const REFERENCE_QUALITY: u8 = 95;
/// The most a linear proxy keeps above white: four stops. Past that is specular glare that
/// no Highlights setting brings back.
const PEAK_CAP: f32 = 16.0;
/// The slope of the sRGB curve where it reaches 1, which the logarithm above carries on.
const KNEE_SLOPE: f32 = 1.055 / 2.4;

/// Scene-linear light to the proxy's curve: sRGB's up to 1, a logarithm above. A channel
/// below 0 (a colour outside sRGB) is stored as 0.
fn curve(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v.max(0.0) * 12.92
    } else if v <= 1.0 {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    } else {
        1.0 + KNEE_SLOPE * v.ln()
    }
}

fn curve_inverse(e: f32) -> f32 {
    if e <= 0.040_45 {
        e.max(0.0) / 12.92
    } else if e <= 1.0 {
        ((e + 0.055) / 1.055).powf(2.4)
    } else {
        ((e - 1.0) / KNEE_SLOPE).exp()
    }
}

/// Run `f` over the rows of `out` on all cores, each call getting its row's index.
fn par_rows<T: Send>(out: &mut [T], row_len: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let rows = out.len() / row_len.max(1);
    let threads = super::cores().min(rows.max(1));
    let band = rows.div_ceil(threads).max(1);
    super::scope(|scope| {
        for (i, chunk) in out.chunks_mut(band * row_len.max(1)).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (j, row) in chunk.chunks_mut(row_len.max(1)).enumerate() {
                    f(i * band + j, row);
                }
            });
        }
    });
}

/// For each of `to` samples, the first of the `from` samples it is made of and their
/// weights: a tent as wide as the step between output samples, so nothing is skipped and
/// nothing rings.
fn tent(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let ratio = from as f32 / to as f32;
    let support = ratio.max(1.0);
    (0..to)
        .map(|o| {
            let centre = (o as f32 + 0.5) * ratio;
            let first = (centre - support).floor().max(0.0) as usize;
            let last = ((centre + support).ceil() as usize).min(from).max(first + 1);
            let mut weights: Vec<f32> =
                (first..last).map(|i| (1.0 - ((i as f32 + 0.5 - centre) / support).abs()).max(0.0)).collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
            } else {
                weights.fill(1.0 / (last - first) as f32);
            }
            (first, weights)
        })
        .collect()
}

/// `src` (three floats per pixel, `w` × `h`) resampled to `nw` × `nh`. Unlike the `image`
/// crate's resize, values above 1 come through.
fn resample(src: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    let across = tent(w, nw);
    let mut wide = vec![0f32; nw * h * 3];
    par_rows(&mut wide, nw * 3, |y, row| {
        let line = &src[y * w * 3..(y + 1) * w * 3];
        for (out, (first, weights)) in row.chunks_exact_mut(3).zip(&across) {
            let mut sum = [0f32; 3];
            for (k, weight) in weights.iter().enumerate() {
                let at = (first + k) * 3;
                for c in 0..3 {
                    sum[c] += line[at + c] * weight;
                }
            }
            out.copy_from_slice(&sum);
        }
    });
    let down = tent(h, nh);
    let mut out = vec![0f32; nw * nh * 3];
    par_rows(&mut out, nw * 3, |y, row| {
        let (first, weights) = &down[y];
        for (k, weight) in weights.iter().enumerate() {
            let line = &wide[(first + k) * nw * 3..(first + k + 1) * nw * 3];
            for (o, v) in row.iter_mut().zip(line) {
                *o += v * weight;
            }
        }
    });
    out
}

/// What `w` × `h` comes to with its long side at most `max_edge`, or `None` when it is
/// already that small.
fn fitted(w: usize, h: usize, max_edge: u32) -> Option<(usize, usize)> {
    let (long, edge) = (w.max(h), max_edge.max(1) as usize);
    if long <= edge || w == 0 || h == 0 {
        return None;
    }
    let factor = edge as f32 / long as f32;
    Some((((w as f32 * factor).round() as usize).max(1), ((h as f32 * factor).round() as usize).max(1)))
}

/// `source` with its long side at most `max_edge`, averaged down in linear light where it has
/// that (channels below 0 and above 1 included) and as it is for 8-bit pixels. A source
/// already that small comes back untouched. What is known of the camera stays, and `scale`
/// goes on saying how this compares to the original.
pub fn fit(source: SourceImage, max_edge: u32) -> SourceImage {
    let (w, h) = (source.width as usize, source.height as usize);
    let Some((nw, nh)) = fitted(w, h, max_edge) else { return source };
    let scale = source.scale * nw as f32 / w as f32;
    let fitted = match &source.linear {
        // Having linear light doesn't make it a RAW: the As-shot white stays what it was.
        Some(linear) => SourceImage { as_shot: source.as_shot, ..SourceImage::from_wide(nw as u32, nh as u32, resample(linear, w, h, nw, nh)) },
        None => {
            let floats: Vec<f32> = source.rgb.iter().map(|&v| v as f32).collect();
            let rgb = resample(&floats, w, h, nw, nh).into_iter().map(|v| (v + 0.5).clamp(0.0, 255.0) as u8).collect();
            SourceImage {
                width: nw as u32,
                height: nh as u32,
                rgb,
                linear: None,
                as_shot: source.as_shot,
                scale: 1.0,
                shot: None,
                reference: None,
            }
        }
    };
    fitted.at_scale(scale).with_shot(source.shot).with_reference(source.reference)
}

fn jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode(rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| format!("Couldn't encode the smart preview: {e}"))?;
    Ok(bytes)
}

fn unjpeg(bytes: &[u8]) -> Result<image::RgbImage, String> {
    image::load_from_memory_with_format(bytes, ImageFormat::Jpeg)
        .map(|image| image.into_rgb8())
        .map_err(|e| format!("The smart preview can't be read: {e}"))
}

fn shot_json(shot: &ShotInfo) -> Value {
    json!({
        "camera": shot.camera,
        "lens": shot.lens,
        "focal": shot.focal,
        "focal35": shot.focal35,
        "aperture": shot.aperture,
        "distance": shot.distance,
        "built_in": shot.built_in,
    })
}

fn shot_from(value: &Value) -> Option<ShotInfo> {
    let object = value.as_object()?;
    let text = |key: &str| object.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let number = |key: &str| object.get(key).and_then(Value::as_f64).map(|v| v as f32);
    Some(ShotInfo {
        camera: text("camera"),
        lens: text("lens"),
        focal: number("focal"),
        focal35: number("focal35"),
        aperture: number("aperture"),
        distance: number("distance"),
        built_in: object.get("built_in").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// The proxy file for `source`, which is encoded at the size it has: [`fit`] it first.
pub fn encode(source: &SourceImage) -> Result<Vec<u8>, String> {
    let (w, h) = (source.width, source.height);
    let mut header = json!({
        "version": VERSION,
        // How the pixels are stored, not what kind of photo it is: `as_shot` says that.
        "kind": if source.linear.is_some() { "linear" } else { "srgb" },
        "width": w,
        "height": h,
        "scale": source.scale,
        "as_shot": source.as_shot.map(|(kelvin, tint)| [kelvin, tint]),
        "shot": source.shot.as_deref().map(shot_json),
    });
    let pixels = match &source.linear {
        Some(linear) => {
            // The brightest value there is gets the last code, so a photo with nothing above
            // white spends nothing on headroom.
            let brightest = linear.iter().copied().filter(|v| v.is_finite()).fold(0f32, f32::max);
            let peak = brightest.clamp(1.0 / PEAK_CAP, PEAK_CAP);
            header["peak"] = json!(peak);
            let top = curve(peak);
            let mut codes = vec![0u8; linear.len()];
            let row = (w as usize * 3).max(1);
            par_rows(&mut codes, row, |y, out| {
                for (code, &v) in out.iter_mut().zip(&linear[y * row..]) {
                    let v = if v.is_finite() { v.min(peak) } else { 0.0 };
                    *code = (curve(v) / top * 255.0 + 0.5) as u8;
                }
            });
            jpeg(&codes, w, h, QUALITY)?
        }
        None => jpeg(&source.rgb, w, h, QUALITY)?,
    };
    let reference = match source.reference.as_deref() {
        Some(reference) => jpeg(&reference.rgb, reference.width, reference.height, REFERENCE_QUALITY)?,
        None => Vec::new(),
    };
    let header = header.to_string().into_bytes();
    let mut out = Vec::with_capacity(MAGIC.len() + 12 + header.len() + pixels.len() + reference.len());
    out.extend_from_slice(MAGIC);
    for part in [&header, &pixels, &reference] {
        let length = u32::try_from(part.len()).map_err(|_| "The smart preview is too large".to_string())?;
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(part);
    }
    Ok(out)
}

/// The next length-prefixed part of a proxy file, moving `rest` past it.
fn part<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let damaged = || "The smart preview is damaged".to_string();
    let (length, after) = rest.split_first_chunk::<4>().ok_or_else(damaged)?;
    let length = u32::from_le_bytes(*length) as usize;
    if after.len() < length {
        return Err(damaged());
    }
    let (found, after) = after.split_at(length);
    *rest = after;
    Ok(found)
}

/// Read a proxy file back into a source, with its long side at most `max_edge` (`None` for
/// the size it was stored at).
pub fn decode(bytes: &[u8], max_edge: Option<u32>) -> Result<SourceImage, String> {
    let mut rest = bytes.strip_prefix(MAGIC.as_slice()).ok_or("This isn't a smart preview")?;
    let header: Value = serde_json::from_slice(part(&mut rest)?).map_err(|e| format!("The smart preview is damaged: {e}"))?;
    if header["version"].as_u64() != Some(VERSION) {
        return Err("This smart preview was made by a newer Laika".into());
    }
    let image = unjpeg(part(&mut rest)?)?;
    let (w, h) = (image.width(), image.height());
    let codes = image.into_raw();
    let reference = part(&mut rest)?;
    let reference = if reference.is_empty() {
        None
    } else {
        let image = unjpeg(reference)?;
        Some(Arc::new(Reference { width: image.width(), height: image.height(), rgb: image.into_raw() }))
    };
    let as_shot = header["as_shot"].as_array().and_then(|pair| match pair.as_slice() {
        [kelvin, tint] => Some((kelvin.as_f64()? as f32, tint.as_f64()? as f32)),
        _ => None,
    });
    let mut scale = header["scale"].as_f64().unwrap_or(1.0) as f32;
    let shot = shot_from(&header["shot"]).map(Arc::new);
    let source = match header["kind"].as_str() {
        Some("linear") => {
            let peak = (header["peak"].as_f64().unwrap_or(1.0) as f32).clamp(1.0 / PEAK_CAP, PEAK_CAP);
            let top = curve(peak);
            let light: Vec<f32> = (0..256).map(|code| curve_inverse(code as f32 / 255.0 * top)).collect();
            let mut linear: Vec<f32> = codes.iter().map(|&code| light[code as usize]).collect();
            // Taken down here rather than by `fit` below, so the 8-bit view (a power per
            // value) is only worked out for the pixels that are kept.
            let (mut nw, mut nh) = (w as usize, h as usize);
            if let Some((fw, fh)) = max_edge.and_then(|edge| fitted(nw, nh, edge)) {
                linear = resample(&linear, nw, nh, fw, fh);
                scale *= fw as f32 / nw as f32;
                (nw, nh) = (fw, fh);
            }
            // A RAW if the header has an As-shot white, whatever the kind.
            SourceImage { as_shot, ..SourceImage::from_wide(nw as u32, nh as u32, linear) }
        }
        Some("srgb") => SourceImage { width: w, height: h, rgb: codes, linear: None, as_shot, scale: 1.0, shot: None, reference: None },
        _ => return Err("The smart preview is damaged".into()),
    };
    let source = source.at_scale(scale).with_shot(shot).with_reference(reference);
    Ok(match max_edge {
        Some(edge) => fit(source, edge),
        None => source,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::imaging::{Param, Prepared, Settings, develop, noise};

    /// A noise-free scene in scene-linear light, like a RAW decode: a sky running into a
    /// sun four times brighter than white, soft texture, and a few hard edges. Smooth
    /// enough that what a proxy costs in size is the picture and not grain.
    pub(crate) fn raw_like(width: u32, height: u32) -> SourceImage {
        let (w, h) = (width as usize, height as usize);
        let mut linear = vec![0f32; w * h * 3];
        par_rows(&mut linear, w * 3, |y, row| {
            let fy = y as f32 / h as f32;
            for (x, out) in row.chunks_exact_mut(3).enumerate() {
                let fx = x as f32 / w as f32;
                let texture = noise::fbm(fx * 9.0, fy * 6.0);
                let fine = noise::fbm(fx * 60.0 + 3.0, fy * 40.0);
                // Sky above a horizon, ground with texture below it.
                let sky = [0.25 + 0.5 * fy, 0.4 + 0.45 * fy, 0.85 - 0.2 * fy];
                let ground = [0.22 + 0.25 * texture, 0.2 + 0.2 * fine, 0.08 + 0.1 * texture];
                let mut colour = if fy < 0.62 + 0.04 * (fx * 9.0).sin() { sky } else { ground };
                // A dark post and a white wall: hard edges.
                if (0.30..0.32).contains(&fx) && fy > 0.3 {
                    colour = [0.02, 0.02, 0.025];
                }
                if (0.70..0.86).contains(&fx) && (0.45..0.62).contains(&fy) {
                    colour = [0.9 + 0.3 * fine, 0.88 + 0.3 * fine, 0.8 + 0.3 * fine];
                }
                // The sun and its glow, well past white.
                let (dx, dy) = (fx - 0.55, (fy - 0.25) * h as f32 / w as f32);
                let glow = 4.0 * (-(dx * dx + dy * dy) / 0.004).exp();
                for c in 0..3 {
                    out[c] = colour[c] * (0.9 + 0.2 * texture) + glow * [1.0, 0.92, 0.75][c];
                }
            }
        });
        let shot = ShotInfo {
            camera: "NIKON CORPORATION NIKON D800".into(),
            lens: "AF-S Nikkor 24-70mm f/2.8G ED".into(),
            focal: Some(35.0),
            focal35: Some(35.0),
            aperture: Some(5.6),
            distance: Some(12.5),
            built_in: false,
        };
        SourceImage::from_linear(width, height, linear, (5200.0, 12.0)).with_shot(Some(Arc::new(shot)))
    }

    /// The same scene as an 8-bit file would hold it.
    pub(crate) fn eight_bit(width: u32, height: u32) -> SourceImage {
        let raw = raw_like(width, height);
        SourceImage { linear: None, as_shot: None, ..raw }
    }

    /// The strong edit of the brief: it pulls what is above white down into view.
    pub(crate) fn strong_edit() -> Settings {
        Settings::default().with(&[(Param::Exposure, -1.5), (Param::Highlights, -80.0), (Param::Temp, 30.0)])
    }

    /// Both sources developed with `settings`, at the first one's white.
    fn developed(a: &SourceImage, b: &SourceImage, settings: &Settings) -> [crate::imaging::Developed; 2] {
        let white = a.as_shot.unwrap_or(crate::imaging::DEFAULT_WHITE);
        [a, b].map(|source| {
            let copy = SourceImage {
                width: source.width,
                height: source.height,
                rgb: source.rgb.clone(),
                linear: source.linear.clone(),
                as_shot: source.as_shot,
                scale: source.scale,
                shot: source.shot.clone(),
                reference: source.reference.clone(),
            };
            develop(&Prepared::new(Arc::new(copy)), settings, white)
        })
    }

    /// Mean and 99th-percentile difference, in 8-bit levels, between two developed photos.
    pub(crate) fn difference(a: &SourceImage, b: &SourceImage, settings: &Settings) -> (f64, u8) {
        let [a, b] = developed(a, b, settings);
        assert_eq!((a.width, a.height), (b.width, b.height));
        let mut counts = [0u64; 256];
        for (p, q) in a.bgra.chunks_exact(4).zip(b.bgra.chunks_exact(4)) {
            for c in 0..3 {
                counts[p[c].abs_diff(q[c]) as usize] += 1;
            }
        }
        let total: u64 = counts.iter().sum();
        let mean = counts.iter().enumerate().map(|(d, n)| d as f64 * *n as f64).sum::<f64>() / total as f64;
        let mut seen = 0;
        let p99 = (0..256).find(|&d| {
            seen += counts[d];
            seen as f64 >= total as f64 * 0.99
        });
        (mean, p99.unwrap_or(255) as u8)
    }

    /// The same two numbers between 8 × 8 block averages of the two developed photos: what
    /// is left of the difference once pixel noise, which no JPEG keeps grain for grain, is
    /// averaged away. Tone and colour live here.
    pub(crate) fn coarse_difference(a: &SourceImage, b: &SourceImage, settings: &Settings) -> (f64, f64) {
        let [a, b] = developed(a, b, settings);
        let (w, h) = (a.width as usize, a.height as usize);
        let blocks = |image: &crate::imaging::Developed| -> Vec<f64> {
            let mut sums = vec![0f64; (w / 8) * (h / 8) * 3];
            for y in 0..h / 8 * 8 {
                for x in 0..w / 8 * 8 {
                    for c in 0..3 {
                        sums[((y / 8) * (w / 8) + x / 8) * 3 + c] += image.bgra[(y * w + x) * 4 + c] as f64 / 64.0;
                    }
                }
            }
            sums
        };
        let mut gaps: Vec<f64> = blocks(&a).iter().zip(&blocks(&b)).map(|(p, q)| (p - q).abs()).collect();
        gaps.sort_by(f64::total_cmp);
        (gaps.iter().sum::<f64>() / gaps.len().max(1) as f64, gaps[(gaps.len().saturating_sub(1)) * 99 / 100])
    }

    #[test]
    fn the_curve_inverts_and_joins_smoothly() {
        for v in [0.0, 0.001, 0.003, 0.18, 0.5, 1.0, 1.0001, 2.0, 7.5, 16.0] {
            let back = curve_inverse(curve(v));
            assert!((back - v).abs() <= v * 1e-4 + 1e-6, "{v} came back as {back}");
        }
        // No step and no kink at white.
        assert!((curve(1.0 + 1e-4) - curve(1.0 - 1e-4)).abs() < 2e-4);
        let (below, above) = (curve(1.0) - curve(0.99), curve(1.01) - curve(1.0));
        assert!((below / above - 1.0).abs() < 0.02, "slopes {below} and {above}");
    }

    #[test]
    fn fitting_averages_and_keeps_what_is_above_white() {
        // A flat field brighter than white stays that bright (the `image` crate would clamp it).
        let flat = SourceImage::from_linear(400, 200, vec![3.5; 400 * 200 * 3], (5000.0, 0.0)).at_scale(0.5);
        let small = fit(flat, 150);
        assert_eq!((small.width, small.height), (150, 75));
        assert!((small.scale - 0.5 * 150.0 / 400.0).abs() < 1e-6);
        assert!(small.linear.as_ref().unwrap().iter().all(|v| (v - 3.5).abs() < 1e-4));
        assert_eq!(small.as_shot, Some((5000.0, 0.0)));
        // Already small enough: untouched.
        let same = fit(raw_like(120, 80), 2560);
        assert_eq!((same.width, same.height, same.scale), (120, 80, 1.0));
        // Portrait: the long side is the height.
        let tall = fit(eight_bit(200, 400), 100);
        assert_eq!((tall.width, tall.height), (50, 100));
        assert!(tall.linear.is_none() && tall.shot.is_some());
    }

    #[test]
    fn a_raw_proxy_develops_like_the_original() {
        // A 3000 px "original"; its proxy is 2560 px, as is what it is compared with.
        let original = fit(raw_like(3000, 2000), EDGE);
        assert_eq!((original.width, original.height), (2560, 1707));
        let bytes = encode(&original).unwrap();
        let proxy = decode(&bytes, None).unwrap();
        assert_eq!((proxy.width, proxy.height), (2560, 1707));
        assert_eq!(proxy.scale, original.scale);
        assert!((proxy.scale - 2560.0 / 3000.0).abs() < 1e-6);
        assert_eq!(proxy.as_shot, Some((5200.0, 12.0)));
        assert_eq!(proxy.shot.as_deref(), original.shot.as_deref(), "the lens profile is looked up from this");
        let peak = proxy.linear.as_ref().unwrap().iter().copied().fold(0f32, f32::max);
        assert!(peak > 3.0, "highlights above white survive: {peak}");

        let (mean, p99) = difference(&original, &proxy, &Settings::default());
        let (strong_mean, strong_p99) = difference(&original, &proxy, &strong_edit());
        println!(
            "raw proxy: {} bytes · default mean {mean:.3} p99 {p99} · strong edit mean {strong_mean:.3} p99 {strong_p99}",
            bytes.len()
        );
        assert!(mean < 2.0 && p99 <= 6, "default settings: mean {mean:.3}, p99 {p99}");
        assert!(strong_mean < 2.0 && strong_p99 <= 6, "strong edit: mean {strong_mean:.3}, p99 {strong_p99}");
        // About a megabyte for a real photo, not tens: this noise-free scene is well under.
        assert!(bytes.len() < 600_000, "{} bytes", bytes.len());
    }

    #[test]
    fn an_eight_bit_proxy_develops_like_the_original() {
        let original = fit(eight_bit(3000, 2000), EDGE);
        let bytes = encode(&original).unwrap();
        let proxy = decode(&bytes, None).unwrap();
        assert!(proxy.linear.is_none() && proxy.as_shot.is_none());
        assert_eq!((proxy.width, proxy.height, proxy.scale), (2560, 1707, original.scale));
        assert_eq!(proxy.shot.as_deref(), original.shot.as_deref());
        let (mean, p99) = difference(&original, &proxy, &Settings::default());
        let (strong_mean, strong_p99) = difference(&original, &proxy, &strong_edit());
        println!(
            "8-bit proxy: {} bytes · default mean {mean:.3} p99 {p99} · strong edit mean {strong_mean:.3} p99 {strong_p99}",
            bytes.len()
        );
        assert!(mean < 2.0 && p99 <= 6, "default settings: mean {mean:.3}, p99 {p99}");
        assert!(strong_mean < 2.0 && strong_p99 <= 6, "strong edit: mean {strong_mean:.3}, p99 {strong_p99}");
        assert!(bytes.len() < 600_000, "{} bytes", bytes.len());
    }

    /// A photo with linear light that is no RAW (a Display P3 or 16-bit file): its proxy is
    /// stored as light and comes back as no RAW, at any size. Of its colours outside sRGB the
    /// proxy keeps what is above 1 and stores what is below 0 as 0.
    #[test]
    fn a_wide_photo_that_is_no_raw_makes_a_proxy_that_is_no_raw() {
        let (w, h) = (300usize, 200usize);
        // From a grey on the left to Display P3's red on the right, a little texture on it.
        let linear: Vec<f32> = (0..w * h)
            .flat_map(|i| {
                let (fx, fy) = ((i % w) as f32 / (w - 1) as f32, (i / w) as f32 / h as f32);
                let grain = 0.03 * noise::fbm(fx * 12.0, fy * 8.0);
                [0.2 + 1.0249 * fx + grain, 0.2 - 0.2421 * fx, 0.2 - 0.2197 * fx]
            })
            .collect();
        let shot = raw_like(8, 8).shot;
        let wide = || SourceImage::from_wide(w as u32, h as u32, linear.clone()).at_scale(0.25).with_shot(shot.clone());
        let original = wide();
        assert!(original.as_shot.is_none() && original.linear.as_ref().unwrap().iter().any(|v| *v < -0.03));
        // Fitting averages the light as it is, below 0 and above 1 alike, and makes no RAW of it.
        let small = fit(wide(), 150);
        assert_eq!((small.width, small.height, small.as_shot), (150, 100, None));
        let fitted = small.linear.as_ref().expect("still light");
        assert!(fitted[149 * 3 + 1] < -0.03 && fitted[149 * 3] > 1.15, "{:?}", &fitted[149 * 3..150 * 3]);

        let bytes = encode(&original).unwrap();
        let header: Value = serde_json::from_slice(part(&mut &bytes[8..]).unwrap()).unwrap();
        assert_eq!((header["kind"].as_str(), header["as_shot"].is_null()), (Some("linear"), true), "{header}");
        for edge in [None, Some(150)] {
            let proxy = decode(&bytes, edge).unwrap();
            assert_eq!(proxy.as_shot, None, "no RAW at {edge:?}");
            assert_eq!(proxy.shot.as_deref(), original.shot.as_deref());
            let light = proxy.linear.as_ref().expect("stored as light");
            assert!(light.iter().all(|v| v.is_finite() && *v >= 0.0), "nothing below 0 in a proxy");
            let peak = light.iter().copied().fold(0f32, f32::max);
            assert!(peak > 1.15, "what is above 1 stays: {peak}");
            assert_eq!(light.len(), proxy.rgb.len());
        }
        // The 8-bit views agree, and developed for sRGB the two are the same photo.
        let proxy = decode(&bytes, None).unwrap();
        assert_eq!((proxy.width, proxy.height, proxy.scale), (300, 200, 0.25));
        let worst = proxy.rgb.iter().zip(&original.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        let (mean, p99) = difference(&original, &proxy, &Settings::default());
        println!("wide proxy: {} bytes · 8-bit views differ by at most {worst} · developed mean {mean:.3} p99 {p99}", bytes.len());
        assert!(worst <= 8, "8-bit views differ by {worst}");
        assert!(mean < 2.0 && p99 <= 6, "developed: mean {mean:.3}, p99 {p99}");
    }

    #[test]
    fn a_smaller_edge_downsizes_and_scale_follows() {
        let original = fit(raw_like(3000, 2000), EDGE);
        let bytes = encode(&original).unwrap();
        let small = decode(&bytes, Some(1800)).unwrap();
        assert_eq!((small.width, small.height), (1800, 1200));
        // 1800 of the original's 3000 pixels, whatever size the proxy was stored at.
        assert!((small.scale - 0.6).abs() < 1e-3, "{}", small.scale);
        assert!(small.linear.is_some() && small.shot.is_some());
        // Asking for more than there is gives what there is.
        let all = decode(&bytes, Some(6000)).unwrap();
        assert_eq!((all.width, all.height), (2560, 1707));
        // It is the same picture as the original taken down to that size.
        let (mean, p99) = difference(&fit(original, 1800), &small, &Settings::default());
        assert!(mean < 2.0 && p99 <= 6, "mean {mean:.3}, p99 {p99}");
    }

    #[test]
    fn the_camera_rendering_comes_back() {
        let rgb: Vec<u8> = (0..240 * 160).flat_map(|i| [(i % 240) as u8, (i / 240) as u8, 90]).collect();
        let reference = Reference { width: 240, height: 160, rgb };
        let source = raw_like(300, 200).with_reference(Some(Arc::new(reference.clone())));
        let proxy = decode(&encode(&source).unwrap(), None).unwrap();
        let back = proxy.reference.expect("the reference is kept");
        assert_eq!((back.width, back.height), (240, 160));
        let worst = back.rgb.iter().zip(&reference.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 12, "the camera rendering moved by {worst} levels");
    }

    #[test]
    fn damaged_files_are_refused() {
        let bytes = encode(&raw_like(64, 48)).unwrap();
        assert!(decode(&bytes[..bytes.len() / 2], None).is_err());
        assert!(decode(b"not a preview", None).is_err());
        let mut newer = bytes.clone();
        let header = String::from_utf8(part(&mut &newer[8..]).unwrap().to_vec()).unwrap();
        let bumped = header.replace("\"version\":1", "\"version\":9");
        assert_eq!(bumped.len(), header.len());
        newer[12..12 + header.len()].copy_from_slice(bumped.as_bytes());
        assert!(decode(&newer, None).is_err_and(|e| e.contains("newer")));
    }
}
