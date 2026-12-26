//! Camera RAW decoding through FlashRaw on Linux, Windows and in WebAssembly.
//!
//! FlashRaw demosaics, applies the camera's As-shot white balance and colour matrix, and hands
//! back linear light in sRGB primaries, not clamped: highlights above white and colours outside
//! sRGB survive into the develop pipeline as they do from Core Image. Laika then applies the
//! camera's exposure offset (its baseline exposure, as Core Image does) and, for a phone's DNG,
//! its local tone map, and turns the photo upright.
//!
//! What differs from the Mac: no lens corrections are taken from the file (Lensfun profiles
//! still apply), and there is no maker's tone curve, so a RAW starts flatter here until the
//! camera-matching profile is chosen. Its reference is the RAW's embedded JPEG, as on the Mac.
//! FlashRaw is MIT OR Apache-2.0 (V09 in backlogv2.md records how it was chosen and checked).

use std::path::Path;
use std::sync::Arc;

use flashraw::{
    ColorMatrices, ColorMatrix, DecodeOptions, Demosaic, FlashRaw, FrameInfo, Highlights, Orientation, OutputFormat,
    RawPixelData, WhiteBalance,
};
use image::DynamicImage;

use super::SourceImage;
use super::lens::ShotInfo;

#[cfg(target_os = "linux")]
#[path = "flash_raw/tile.rs"]
pub(super) mod tile;

/// Extensions treated as camera RAW (DNG included): the same list as on a Mac.
pub const EXTENSIONS: &[&str] = &[
    "dng", "nef", "nrw", "cr2", "cr3", "crw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef",
    "srw", "3fr", "iiq", "erf", "mos", "mrw", "x3f",
];

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A decoded RAW: extended linear sRGB (3 floats per pixel, 1.0 = diffuse white) and the
/// camera's As-shot white balance, as `raw.rs` gives it on a Mac.
pub struct RawImage {
    pub width: u32,
    pub height: u32,
    pub linear: Vec<f32>,
    pub as_shot: (f32, f32),
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn open(path: &Path) -> Result<FlashRaw<'static>, String> {
    FlashRaw::open_path(path).map_err(|e| format!("{} isn't a RAW file Laika can read ({e})", name(path)))
}

/// The photo's size as it is shown: after the camera's crop and turned upright.
fn upright_size(raw: &FlashRaw<'_>) -> (u32, u32) {
    let m = raw.metadata();
    let (w, h) = (m.width.max(1), m.height.max(1));
    if turns_sideways(raw.frame_info().orientation) { (h, w) } else { (w, h) }
}

fn turns_sideways(orientation: Orientation) -> bool {
    matches!(orientation, Orientation::Transpose | Orientation::Rotate90 | Orientation::Transverse | Orientation::Rotate270)
}

fn upright(picture: &mut DynamicImage, orientation: Orientation) {
    let exif = image::metadata::Orientation::from_exif(orientation as u8).unwrap_or(image::metadata::Orientation::NoTransforms);
    picture.apply_orientation(exif);
}

/// The camera's As-shot white balance (Kelvin, tint), without decoding pixels.
pub fn as_shot(path: &Path) -> Option<(f32, f32)> {
    as_shot_of(open(path).ok()?.frame_info())
}

/// The colour temperature (in Kelvin) a DNG illuminant code stands for, as the DNG SDK takes it.
fn illuminant_kelvin(code: u16) -> Option<f64> {
    Some(match code {
        1 | 4 | 9 => 5500.0,
        2 | 14 => 4150.0,
        3 => 2850.0,
        10 => 6500.0,
        11 => 7500.0,
        12 => 6430.0,
        13 => 5000.0,
        15 => 3450.0,
        16 => 2940.0,
        17 => 2856.0,
        18 => 4874.0,
        19 => 6774.0,
        20 => 5503.0,
        21 => 6504.0,
        22 => 7504.0,
        23 => 5003.0,
        24 => 3200.0,
        _ => return None,
    })
}

type Mat3 = [[f64; 3]; 3];

