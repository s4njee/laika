//! Camera RAW files through the `rawler` crate, for where Core Image isn't there to read
//! them (a browser page: webasm/plan.md).
//!
//! What it gives is plainer than `raw.rs`'s. The photo is demosaiced and given the camera's
//! white balance and colour, as linear sRGB light. But the As-shot white is not worked out
//! as a temperature, so the photo is not told apart as a RAW: its Temp and Tint are
//! relative, as a JPEG's are. Nor is there a camera rendering to match, or a word on the
//! lens corrections a camera wrote into the file.

use image::DynamicImage;
use image::metadata::Orientation;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::rawsource::RawSource;

use super::SourceImage;

/// Whether a file of this name is a camera RAW that can be read here, going by its ending.
pub fn is_raw(name: &str) -> bool {
    let Some((_, ending)) = name.rsplit_once('.') else { return false };
    rawler::decoders::supported_extensions().iter().any(|known| known.eq_ignore_ascii_case(ending))
}

/// Decode a RAW file's bytes with its long edge at most `max_edge` pixels (`None` for full
/// size): the picture, and the size in pixels it has at full size.
pub fn decode(bytes: &[u8], max_edge: Option<u32>) -> Result<(SourceImage, (u32, u32)), String> {
    let raw = rawler::decode(&RawSource::new_from_slice(bytes), &Default::default()).map_err(|e| format!("this RAW can't be read ({e})"))?;
    // Everything the crate does to a RAW but the last step, the sRGB tone curve: the
    // pipeline here starts from light.
    let mut develop = RawDevelop::default();
    develop.steps.retain(|step| *step != ProcessingStep::SRgb);
    let light = match develop.develop_intermediate(&raw).map_err(|e| format!("this RAW can't be developed ({e})"))? {
        Intermediate::ThreeColor(pixels) => {
            let size = pixels.dim();
            image::Rgb32FImage::from_raw(size.w as u32, size.h as u32, pixels.flatten())
        }
        Intermediate::Monochrome(pixels) => {
            let size = pixels.dim();
            image::Rgb32FImage::from_raw(size.w as u32, size.h as u32, pixels.data.iter().flat_map(|v| [*v; 3]).collect())
        }
        Intermediate::FourColor(_) => return Err("this camera's four-colour RAW can't be read here".into()),
    }
    .ok_or("the RAW decoder gave a picture of the wrong size")?;
    let mut picture = DynamicImage::ImageRgb32F(light);
    picture.apply_orientation(Orientation::from_exif(raw.orientation.to_u16() as u8).unwrap_or(Orientation::NoTransforms));
    let full = (picture.width(), picture.height());
    let max_edge = max_edge.unwrap_or(u32::MAX);
    let scaled = if full.0.max(full.1) > max_edge { picture.resize(max_edge, max_edge, image::imageops::FilterType::Triangle) } else { picture };
    let pixels = scaled.to_rgb32f();
    let (w, h) = pixels.dimensions();
    let linear: Vec<f32> = pixels.into_raw().into_iter().map(|v| if v.is_finite() { v } else { 0.0 }).collect();
    let shot = super::exif::read(bytes).and_then(|shot| shot.info()).map(std::sync::Arc::new);
    Ok((SourceImage::from_wide(w, h, linear).at_scale(w as f32 / full.0.max(1) as f32).with_shot(shot), full))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raws_are_known_by_their_endings() {
        assert!(is_raw("IMG_5443.NEF") && is_raw("dsc.arw") && is_raw("a.b.dng") && is_raw("x.CR3"));
        assert!(!is_raw("photo.jpg") && !is_raw("NEF") && !is_raw("notes.txt"));
    }

    /// Real RAW files from `$RAW_SAMPLES` (and see `$RAW_OUT` below): each comes out upright at the size asked for, as
    /// light that is a picture (neither black nor blown out, with some of it past what 8
    /// bits hold), knowing its full size and the camera it came from.
    #[test]
    #[ignore]
    fn real_raws_decode_to_light() {
        let folder = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES to a folder of RAW files"));
        let mut read = 0;
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_raw(&name) {
                continue;
            }
            let bytes = std::fs::read(entry.path()).unwrap();
            let started = std::time::Instant::now();
            let (source, full) = decode(&bytes, Some(2560)).unwrap_or_else(|e| panic!("{name}: {e}"));
            let light = source.linear.as_ref().expect("a RAW's light");
            let mean = light.iter().sum::<f32>() / light.len() as f32;
            let (low, high) = light.iter().fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(*v), high.max(*v)));
            println!(
                "{name}: {} × {} of {} × {} in {:?}; light {low:.3} to {high:.3}, mean {mean:.3}; {:?}",
                source.width,
                source.height,
                full.0,
                full.1,
                started.elapsed(),
                source.shot.as_ref().map(|shot| (shot.camera.clone(), shot.lens.clone()))
            );
            // For looking at: with `$RAW_OUT` a folder, what was decoded is written there.
            if let Some(out) = std::env::var_os("RAW_OUT") {
                let picture = image::RgbImage::from_raw(source.width, source.height, source.rgb.clone()).unwrap();
                picture.save(std::path::Path::new(&out).join(format!("{name}.png"))).unwrap();
            }
            assert_eq!(source.width.max(source.height), 2560, "{name}");
            assert!(full.0.max(full.1) > 2560 && (source.scale - 2560.0 / full.0.max(full.1) as f32).abs() < 1e-4, "{name}: {full:?}, scale {}", source.scale);
            assert!(mean > 0.01 && mean < 0.9 && high > 0.5, "{name}: no picture in light from {low} to {high}, mean {mean}");
            assert!(source.as_shot.is_none() && source.shot.is_some(), "{name}");
            read += 1;
        }
        assert!(read > 0, "no RAW files in {}", folder.display());
    }
}
