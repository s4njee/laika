//! The colour grade against Lightroom's (L19).
//!
//! `tests/fixtures/lightroom-grade` holds Lightroom Classic's rendering (Camera Raw 18.7) of a test
//! chart under fifteen grades, one PNG per grade with one row per colour band of the chart. The test here
//! develops the same chart with the same grades and checks how far apart the two are.
//!
//! To make the fixtures again (after a change to the cases, or for a newer Lightroom):
//!
//! 1. `GRADE_REFERENCE=<folder> cargo test write_grade_reference -- --ignored` writes the chart
//!    once per case into `<folder>/in`, each TIFF carrying that case's grade as Camera Raw XMP.
//! 2. Import `<folder>/in` into Lightroom (Add), select all, Metadata › Read Metadata from
//!    Files, and export at full size as 8-bit sRGB TIFF with no sharpening into `<folder>/out`
//!    under the same file names.
//! 3. `GRADE_REFERENCE=<folder> cargo test update_grade_fixtures -- --ignored` turns the
//!    exports into the fixtures.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::imaging::grading::{Part, Zone};
use crate::imaging::{DEFAULT_WHITE, Param, Prepared, Settings, SourceImage, develop};

const WIDTH: u32 = 512;
const BAND: u32 = 48;

/// The chart: a grey ramp, then ramps of a few colours a photo has (skin, sky, foliage, a
/// saturated red), dark to light.
fn chart() -> image::RgbImage {
    let tints: [[f32; 3]; 5] = [[1.0, 1.0, 1.0], [1.0, 0.78, 0.66], [0.55, 0.72, 1.0], [0.55, 0.8, 0.45], [1.0, 0.3, 0.25]];
    image::RgbImage::from_fn(WIDTH, BAND * tints.len() as u32, |x, y| {
        let level = x as f32 / (WIDTH - 1) as f32;
        let tint = tints[(y / BAND) as usize];
        image::Rgb(tint.map(|c| (c * level * 255.0).round() as u8))
    })
}

/// The grades compared: each zone's colour and luminance on its own, then Blending and Balance.
fn cases() -> Vec<(&'static str, Settings)> {
    let grade = |values: &[(Zone, Part, f32)]| {
        let pairs: Vec<(Param, f32)> = values.iter().map(|&(zone, part, v)| (Param::Grade(zone, part), v)).collect();
        Settings::default().with(&pairs)
    };
    let split = grade(&[
        (Zone::Shadows, Part::Hue, 230.0),
        (Zone::Shadows, Part::Saturation, 60.0),
        (Zone::Highlights, Part::Hue, 40.0),
        (Zone::Highlights, Part::Saturation, 60.0),
    ]);
    vec![
        ("base", Settings::default()),
        ("shadows-blue", grade(&[(Zone::Shadows, Part::Hue, 230.0), (Zone::Shadows, Part::Saturation, 60.0)])),
        ("shadows-blue-full", grade(&[(Zone::Shadows, Part::Hue, 230.0), (Zone::Shadows, Part::Saturation, 100.0)])),
        ("highlights-orange", grade(&[(Zone::Highlights, Part::Hue, 40.0), (Zone::Highlights, Part::Saturation, 60.0)])),
        ("midtones-green", grade(&[(Zone::Midtones, Part::Hue, 120.0), (Zone::Midtones, Part::Saturation, 60.0)])),
        ("global-red", grade(&[(Zone::Global, Part::Hue, 0.0), (Zone::Global, Part::Saturation, 60.0)])),
        ("shadows-lighter", grade(&[(Zone::Shadows, Part::Luminance, 60.0)])),
        ("midtones-darker", grade(&[(Zone::Midtones, Part::Luminance, -60.0)])),
        ("highlights-lighter", grade(&[(Zone::Highlights, Part::Luminance, 60.0)])),
        ("global-darker", grade(&[(Zone::Global, Part::Luminance, -60.0)])),
        ("split", split),
        ("split-blending-0", split.with(&[(Param::GradeBlending, 0.0)])),
        ("split-blending-100", split.with(&[(Param::GradeBlending, 100.0)])),
        ("split-balance-minus", split.with(&[(Param::GradeBalance, -60.0)])),
        ("split-balance-plus", split.with(&[(Param::GradeBalance, 60.0)])),
    ]
}

fn folder() -> PathBuf {
    PathBuf::from(std::env::var("GRADE_REFERENCE").expect("set GRADE_REFERENCE to a folder"))
}