fn mat3(m: &ColorMatrix) -> Option<Mat3> {
    (m.rows == 3 && m.values.len() == 9).then(|| {
        let v = |i: usize| f64::from(m.values[i]);
        [[v(0), v(1), v(2)], [v(3), v(4), v(5)], [v(6), v(7), v(8)]]
    })
}

fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

fn solve(m: &Mat3, v: [f64; 3]) -> Option<[f64; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    // Cramer's rule: three small determinants.
    let with = |col: usize| {
        let mut n = *m;
        for r in 0..3 {
            n[r][col] = v[r];
        }
        n[0][0] * (n[1][1] * n[2][2] - n[1][2] * n[2][1]) - n[0][1] * (n[1][0] * n[2][2] - n[1][2] * n[2][0])
            + n[0][2] * (n[1][0] * n[2][1] - n[1][1] * n[2][0])
    };
    Some([with(0) / det, with(1) / det, with(2) / det])
}

/// The As-shot white as a colour temperature and tint, the way a DNG reader works it out: the
/// camera's response to grey (the inverse of its white balance multipliers) taken back to XYZ
/// through the camera's colour matrix. With two matrices for two lights, the matrix is
/// interpolated between them by inverse temperature, which depends on the answer, so it is
/// worked out a few times over.
fn as_shot_of(info: &FrameInfo) -> Option<(f32, f32)> {
    white_of(info.white_balance?, &info.color_matrices)
}

fn white_of(wb: WhiteBalance, matrices: &ColorMatrices) -> Option<(f32, f32)> {
    let [r, g, b, _] = wb.coeffs;
    if !(r > 0.0 && g > 0.0 && b > 0.0) {
        return None;
    }
    let neutral = [f64::from(g / r), 1.0, f64::from(g / b)];
    // XYZ to camera, with the camera's own calibration and analog balance in front, per light.
    let analog = (matrices.analog_balance.len() >= 3).then(|| std::array::from_fn::<f64, 3, _>(|i| f64::from(matrices.analog_balance[i])));
    let mut lights: Vec<(f64, Mat3)> = matrices
        .color
        .iter()
        .filter_map(|m| {
            let mut to_camera = mat3(m)?;
            if let Some(calibration) = matrices.calibration.iter().find(|c| c.illuminant == m.illuminant).and_then(mat3) {
                to_camera = mul(&calibration, &to_camera);
            }
            if let Some(analog) = analog {
                for (row, gain) in to_camera.iter_mut().zip(analog) {
                    row.iter_mut().for_each(|v| *v *= gain);
                }
            }
            Some((illuminant_kelvin(m.illuminant.0).unwrap_or(6504.0), to_camera))
        })
        .collect();
    lights.sort_by(|a, b| a.0.total_cmp(&b.0));
    let white = |to_camera: &Mat3| solve(to_camera, neutral).and_then(super::color::xyz_kelvin_tint);
    match lights.as_slice() {
        [] => None,
        [(_, only)] => white(only),
        [(cold, cold_m), .., (hot, hot_m)] => {
            // Start half way (in mireds) and move to the temperature each answer gives.
            let mut kelvin = 2.0 / (1.0 / cold + 1.0 / hot);
            let mut found = None;
            for _ in 0..8 {
                let weight = ((1.0 / kelvin - 1.0 / hot) / (1.0 / cold - 1.0 / hot)).clamp(0.0, 1.0);
                let m: Mat3 = std::array::from_fn(|r| std::array::from_fn(|c| weight * cold_m[r][c] + (1.0 - weight) * hot_m[r][c]));
                found = white(&m);
                let Some((k, _)) = found else { break };
                if (f64::from(k) - kelvin).abs() < 0.5 {
                    break;
                }
                kelvin = f64::from(k);
            }
            found
        }
    }
}

/// Decode with the long edge at most `max_edge` (full size with `None`), at the As-shot white
/// balance, upright, in extended linear sRGB.
pub fn decode(path: &Path, max_edge: Option<u32>) -> Result<RawImage, String> {
    let raw = open(path)?;
    decode_opened(&raw, &name(path), max_edge)
}

