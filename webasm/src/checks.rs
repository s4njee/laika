//! The settings the page compares and times the two develops on: each stage of the pipeline
//! alone, then several together. They follow the test set in `src/imaging/gpu.rs`, which only
//! exists in the Mac app's test build.

use crate::imaging::grading::{Part, Zone};
use crate::imaging::mixer::{Band, Mix};
use crate::imaging::{Param, Settings};

fn with(values: &[(Param, f32)]) -> Settings {
    Settings::default().with(values)
}

pub fn cases() -> Vec<(&'static str, Settings)> {
    let mut cases = vec![
        ("default", Settings::default()),
        ("white balance and exposure", with(&[(Param::Temp, 35.0), (Param::Tint, -20.0), (Param::Exposure, 0.85)])),
        ("exposure down", with(&[(Param::Exposure, -1.6)])),
        ("tone", with(&[(Param::Contrast, 45.0), (Param::Highlights, -70.0), (Param::Shadows, 60.0), (Param::Whites, 30.0), (Param::Blacks, -35.0)])),
        ("presence", with(&[(Param::Texture, 55.0), (Param::Clarity, 60.0), (Param::Dehaze, 40.0), (Param::Vibrance, 45.0), (Param::Saturation, 20.0)])),
        ("haze", with(&[(Param::Dehaze, -50.0), (Param::Clarity, -40.0), (Param::Saturation, -30.0)])),
        ("parametric curve", with(&[(Param::CurveHighlights, -30.0), (Param::CurveLights, 25.0), (Param::CurveDarks, -20.0), (Param::CurveShadows, 15.0)])),
        (
            "mixer",
            with(&[
                (Param::Mix(Mix::Hue, Band::Red), 60.0),
                (Param::Mix(Mix::Hue, Band::Blue), -45.0),
                (Param::Mix(Mix::Saturation, Band::Orange), 50.0),
                (Param::Mix(Mix::Saturation, Band::Green), -60.0),
                (Param::Mix(Mix::Luminance, Band::Blue), -55.0),
                (Param::Mix(Mix::Luminance, Band::Yellow), 40.0),
            ]),
        ),
        (
            "grade",
            with(&[
                (Param::Grade(Zone::Shadows, Part::Hue), 220.0),
                (Param::Grade(Zone::Shadows, Part::Saturation), 45.0),
                (Param::Grade(Zone::Highlights, Part::Hue), 40.0),
                (Param::Grade(Zone::Highlights, Part::Saturation), 55.0),
                (Param::Grade(Zone::Midtones, Part::Luminance), 20.0),
                (Param::GradeBalance, -30.0),
            ]),
        ),
        ("calibration", with(&[(Param::CalRedHue, 60.0), (Param::CalGreenSaturation, -40.0), (Param::CalBlueHue, -50.0), (Param::CalShadowTint, 45.0)])),
        ("detail", with(&[(Param::SharpenAmount, 90.0), (Param::SharpenMasking, 30.0), (Param::NoiseLuminance, 40.0), (Param::NoiseColor, 50.0)])),
        ("lens vignetting and defringe", with(&[(Param::LensVignetting, 60.0), (Param::LensVignettingMidpoint, 30.0), (Param::DefringePurple, 12.0), (Param::DefringeGreen, 8.0)])),
        ("vignette", with(&[(Param::Vignette, -60.0), (Param::VignetteMidpoint, 35.0), (Param::VignetteRoundness, -40.0), (Param::VignetteFeather, 70.0)])),
        ("grain", with(&[(Param::GrainAmount, 55.0), (Param::GrainSize, 40.0), (Param::GrainRoughness, 70.0)])),
        ("distortion", with(&[(Param::LensDistortion, 45.0)])),
        (
            "transform",
            with(&[(Param::PerspVertical, -35.0), (Param::PerspHorizontal, 15.0), (Param::PerspRotate, 3.5), (Param::PerspScale, 92.0), (Param::PerspAspect, 15.0)]),
        ),
    ];
    let mut bw = with(&[(Param::Mix(Mix::Grey, Band::Red), 50.0), (Param::Mix(Mix::Grey, Band::Blue), -70.0), (Param::Contrast, 20.0)]);
    bw.bw = true;
    cases.push(("black & white mix", bw));
    cases.push(("many stages", busy()));
    cases
}

/// A photo that has been worked on: tone, presence, a curve, the mixer, a grade and a vignette.
pub fn busy() -> Settings {
    with(&[
        (Param::Exposure, 0.4),
        (Param::Contrast, 25.0),
        (Param::Highlights, -50.0),
        (Param::Shadows, 40.0),
        (Param::Texture, 30.0),
        (Param::Clarity, 25.0),
        (Param::Dehaze, 15.0),
        (Param::Vibrance, 30.0),
        (Param::CurveLights, 15.0),
        (Param::CurveDarks, -10.0),
        (Param::Mix(Mix::Saturation, Band::Blue), 30.0),
        (Param::Mix(Mix::Luminance, Band::Orange), 15.0),
        (Param::Grade(Zone::Shadows, Part::Hue), 220.0),
        (Param::Grade(Zone::Shadows, Part::Saturation), 25.0),
        (Param::Vignette, -30.0),
    ])
}