#[test]
#[ignore]
fn write_grade_reference() {
    let input = folder().join("in");
    std::fs::create_dir_all(&input).unwrap();
    std::fs::create_dir_all(folder().join("out")).unwrap();
    let png = input.join("chart.png");
    chart().save(&png).unwrap();
    for (name, settings) in cases() {
        let tiff = input.join(format!("{name}.tif"));
        let made = std::process::Command::new("sips").args(["-s", "format", "tiff"]).arg(&png).arg("--out").arg(&tiff).output().unwrap();
        assert!(made.status.success(), "sips: {}", String::from_utf8_lossy(&made.stderr));
        // A file with no settings gets none written, which is what the base case wants.
        let managed = crate::metadata::Managed { settings, aspect: WIDTH as f32 / (BAND * 5) as f32, ..Default::default() };
        crate::metadata::write(&tiff, &managed, None).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    std::fs::remove_file(png).unwrap();
    println!("wrote {} cases to {}", cases().len(), input.display());
}

/// The chart with one row per band: the grade works pixel by pixel, so a row stands for a band.
fn chart_rows() -> SourceImage {
    let chart = chart();
    let mut rgb = Vec::new();
    for band in 0..5 {
        for x in 0..WIDTH {
            rgb.extend_from_slice(&chart.get_pixel(x, band * BAND).0);
        }
    }
    SourceImage { width: WIDTH, height: 5, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lightroom-grade")
}

/// How far Laika's rendering of a case is from Lightroom's, in levels of 255: the mean
/// over every channel of every pixel, and the largest.
fn difference(name: &str, settings: &Settings, source: &Arc<SourceImage>) -> (f64, u8) {
    let ours = develop(&Prepared::new(source.clone()), settings, DEFAULT_WHITE);
    let path = fixtures().join(format!("{name}.png"));
    let theirs = image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).to_rgb8();
    assert_eq!((theirs.width(), theirs.height()), (ours.width, ours.height), "{name}");
    let (mut sum, mut max) = (0u64, 0u8);
    for (a, b) in ours.bgra.chunks_exact(4).zip(theirs.as_raw().chunks_exact(3)) {
        for c in 0..3 {
            let d = a[2 - c].abs_diff(b[c]);
            sum += d as u64;
            max = max.max(d);
        }
    }
    (sum as f64 / (ours.width * ours.height * 3) as f64, max)
}

/// The backlog's check, with the tolerance stated: across the fifteen grades, Laika's
/// rendering of the chart is within 3 levels of 255 of Lightroom's on average (about 1%), and
/// no grade is more than 5 levels off on average. An ungraded chart is the same to a level.
#[test]
fn the_grade_matches_lightroom_within_the_stated_tolerance() {
    let source = Arc::new(chart_rows());
    let mut means = Vec::new();
    for (name, settings) in cases() {
        let (mean, max) = difference(name, &settings, &source);
        println!("{name:22} mean {mean:5.2}  max {max:3}");
        if name == "base" {
            assert!(mean < 0.1 && max <= 1, "an ungraded chart differs: mean {mean}, max {max}");
        } else {
            assert!(mean < 5.0, "{name} is {mean:.2} levels from Lightroom on average");
            means.push(mean);
        }
    }
    let average = means.iter().sum::<f64>() / means.len() as f64;
    println!("average {average:.2} levels of 255 over {} grades", means.len());
    assert!(average < 3.0, "the grades are {average:.2} levels from Lightroom on average");
}

/// Step 3 above: Lightroom's exports in `<folder>/out` become the fixtures. Each band of an
/// export is one colour's ramp repeated down the band (but for a level of dither), so its
/// median row stands for it.
#[test]
#[ignore]
fn update_grade_fixtures() {
    let output = folder().join("out");
    std::fs::create_dir_all(fixtures()).unwrap();
    for (name, _) in cases() {
        let Some(path) = ["tif", "tiff", "png"].iter().map(|ext| output.join(format!("{name}.{ext}"))).find(|p| p.exists()) else {
            panic!("no Lightroom rendering of {name} in {}", output.display());
        };
        let export = crate::imaging::macos::decode(&path, None).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!((export.width, export.height), (WIDTH, BAND * 5), "{name}: export at full size");
        let rows = image::RgbImage::from_fn(WIDTH, 5, |x, band| {
            let mut channels = [0u8; 3];
            for (c, channel) in channels.iter_mut().enumerate() {
                let mut column: Vec<u8> =
                    (0..BAND).map(|y| export.rgb[(((band * BAND + y) * WIDTH + x) * 3) as usize + c]).collect();
                column.sort_unstable();
                *channel = column[column.len() / 2];
            }
            image::Rgb(channels)
        });
        rows.save(fixtures().join(format!("{name}.png"))).unwrap();
    }
    println!("wrote {} fixtures to {}", cases().len(), fixtures().display());
}