#[cfg(any(target_family = "wasm", all(test, target_os = "linux")))]
pub fn decode_bytes(name: &str, bytes: &[u8], max_edge: Option<u32>) -> Result<(SourceImage, (u32, u32)), String> {
    let raw = FlashRaw::open(bytes).map_err(|e| format!("Couldn't open {name} ({e})"))?;
    let full = upright_size(&raw);
    let decoded = decode_opened(&raw, name, max_edge)?;
    let scale = decoded.width.max(decoded.height) as f32 / full.0.max(full.1) as f32;
    Ok((SourceImage::from_linear(decoded.width, decoded.height, decoded.linear, decoded.as_shot)
        .at_scale(scale).with_shot(shot_info(&raw).map(Arc::new)).with_reference(camera_reference_of(&raw).map(Arc::new)), full))
}

fn decode_opened(raw: &FlashRaw<'_>, name: &str, max_edge: Option<u32>) -> Result<RawImage, String> {
    let info = raw.frame_info();
    let as_shot = as_shot_of(info).unwrap_or(super::color::DEFAULT_WHITE);
    let mut options = linear_options(raw);
    // Half size, two by two sites to a pixel, is several times faster and plenty for a preview,
    // but only on the usual two by two pattern: on Fujifilm's six by six it shifts colours.
    let (full_w, full_h) = upright_size(raw);
    if max_edge.is_some_and(|edge| edge.saturating_mul(2) <= full_w.max(full_h)) && info.cfa.as_ref().is_some_and(|cfa| cfa.is_bayer()) {
        options.demosaic = Demosaic::HalfSize;
    }
    let frame = raw.decode(options).map_err(|e| format!("Couldn't decode {name} ({e})"))?;
    let RawPixelData::F32(light) = frame.data else {
        return Err(format!("Couldn't decode {name}: the decoder gave the wrong kind of pixels"));
    };
    if light.len() != frame.width as usize * frame.height as usize * 3 {
        return Err(format!("Couldn't decode {name}: the decoder gave a picture of the wrong size"));
    }
    // Shrunk first (fewer pixels to turn), by averaging: the `image` crate's resize would clip
    // the light to 0..1 and lose the highlights above white and the colours outside sRGB.
    let (width, height, light) = match max_edge {
        Some(edge) if frame.width.max(frame.height) > edge => shrink(&light, frame.width, frame.height, edge),
        _ => (frame.width, frame.height, light.into_iter().map(|v| if v.is_finite() { v } else { 0.0 }).collect()),
    };
    let picture = image::Rgb32FImage::from_raw(width, height, light).expect("size checked above");
    let mut picture = DynamicImage::ImageRgb32F(picture);
    upright(&mut picture, frame.orientation);
    let picture = picture.into_rgb32f();
    let (width, height) = picture.dimensions();
    Ok(RawImage { width, height, linear: picture.into_raw(), as_shot })
}

fn linear_options(raw: &FlashRaw<'_>) -> DecodeOptions {
    let mut options = DecodeOptions::new(OutputFormat::LinearRgbF32);
    // Keep reconstructed highlights and the baseline exposure in the scene-linear image.
    options.highlights = Highlights::Reconstruct;
    options.exposure = raw.tone_exposure() as f32;
    // Apply local tone mapping in phone DNGs that carry it.
    options.apply_gain_table_map = true;
    options
}

/// `light` (three floats per pixel, `w` × `h`) at most `edge` on its long side, each pixel the
/// average of the block it stands for, nothing clipped. What isn't a number comes out as 0:
/// nothing downstream expects NaN or infinity.
fn shrink(light: &[f32], w: u32, h: u32, edge: u32) -> (u32, u32, Vec<f32>) {
    let (w, h) = (w as usize, h as usize);
    let factor = (w.max(h) as f32 / edge.max(1) as f32).max(1.0);
    let (ow, oh) = (((w as f32 / factor).round() as usize).clamp(1, w), ((h as f32 / factor).round() as usize).clamp(1, h));
    let mut out = vec![0.0f32; ow * oh * 3];
    super::par_lines(&mut out, ow * 3, |first, lines| {
        for (i, line) in lines.chunks_exact_mut(ow * 3).enumerate() {
            let oy = first + i;
            let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1));
            for (ox, pixel) in line.chunks_exact_mut(3).enumerate() {
                let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1));
                let mut sum = [0.0f32; 3];
                for y in y0..y1 {
                    for p in light[(y * w + x0) * 3..(y * w + x1) * 3].chunks_exact(3) {
                        for c in 0..3 {
                            sum[c] += if p[c].is_finite() { p[c] } else { 0.0 };
                        }
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)) as f32;
                for c in 0..3 {
                    pixel[c] = sum[c] / count;
                }
            }
        }
    });
    (ow as u32, oh as u32, out)
}

/// The size of the photo as it is shown (cropped and upright), without decoding pixels.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    open(path).ok().map(|raw| upright_size(&raw))
}

/// The camera's own rendering embedded in the RAW, decoded and turned upright: the smallest
/// that is at least `at_least` on its long side, else the biggest. One that can't be decoded
/// (a HEIF preview in a CR3, say) is passed over for the next.
fn embedded(raw: &FlashRaw<'_>, at_least: u32) -> Option<DynamicImage> {
    let mut previews: Vec<_> = raw.previews().iter().collect();
    let long = |p: &&flashraw::PreviewInfo| p.width.max(p.height);
    previews.sort_by_key(long);
    let first = previews.iter().position(|p| long(p) >= at_least).unwrap_or(previews.len().saturating_sub(1));
    // Big enough ones from the smallest up, then smaller ones from the biggest down.
    let order = previews[first..].iter().chain(previews[..first].iter().rev());
    order.into_iter().find_map(|preview| {
        let decoded = raw.decode_preview_rgb(preview).ok()?;
        let mut picture = DynamicImage::ImageRgb8(image::RgbImage::from_raw(decoded.width, decoded.height, decoded.rgb)?);
        upright(&mut picture, preview.orientation);
        Some(picture)
    })
}

/// The camera's own rendering embedded in the RAW, at most 240 pixels on its long side: the
/// reference the camera-matching profile is fitted to.
pub fn camera_reference(path: &Path) -> Option<super::profile::Reference> {
    camera_reference_of(&open(path).ok()?)
}

fn camera_reference_of(raw: &FlashRaw<'_>) -> Option<super::profile::Reference> {
    let picture = embedded(raw, 240)?.resize(240, 240, image::imageops::FilterType::Triangle).into_rgb8();
    Some(super::profile::Reference { width: picture.width(), height: picture.height(), rgb: picture.into_raw() })
}

/// The RAW's embedded preview at most `max_edge` on its long side, as 8-bit sRGB: what a
/// thumbnail is made from, as on a Mac. A RAW with none that can be read is decoded itself,
/// at half size. The scale is against the RAW's own size.
pub fn preview(path: &Path, max_edge: u32) -> Result<SourceImage, String> {
    let raw = open(path)?;
    let (w, h) = upright_size(&raw);
    let shot = shot_info(&raw).map(Arc::new);
    let Some(picture) = embedded(&raw, max_edge) else {
        let decoded = decode(path, Some(max_edge))?;
        let scale = decoded.width.max(decoded.height) as f32 / w.max(h) as f32;
        return Ok(SourceImage::from_linear(decoded.width, decoded.height, decoded.linear, decoded.as_shot).at_scale(scale).with_shot(shot));
    };
    let source = SourceImage::from_dynamic(&picture, max_edge);
    let scale = source.width.max(source.height) as f32 / w.max(h) as f32;
    Ok(source.at_scale(scale).with_shot(shot))
}

/// What the file says of the camera and lens, for the lens profile.
pub fn shot(path: &Path) -> Option<ShotInfo> {
    shot_info(&open(path).ok()?)
}

fn shot_info(raw: &FlashRaw<'_>) -> Option<ShotInfo> {
    let m = raw.metadata();
    let camera = crate::ingest::camera_name(Some(&m.make), Some(&m.model));
    let lens = m.lens.model.clone().unwrap_or_default();
    let shot = ShotInfo {
        camera: camera.trim().to_string(),
        lens,
        focal: m.exposure.focal_length.filter(|f| *f > 0.0),
        focal35: m.exposure.focal_length_35mm.map(|f| f as f32).filter(|f| *f > 0.0),
        aperture: m.exposure.f_number.filter(|f| *f > 0.0),
        distance: None,
        // FlashRaw could correct the lens from what the camera wrote into the file, but Laika
        // doesn't ask it to: Lensfun profiles do that here.
        built_in: false,
    };
    (!shot.camera.is_empty() || !shot.lens.is_empty()).then_some(shot)
}

/// How a RAW was shot, for the catalog: what `ingest::probe` shows of a photo.
pub struct Camera {
    pub width: u32,
    pub height: u32,
    pub iso: Option<f64>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub focal_length: Option<f64>,
    pub lens_model: Option<String>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    /// As EXIF writes it: `2026:09:28 19:00:00`.
    pub date_time_original: Option<String>,
    pub capture_time: Option<crate::capture_time::CaptureTime>,
    pub gps: Option<(f64, f64)>,
}

pub fn camera(path: &Path) -> Option<Camera> {
    let raw = open(path).ok()?;
    let (width, height) = upright_size(&raw);
    let m = raw.metadata();
    let text = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
    Some(Camera {
        width,
        height,
        iso: m.exposure.iso.map(f64::from),
        f_number: m.exposure.f_number.map(f64::from),
        exposure_time: m.exposure.exposure_time,
        focal_length: m.exposure.focal_length.map(f64::from),
        lens_model: m.lens.model.clone(),
        camera_make: text(&m.make),
        camera_model: text(&m.model),
        date_time_original: m.capture_time.as_deref().and_then(exif_time),
        capture_time: m.capture_time.as_deref().and_then(crate::capture_time::CaptureTime::parse_metadata)
            .map(|time| time.with_gps_offset(m.gps.as_ref().and_then(|gps| gps.timestamp.as_deref()).and_then(crate::capture_time::utc_timestamp))),
        gps: m.gps.as_ref().and_then(|g| g.latitude.zip(g.longitude)).filter(|(a, b)| a.abs() <= 90.0 && b.abs() <= 180.0 && (*a, *b) != (0.0, 0.0)),
    })
}

/// `2026-09-28T19:00:00.123+02:00` as EXIF writes it: `2026:09:28 19:00:00`.
fn exif_time(iso: &str) -> Option<String> {
    let (date, time) = iso.get(..19)?.split_once('T')?;
    (date.len() == 10 && time.len() == 8).then(|| format!("{} {time}", date.replace('-', ":")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_times_are_written_as_exif_writes_them() {
        assert_eq!(exif_time("2026-09-28T19:00:00").as_deref(), Some("2026:09:28 19:00:00"));
        assert_eq!(exif_time("2026-09-28T19:00:00.250+02:00").as_deref(), Some("2026:09:28 19:00:00"));
        assert_eq!(exif_time("2026-09-28"), None);
    }

    #[test]
    fn raws_are_known_by_their_endings() {
        assert!(is_raw(Path::new("DSC_0750.NEF")) && is_raw(Path::new("a.cr3")) && is_raw(Path::new("x.RAF")));
        assert!(!is_raw(Path::new("photo.jpg")) && !is_raw(Path::new("NEF")));
    }

    /// A camera whose matrix is the identity sees XYZ itself, so its response to grey is the
    /// grey's XYZ: D65's gives about 6500 K, and a green tint of about 9.6, since daylight lies
    /// above the line of black body light (by 0.0032 in CIE 1960 uv; a Tint unit is 1/3000).
    #[test]
    fn as_shot_white_comes_from_the_multipliers_and_the_matrix() {
        let (x, z) = (0.950_47_f32, 1.088_83_f32);
        let wb = WhiteBalance::from_multipliers(1.0 / x, 1.0, 1.0 / z, 1.0).unwrap();
        let identity = vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let mut matrices = ColorMatrices::default();
        matrices.color = vec![ColorMatrix::new(flashraw::Illuminant::D65, 3, identity.clone()).unwrap()];
        let (kelvin, tint) = white_of(wb, &matrices).unwrap();
        assert!((kelvin - 6504.0).abs() < 60.0 && (tint - 9.6).abs() < 1.0, "{kelvin} K, tint {tint}");
        // Two identical matrices for two lights land on the same answer.
        matrices.color.push(ColorMatrix::new(flashraw::Illuminant::STANDARD_A, 3, identity).unwrap());
        let (both, _) = white_of(wb, &matrices).unwrap();
        assert!((both - kelvin).abs() < 1.0, "{both} against {kelvin}");
        // Without a colour matrix there is nothing to go on.
        assert_eq!(white_of(wb, &ColorMatrices::default()), None);
    }

    /// Shrinking averages blocks and keeps light above white and below black, which the
    /// `image` crate's resize would clip.
    #[test]
    fn shrinking_keeps_light_outside_zero_to_one() {
        // 4 × 2 pixels: the left half 2.0 and -0.5 in turn, the right half 0.25.
        let light: Vec<f32> = (0..8).flat_map(|i| if i % 4 < 2 { if i % 2 == 0 { [2.0; 3] } else { [-0.5; 3] } } else { [0.25; 3] }).collect();
        let (w, h, out) = shrink(&light, 4, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, vec![0.75, 0.75, 0.75, 0.25, 0.25, 0.25]);
        let (_, _, bright) = shrink(&[3.0; 12], 2, 2, 1);
        assert_eq!(bright, vec![3.0; 3]);
        let (_, _, scrubbed) = shrink(&[f32::NAN, 1.0, 1.0, 1.0, 1.0, 1.0], 2, 1, 1);
        assert_eq!(scrubbed, vec![0.5, 1.0, 1.0]);
    }

    /// Real RAW files from `$RAW_SAMPLES`: each decodes upright at the size asked for, as light
    /// that is a picture, with an As-shot white and the camera it came from; a thumbnail comes
    /// from the embedded JPEG. With `--nocapture` it says what it found and how long it took.
    #[test]
    #[ignore]
    fn real_raws_decode_to_light() {
        let folder = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES to a folder of RAW files"));
        let mut read = 0;
        let mut files: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).filter(|p| is_raw(p)).collect();
        files.sort();
        for path in files {
            let started = std::time::Instant::now();
            let decoded = decode(&path, Some(2560)).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let took = started.elapsed();
            let (w, h) = dimensions(&path).unwrap();
            let mean = decoded.linear.iter().sum::<f32>() / decoded.linear.len() as f32;
            let high = decoded.linear.iter().copied().fold(f32::MIN, f32::max);
            println!(
                "{}: {} × {} of {w} × {h} in {took:?}; As-shot {:.0} K, tint {:.1}; mean {mean:.3}, max {high:.2}; {:?}",
                name(&path),
                decoded.width,
                decoded.height,
                decoded.as_shot.0,
                decoded.as_shot.1,
                shot(&path).map(|s| (s.camera, s.lens))
            );
            assert_eq!(decoded.width.max(decoded.height), 2560.min(w.max(h)), "{}", name(&path));
            assert_eq!(decoded.width > decoded.height, w > h, "{} isn't upright", name(&path));
            assert!(mean > 0.01 && mean < 0.9, "{}: no picture, mean {mean}", name(&path));
            assert!((2000.0..12_000.0).contains(&decoded.as_shot.0), "{}: As-shot {:?}", name(&path), decoded.as_shot);
            assert!(camera(&path).is_some_and(|c| c.camera_model.is_some()), "{}", name(&path));
            let thumb = preview(&path, 400).unwrap();
            assert!(thumb.width.max(thumb.height) <= 400 && thumb.linear.is_none(), "{}", name(&path));
            assert_eq!(thumb.width > thumb.height, w > h, "{}: thumbnail isn't upright", name(&path));
            assert!(camera_reference(&path).is_some(), "{}", name(&path));
            read += 1;
        }
        assert!(read > 0, "no RAW files in {}", folder.display());
    }
}
