//! Develop settings and the pixel pipeline that applies them.
//!
//! White balance and exposure work in linear light; tone, presence and effects work on display
//! values, with tone edits applied to luminance and carried back to colour by ratio.
//!
//! Display values follow the sRGB tone curve but are not held to sRGB's range (L29). A colour
//! outside sRGB has a channel below zero, as light and as a display value (the curve is
//! mirrored there), and every stage leaves it below zero: only the last step, which writes the
//! pixel in the colour space it is going to ([`Target`]), cuts off what that space can't hold.
//! For sRGB that step is the clamp to 0..1 the pipeline always ended with.

use super::color::{DEFAULT_WHITE, target_kelvin, white_balance_matrix};
use super::curve::{CurveLut, ToneCurve};
use super::detail::{self, DetailSettings};
use super::geometry::{Crop, Warp};
use super::grading::{self, Grade, Part, Zone};
use super::calibration::Calibration;
use super::effects::{EffectsSettings, Grain, Vignette};
use super::profile::Lut3;
use super::lens::{Defringe, LensGain, LensSettings, TransformSettings};
use super::masks::{Field, Local, MaskSet};
use super::mixer::{self, Band, Mix, Mixer};
use super::space::Target;
use super::{Prepared, SourceImage, blur, fine_radius, luma, par_rows};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Param {
    Temp,
    Tint,
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Whites,
    Blacks,
    /// The tone curve's parametric regions.
    CurveHighlights,
    CurveLights,
    CurveDarks,
    CurveShadows,
    Texture,
    Clarity,
    Dehaze,
    Vibrance,
    Saturation,
    Vignette,
    /// The colour mixer and the black & white mix: one value for each colour band.
    Mix(Mix, Band),
    /// Colour grading: a hue, saturation and luminance for each zone, and how the zones meet.
    Grade(Zone, Part),
    GradeBlending,
    GradeBalance,
    /// Capture sharpening.
    SharpenAmount,
    SharpenRadius,
    SharpenDetail,
    SharpenMasking,
    /// Luminance noise reduction, and how much detail and contrast it keeps.
    NoiseLuminance,
    NoiseLuminanceDetail,
    NoiseLuminanceContrast,
    /// Colour noise reduction, how much colour detail it keeps and how far it smooths.
    NoiseColor,
    NoiseColorDetail,
    NoiseColorSmoothness,
    /// Lens corrections: how much of the profile's distortion and vignetting correction to
    /// apply (100 is all of it), then the manual ones.
    LensProfileDistortion,
    LensProfileVignetting,
    LensDistortion,
    LensVignetting,
    LensVignettingMidpoint,
    DefringePurple,
    DefringeGreen,
    /// Transform: perspective by hand, on top of Upright.
    PerspVertical,
    PerspHorizontal,
    PerspRotate,
    PerspAspect,
    PerspScale,
    PerspX,
    PerspY,
    /// How much of the profile's look to apply: 100 is as made.
    ProfileAmount,
    /// The post-crop vignette's shape (its amount is `Vignette`).
    VignetteMidpoint,
    VignetteRoundness,
    VignetteFeather,
    VignetteHighlights,
    GrainAmount,
    GrainSize,
    GrainRoughness,
    /// Calibration: a tint for the shadows, and where the three primaries sit.
    CalShadowTint,
    CalRedHue,
    CalRedSaturation,
    CalGreenHue,
    CalGreenSaturation,
    CalBlueHue,
    CalBlueSaturation,
}

/// How many sliders aren't part of the mixer or the grade.
const PLAIN_COUNT: usize = 18;
/// Where the grade's parameters start, after the mixer's 32.
const GRADE_START: usize = PLAIN_COUNT + 32;
/// Where the Detail panel's ten parameters start, after the grade's 14.
const DETAIL_START: usize = GRADE_START + 14;
/// Where the Lens corrections panel's seven and Transform's seven start.
const LENS_START: usize = DETAIL_START + 10;
/// Where the profile's amount, the effects' seven and calibration's seven start.
const LOOK_START: usize = LENS_START + 14;
/// Every parameter.
const COUNT: usize = LOOK_START + 15;

impl Param {
    /// Every parameter: the plain ones, then the mixer's (hue, saturation, luminance and grey,
    /// each Red to Magenta), then the grade's (each zone's hue, saturation and luminance, then
    /// Blending and Balance).
    pub const ALL: [Param; COUNT] = {
        let mut all = [Param::Temp; COUNT];
        let mut i = 0;
        while i < PLAIN_COUNT {
            all[i] = Param::PLAIN[i];
            i += 1;
        }
        while i < GRADE_START {
            all[i] = Param::Mix(Mix::ALL[(i - PLAIN_COUNT) / 8], Band::ALL[(i - PLAIN_COUNT) % 8]);
            i += 1;
        }
        while i < GRADE_START + 12 {
            all[i] = Param::Grade(Zone::ALL[(i - GRADE_START) / 3], Part::ALL[(i - GRADE_START) % 3]);
            i += 1;
        }
        all[GRADE_START + 12] = Param::GradeBlending;
        all[GRADE_START + 13] = Param::GradeBalance;
        let mut i = 0;
        while i < 10 {
            all[DETAIL_START + i] = Param::DETAIL[i];
            i += 1;
        }
        let mut i = 0;
        while i < 7 {
            all[LENS_START + i] = Param::LENS[i];
            all[LENS_START + 7 + i] = Param::TRANSFORM[i];
            i += 1;
        }
        all[LOOK_START] = Param::ProfileAmount;
        let mut i = 0;
        while i < 4 {
            all[LOOK_START + 1 + i] = Param::VIGNETTE[1 + i];
            i += 1;
        }
        let mut i = 0;
        while i < 3 {
            all[LOOK_START + 5 + i] = Param::GRAIN[i];
            i += 1;
        }
        let mut i = 0;
        while i < 7 {
            all[LOOK_START + 8 + i] = Param::CALIBRATION[i];
            i += 1;
        }
        all
    };
    /// The post-crop vignette: its amount, then its shape.
    pub const VIGNETTE: [Param; 5] = [
        Param::Vignette,
        Param::VignetteMidpoint,
        Param::VignetteRoundness,
        Param::VignetteFeather,
        Param::VignetteHighlights,
    ];
    pub const GRAIN: [Param; 3] = [Param::GrainAmount, Param::GrainSize, Param::GrainRoughness];
    /// The Calibration panel's sliders, in the order it lists them.
    pub const CALIBRATION: [Param; 7] = [
        Param::CalShadowTint,
        Param::CalRedHue,
        Param::CalRedSaturation,
        Param::CalGreenHue,
        Param::CalGreenSaturation,
        Param::CalBlueHue,
        Param::CalBlueSaturation,
    ];
    /// The Lens corrections panel's sliders.
    pub const LENS: [Param; 7] = [
        Param::LensProfileDistortion,
        Param::LensProfileVignetting,
        Param::LensDistortion,
        Param::LensVignetting,
        Param::LensVignettingMidpoint,
        Param::DefringePurple,
        Param::DefringeGreen,
    ];
    /// The Transform panel's sliders, in the order it lists them.
    pub const TRANSFORM: [Param; 7] = [
        Param::PerspVertical,
        Param::PerspHorizontal,
        Param::PerspRotate,
        Param::PerspAspect,
        Param::PerspScale,
        Param::PerspX,
        Param::PerspY,
    ];
    /// Sharpening and noise reduction, in the order the Detail panel lists them.
    pub const DETAIL: [Param; 10] = [
        Param::SharpenAmount,
        Param::SharpenRadius,
        Param::SharpenDetail,
        Param::SharpenMasking,
        Param::NoiseLuminance,
        Param::NoiseLuminanceDetail,
        Param::NoiseLuminanceContrast,
        Param::NoiseColor,
        Param::NoiseColorDetail,
        Param::NoiseColorSmoothness,
    ];
    /// Colour grading's 14 values.
    pub const GRADE: [Param; 14] = {
        let mut out = [Param::Temp; 14];
        let mut i = 0;
        while i < 14 {
            out[i] = Param::ALL[GRADE_START + i];
            i += 1;
        }
        out
    };
    /// The colour mixer's 24 values and the black & white mix's 8.
    pub const COLOUR_MIX: [Param; 24] = {
        let mut out = [Param::Temp; 24];
        let mut i = 0;
        while i < 24 {
            out[i] = Param::ALL[PLAIN_COUNT + i];
            i += 1;
        }
        out
    };
    pub const GREY_MIX: [Param; 8] = {
        let mut out = [Param::Temp; 8];
        let mut i = 0;
        while i < 8 {
            out[i] = Param::ALL[PLAIN_COUNT + 24 + i];
            i += 1;
        }
        out
    };
    const PLAIN: [Param; PLAIN_COUNT] = [
        Param::Temp,
        Param::Tint,
        Param::Exposure,
        Param::Contrast,
        Param::Highlights,
        Param::Shadows,
        Param::Whites,
        Param::Blacks,
        Param::CurveHighlights,
        Param::CurveLights,
        Param::CurveDarks,
        Param::CurveShadows,
        Param::Texture,
        Param::Clarity,
        Param::Dehaze,
        Param::Vibrance,
        Param::Saturation,
        Param::Vignette,
    ];
    pub const WHITE_BALANCE: [Param; 2] = [Param::Temp, Param::Tint];
    pub const TONE: [Param; 6] = [
        Param::Exposure,
        Param::Contrast,
        Param::Highlights,
        Param::Shadows,
        Param::Whites,
        Param::Blacks,
    ];
    pub const PRESENCE: [Param; 5] =
        [Param::Texture, Param::Clarity, Param::Dehaze, Param::Vibrance, Param::Saturation];
    /// The tone curve's parametric regions, in the order the panel lists them.
    pub const CURVE: [Param; 4] =
        [Param::CurveHighlights, Param::CurveLights, Param::CurveDarks, Param::CurveShadows];

    fn index(self) -> usize {
        match self {
            Param::Temp => 0,
            Param::Tint => 1,
            Param::Exposure => 2,
            Param::Contrast => 3,
            Param::Highlights => 4,
            Param::Shadows => 5,
            Param::Whites => 6,
            Param::Blacks => 7,
            Param::CurveHighlights => 8,
            Param::CurveLights => 9,
            Param::CurveDarks => 10,
            Param::CurveShadows => 11,
            Param::Texture => 12,
            Param::Clarity => 13,
            Param::Dehaze => 14,
            Param::Vibrance => 15,
            Param::Saturation => 16,
            Param::Vignette => 17,
            Param::Mix(mix, band) => PLAIN_COUNT + mix as usize * 8 + band as usize,
            Param::Grade(zone, part) => GRADE_START + zone as usize * 3 + part as usize,
            Param::GradeBlending => GRADE_START + 12,
            Param::GradeBalance => GRADE_START + 13,
            Param::SharpenAmount => DETAIL_START,
            Param::SharpenRadius => DETAIL_START + 1,
            Param::SharpenDetail => DETAIL_START + 2,
            Param::SharpenMasking => DETAIL_START + 3,
            Param::NoiseLuminance => DETAIL_START + 4,
            Param::NoiseLuminanceDetail => DETAIL_START + 5,
            Param::NoiseLuminanceContrast => DETAIL_START + 6,
            Param::NoiseColor => DETAIL_START + 7,
            Param::NoiseColorDetail => DETAIL_START + 8,
            Param::NoiseColorSmoothness => DETAIL_START + 9,
            Param::LensProfileDistortion => LENS_START,
            Param::LensProfileVignetting => LENS_START + 1,
            Param::LensDistortion => LENS_START + 2,
            Param::LensVignetting => LENS_START + 3,
            Param::LensVignettingMidpoint => LENS_START + 4,
            Param::DefringePurple => LENS_START + 5,
            Param::DefringeGreen => LENS_START + 6,
            Param::PerspVertical => LENS_START + 7,
            Param::PerspHorizontal => LENS_START + 8,
            Param::PerspRotate => LENS_START + 9,
            Param::PerspAspect => LENS_START + 10,
            Param::PerspScale => LENS_START + 11,
            Param::PerspX => LENS_START + 12,
            Param::PerspY => LENS_START + 13,
            Param::ProfileAmount => LOOK_START,
            Param::VignetteMidpoint => LOOK_START + 1,
            Param::VignetteRoundness => LOOK_START + 2,
            Param::VignetteFeather => LOOK_START + 3,
            Param::VignetteHighlights => LOOK_START + 4,
            Param::GrainAmount => LOOK_START + 5,
            Param::GrainSize => LOOK_START + 6,
            Param::GrainRoughness => LOOK_START + 7,
            Param::CalShadowTint => LOOK_START + 8,
            Param::CalRedHue => LOOK_START + 9,
            Param::CalRedSaturation => LOOK_START + 10,
            Param::CalGreenHue => LOOK_START + 11,
            Param::CalGreenSaturation => LOOK_START + 12,
            Param::CalBlueHue => LOOK_START + 13,
            Param::CalBlueSaturation => LOOK_START + 14,
        }
    }

    /// The stable name used when settings are stored, e.g. in the catalog database.
    pub fn key(self) -> &'static str {
        match self {
            Param::Temp => "temp",
            Param::Tint => "tint",
            Param::Exposure => "exposure",
            Param::Contrast => "contrast",
            Param::Highlights => "highlights",
            Param::Shadows => "shadows",
            Param::Whites => "whites",
            Param::Blacks => "blacks",
            Param::Texture => "texture",
            Param::Clarity => "clarity",
            Param::Dehaze => "dehaze",
            Param::Vibrance => "vibrance",
            Param::Saturation => "saturation",
            Param::Vignette => "vignette",
            Param::CurveHighlights => "curve_highlights",
            Param::CurveLights => "curve_lights",
            Param::CurveDarks => "curve_darks",
            Param::CurveShadows => "curve_shadows",
            Param::Mix(mix, band) => mixer::key(mix, band),
            Param::Grade(zone, part) => grading::key(zone, part),
            Param::GradeBlending => "grade_blending",
            Param::GradeBalance => "grade_balance",
            Param::SharpenAmount => "sharpen_amount",
            Param::SharpenRadius => "sharpen_radius",
            Param::SharpenDetail => "sharpen_detail",
            Param::SharpenMasking => "sharpen_masking",
            Param::NoiseLuminance => "noise_luminance",
            Param::NoiseLuminanceDetail => "noise_luminance_detail",
            Param::NoiseLuminanceContrast => "noise_luminance_contrast",
            Param::NoiseColor => "noise_color",
            Param::NoiseColorDetail => "noise_color_detail",
            Param::NoiseColorSmoothness => "noise_color_smoothness",
            Param::LensProfileDistortion => "lens_profile_distortion",
            Param::LensProfileVignetting => "lens_profile_vignetting",
            Param::LensDistortion => "lens_distortion",
            Param::LensVignetting => "lens_vignetting",
            Param::LensVignettingMidpoint => "lens_vignetting_midpoint",
            Param::DefringePurple => "defringe_purple",
            Param::DefringeGreen => "defringe_green",
            Param::PerspVertical => "transform_vertical",
            Param::PerspHorizontal => "transform_horizontal",
            Param::PerspRotate => "transform_rotate",
            Param::PerspAspect => "transform_aspect",
            Param::PerspScale => "transform_scale",
            Param::PerspX => "transform_x",
            Param::PerspY => "transform_y",
            Param::ProfileAmount => "profile_amount",
            Param::VignetteMidpoint => "vignette_midpoint",
            Param::VignetteRoundness => "vignette_roundness",
            Param::VignetteFeather => "vignette_feather",
            Param::VignetteHighlights => "vignette_highlights",
            Param::GrainAmount => "grain_amount",
            Param::GrainSize => "grain_size",
            Param::GrainRoughness => "grain_roughness",
            Param::CalShadowTint => "calibration_shadow_tint",
            Param::CalRedHue => "calibration_red_hue",
            Param::CalRedSaturation => "calibration_red_saturation",
            Param::CalGreenHue => "calibration_green_hue",
            Param::CalGreenSaturation => "calibration_green_saturation",
            Param::CalBlueHue => "calibration_blue_hue",
            Param::CalBlueSaturation => "calibration_blue_saturation",
        }
    }

    /// The slider label.
    pub fn label(self) -> &'static str {
        match self {
            Param::Temp => "Temp",
            Param::Tint => "Tint",
            Param::Exposure => "Exposure",
            Param::Contrast => "Contrast",
            Param::Highlights => "Highlights",
            Param::Shadows => "Shadows",
            Param::Whites => "Whites",
            Param::Blacks => "Blacks",
            Param::Texture => "Texture",
            Param::Clarity => "Clarity",
            Param::Dehaze => "Dehaze",
            Param::Vibrance => "Vibrance",
            Param::Saturation => "Saturation",
            Param::Vignette => "Amount",
            Param::CurveHighlights => "Highlights",
            Param::CurveLights => "Lights",
            Param::CurveDarks => "Darks",
            Param::CurveShadows => "Shadows",
            Param::Mix(_, band) => band.label(),
            Param::Grade(_, part) => part.label(),
            Param::GradeBlending => "Blending",
            Param::GradeBalance => "Balance",
            Param::SharpenAmount => "Amount",
            Param::SharpenRadius => "Radius",
            Param::SharpenDetail | Param::NoiseLuminanceDetail | Param::NoiseColorDetail => "Detail",
            Param::SharpenMasking => "Masking",
            Param::NoiseLuminance => "Luminance",
            Param::NoiseLuminanceContrast => "Contrast",
            Param::NoiseColor => "Color",
            Param::NoiseColorSmoothness => "Smoothness",
            Param::LensProfileDistortion | Param::LensDistortion => "Distortion",
            Param::LensProfileVignetting | Param::LensVignetting => "Vignetting",
            Param::LensVignettingMidpoint => "Midpoint",
            Param::DefringePurple => "Purple",
            Param::DefringeGreen => "Green",
            Param::PerspVertical => "Vertical",
            Param::PerspHorizontal => "Horizontal",
            Param::PerspRotate => "Rotate",
            Param::PerspAspect => "Aspect",
            Param::PerspScale => "Scale",
            Param::PerspX => "X offset",
            Param::PerspY => "Y offset",
            Param::ProfileAmount | Param::GrainAmount => "Amount",
            Param::VignetteMidpoint => "Midpoint",
            Param::VignetteRoundness => "Roundness",
            Param::VignetteFeather => "Feather",
            Param::VignetteHighlights => "Highlights",
            Param::GrainSize => "Size",
            Param::GrainRoughness => "Roughness",
            Param::CalShadowTint => "Tint",
            Param::CalRedHue | Param::CalGreenHue | Param::CalBlueHue => "Hue",
            Param::CalRedSaturation | Param::CalGreenSaturation | Param::CalBlueSaturation => "Saturation",
        }
    }

    /// The name used in the History panel, where "Amount" alone would be ambiguous.
    pub fn history_label(self) -> &'static str {
        match self {
            Param::Vignette => "Vignette",
            Param::CurveHighlights => "Curve highlights",
            Param::CurveLights => "Curve lights",
            Param::CurveDarks => "Curve darks",
            Param::CurveShadows => "Curve shadows",
            Param::Mix(mix, band) => mixer::history_label(mix, band),
            Param::Grade(zone, part) => grading::history_label(zone, part),
            Param::GradeBlending => "Grading blending",
            Param::GradeBalance => "Grading balance",
            Param::SharpenAmount => "Sharpening",
            Param::SharpenRadius => "Sharpening radius",
            Param::SharpenDetail => "Sharpening detail",
            Param::SharpenMasking => "Sharpening masking",
            Param::NoiseLuminance => "Luminance noise",
            Param::NoiseLuminanceDetail => "Luminance noise detail",
            Param::NoiseLuminanceContrast => "Luminance noise contrast",
            Param::NoiseColor => "Color noise",
            Param::NoiseColorDetail => "Color noise detail",
            Param::NoiseColorSmoothness => "Color noise smoothness",
            Param::LensProfileDistortion => "Profile distortion",
            Param::LensProfileVignetting => "Profile vignetting",
            Param::LensDistortion => "Lens distortion",
            Param::LensVignetting => "Lens vignetting",
            Param::LensVignettingMidpoint => "Lens vignetting midpoint",
            Param::DefringePurple => "Defringe purple",
            Param::DefringeGreen => "Defringe green",
            Param::PerspVertical => "Transform vertical",
            Param::PerspHorizontal => "Transform horizontal",
            Param::PerspRotate => "Transform rotate",
            Param::PerspAspect => "Transform aspect",
            Param::PerspScale => "Transform scale",
            Param::PerspX => "Transform X offset",
            Param::PerspY => "Transform Y offset",
            Param::ProfileAmount => "Profile amount",
            Param::VignetteMidpoint => "Vignette midpoint",
            Param::VignetteRoundness => "Vignette roundness",
            Param::VignetteFeather => "Vignette feather",
            Param::VignetteHighlights => "Vignette highlights",
            Param::GrainAmount => "Grain",
            Param::GrainSize => "Grain size",
            Param::GrainRoughness => "Grain roughness",
            Param::CalShadowTint => "Shadow tint",
            Param::CalRedHue => "Red primary hue",
            Param::CalRedSaturation => "Red primary saturation",
            Param::CalGreenHue => "Green primary hue",
            Param::CalGreenSaturation => "Green primary saturation",
            Param::CalBlueHue => "Blue primary hue",
            Param::CalBlueSaturation => "Blue primary saturation",
            other => other.label(),
        }
    }

    pub fn range(self) -> (f64, f64, f64) {
        match self {
            Param::Exposure => (-5.0, 5.0, 0.05),
            Param::Grade(_, Part::Hue) => (0.0, 359.0, 1.0),
            Param::Grade(_, Part::Saturation) | Param::GradeBlending => (0.0, 100.0, 1.0),
            Param::SharpenAmount => (0.0, 150.0, 1.0),
            Param::SharpenRadius => (0.5, 3.0, 0.1),
            Param::SharpenDetail
            | Param::SharpenMasking
            | Param::NoiseLuminance
            | Param::NoiseLuminanceDetail
            | Param::NoiseLuminanceContrast
            | Param::NoiseColor
            | Param::NoiseColorDetail
            | Param::NoiseColorSmoothness
            | Param::LensVignettingMidpoint
            | Param::VignetteMidpoint
            | Param::VignetteFeather
            | Param::VignetteHighlights
            | Param::GrainAmount
            | Param::GrainSize
            | Param::GrainRoughness => (0.0, 100.0, 1.0),
            Param::LensProfileDistortion | Param::LensProfileVignetting | Param::ProfileAmount => (0.0, 200.0, 1.0),
            Param::DefringePurple | Param::DefringeGreen => (0.0, 20.0, 1.0),
            Param::PerspRotate => (-10.0, 10.0, 0.1),
            Param::PerspScale => (50.0, 150.0, 1.0),
            _ => (-100.0, 100.0, 1.0),
        }
    }

    /// The value a parameter has until it is changed, and that a reset puts back.
    pub fn default_value(self) -> f32 {
        match self {
            Param::GradeBlending => 50.0,
            // Lightroom's own resting values. (Its Amount of 40 and Color of 25 for RAW files
            // are not taken up: a photo starts here with no sharpening or noise reduction.)
            Param::SharpenRadius => 1.0,
            Param::SharpenDetail => 25.0,
            Param::NoiseLuminanceDetail | Param::NoiseColorDetail | Param::NoiseColorSmoothness => 50.0,
            Param::LensProfileDistortion | Param::LensProfileVignetting | Param::PerspScale | Param::ProfileAmount => 100.0,
            // Lightroom's own resting values for the vignette's shape and the grain's.
            Param::LensVignettingMidpoint | Param::VignetteMidpoint | Param::VignetteFeather | Param::GrainRoughness => 50.0,
            Param::GrainSize => 25.0,
            _ => 0.0,
        }
    }

    /// How many decimal places the parameter is kept to: hundredths of a stop, tenths of a
    /// pixel, whole units otherwise.
    pub fn decimals(self) -> usize {
        match self {
            Param::Exposure => 2,
            Param::SharpenRadius | Param::PerspRotate => 1,
            _ => 0,
        }
    }

    /// Whether the slider runs both ways from a centre, rather than up from one end.
    pub fn bipolar(self) -> bool {
        self.range().0 < 0.0
    }

    /// Display text for a value, e.g. `+0.35`, `-42`. Temp and Tint without an As-shot white
    /// read as relative offsets, as Lightroom shows them for JPEGs.
    #[cfg(test)]
    pub fn format(self, v: f32) -> String {
        self.format_for(v, None)
    }

    /// Display text for a value on a photo with this As-shot white: Temp reads as the real colour
    /// temperature (`5970 K`) and Tint as the absolute tint.
    pub fn format_for(self, v: f32, as_shot: Option<(f32, f32)>) -> String {
        let signed = |v: f32| {
            let v = v.round() as i32;
            if v > 0 { format!("+{v}") } else { v.to_string() }
        };
        match (self, as_shot) {
            (Param::Temp, Some((kelvin, _))) => format!("{} K", ((target_kelvin(kelvin, v) / 10.0).round() * 10.0) as i32),
            (Param::Tint, Some((_, tint))) => signed(tint + v),
            (Param::Exposure, _) => {
                if v.abs() < 0.005 {
                    "0.00".into()
                } else {
                    format!("{v:+.2}")
                }
            }
            (Param::Grade(_, Part::Hue), _) => format!("{}°", v.round() as i32),
            (Param::SharpenRadius, _) => format!("{v:.1}"),
            (Param::PerspRotate, _) => {
                if v.abs() < 0.05 {
                    "0.0".into()
                } else {
                    format!("{v:+.1}")
                }
            }
            _ if !self.bipolar() => (v.round() as i32).to_string(),
            _ => signed(v),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    values: [f32; COUNT],
    pub bw: bool,
    pub(crate) negative: Option<super::negative::Negative>,
    /// The Color mixer panel's switch: off leaves the mix as set but doesn't apply it.
    pub mixer_on: bool,
    pub(crate) point_colours: super::point_colour::PointColours,
    /// The Color grading panel's switch.
    pub grade_on: bool,
    /// The Detail panel's switch.
    pub detail_on: bool,
    /// Lens corrections that aren't sliders: the profile, chromatic aberration, the defringe
    /// hue ranges and the panel's switch.
    pub lens: LensSettings,
    /// Upright, Constrain Crop and the Transform panel's switch.
    pub transform: TransformSettings,
    /// The profile: the photo's base look, by its id (see [`super::profile`]).
    pub profile: &'static str,
    /// How the post-crop vignette darkens or lightens, and the Effects panel's switch.
    pub effects: EffectsSettings,
    /// The Calibration panel's switch.
    pub calibration_on: bool,
    /// The tone curve's splits, point curves and switch (its region amounts are parameters).
    pub curve: ToneCurve,
    /// Crop and straighten, applied after the tone and colour stages.
    pub crop: Crop,
    pub orientation: super::orientation::Orientation,
    /// Local adjustments: a handle to the photo's masks (see [`super::masks`]).
    pub masks: MaskSet,
    pub(crate) retouches: super::retouch::Retouches,
    pub(crate) annotations: super::annotation::AnnotationSet,
    pub(crate) cutout_background: super::cutout::Background,
}

impl Default for Settings {
    fn default() -> Self {
        let mut values = [0.0; COUNT];
        for param in Param::ALL {
            values[param.index()] = param.default_value();
        }
        Settings {
            values,
            bw: false,
            negative: None,
            mixer_on: true,
            point_colours: Default::default(),
            grade_on: true,
            detail_on: true,
            lens: LensSettings::default(),
            transform: TransformSettings::default(),
            profile: super::profile::DEFAULT,
            effects: EffectsSettings::default(),
            calibration_on: true,
            crop: Crop::default(),
            orientation: Default::default(),
            curve: ToneCurve::default(),
            masks: MaskSet::NONE,
            retouches: Default::default(),
            annotations: Default::default(),
            cutout_background: Default::default(),
        }
    }
}

impl Settings {
    pub fn get(&self, p: Param) -> f32 {
        self.values[p.index()]
    }

    pub fn set(&mut self, p: Param, v: f32) {
        let (min, max, _) = p.range();
        self.values[p.index()] = v.clamp(min as f32, max as f32);
    }

    pub fn with(mut self, values: &[(Param, f32)]) -> Self {
        for &(p, v) in values {
            self.set(p, v);
        }
        self
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A 64-bin histogram per channel plus clipping flags.
#[derive(Clone, Debug, Default)]
pub struct Histogram {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub clipped_shadows: bool,
    pub clipped_highlights: bool,
}

pub const HISTOGRAM_BINS: usize = 64;

impl Histogram {
    pub(crate) fn empty() -> Self {
        Self {
            r: vec![0; HISTOGRAM_BINS],
            g: vec![0; HISTOGRAM_BINS],
            b: vec![0; HISTOGRAM_BINS],
            ..Default::default()
        }
    }
}

/// Which clipped pixels to paint over the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipOverlay {
    pub shadows: bool,
    pub highlights: bool,
    pub shadow_color: [u8; 3],
    pub highlight_color: [u8; 3],
}

impl Default for ClipOverlay {
    fn default() -> Self {
        Self { shadows: false, highlights: false, shadow_color: [0, 0, 255], highlight_color: [255, 0, 0] }
    }
}

impl ClipOverlay {
    pub(crate) fn for_display(self, display: &crate::imaging::space::Target) -> Self {
        Self {
            shadow_color: display.from_srgb_codes(self.shadow_color),
            highlight_color: display.from_srgb_codes(self.highlight_color),
            ..self
        }
    }

    pub fn any(self) -> bool {
        self.shadows || self.highlights
    }
}

/// Paint the same clipped pixels the histogram counts with the chosen indicator colours.
pub fn mark_clipping(developed: &mut Developed, overlay: ClipOverlay) {
    if !overlay.any() {
        return;
    }
    for pixel in developed.bgra.chunks_exact_mut(4) {
        let (b, g, r) = (pixel[0], pixel[1], pixel[2]);
        let color = if overlay.highlights && (r == 255 || g == 255 || b == 255) {
            overlay.highlight_color
        } else if overlay.shadows && r == 0 && g == 0 && b == 0 {
            overlay.shadow_color
        } else {
            continue;
        };
        let [r, g, b] = color;
        pixel[..3].copy_from_slice(&[b, g, r]);
    }
}

/// A developed image in GPUI's BGRA byte order.
pub struct Developed {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub histogram: Histogram,
}

struct RowBand {
    histogram: Histogram,
    low: u32,
    high: u32,
}

/// What a develop pass paints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    Photo,
    /// The sharpening mask in place of the photo: white where sharpening applies in full, black
    /// where Masking holds it back.
    SharpenMask,
    /// The input to Point Colour, without the point edits or the finish.
    PointColourInput,
    /// Local contrast on the photo's luminance, for revealing dust.
    Spots(u8),
    /// The photo, tinted towards `colour` where mask `mask` (its place in the photo's list)
    /// applies: by the mask's weight times `opacity` over 255. Shows a mask that is switched
    /// off too.
    Overlay { mask: u8, colour: [u8; 3], opacity: u8 },
}

/// The sharpening mask for a develop pass that shows it.
fn mask_to_show(show: Show, luma: &[f32], w: usize, h: usize, scale: f32, settings: &Settings) -> Option<Vec<f32>> {
    (show == Show::SharpenMask).then(|| detail::sharpen_mask(luma, w, h, scale, settings.get(Param::SharpenMasking) / 100.0))
}

/// Apply `settings` to `prepared`, whose pixels are balanced for the light `white` (Kelvin, tint).
pub fn develop(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Developed {
    develop_showing(prepared, settings, white, Show::Photo)
}

/// [`develop`], painting what `show` asks for.
pub fn develop_showing(prepared: &Prepared, settings: &Settings, white: (f32, f32), show: Show) -> Developed {
    develop_to(prepared, settings, white, show, &Target::SRGB)
}

/// [`develop_showing`], with the pixels written in `target`'s colour space: colours outside
/// sRGB are kept as far as `target` holds them.
pub fn develop_to(prepared: &Prepared, settings: &Settings, white: (f32, f32), show: Show, target: &Target) -> Developed {
    let corrected = prepared.retouched(settings.retouches);
    let capture = corrected.as_deref().unwrap_or(prepared);
    let positive = capture.positive(settings);
    let prepared = positive.as_deref().unwrap_or(capture);
    let (w, h) = (prepared.width(), prepared.height());
    let warp = capture.warp(settings);
    if let Show::Spots(sensitivity) = show {
        let background = blur(&prepared.luma, w as usize, h as usize, (w.min(h) as usize / 160).max(2));
        let threshold = 0.002 + 0.048 * (1.0 - f32::from(sensitivity.min(100)) / 100.0).powi(2);
        let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
        for (&lum, &base) in prepared.luma.iter().zip(&background) {
            let edge = ((lum - base).abs() / threshold).clamp(0.0, 1.0);
            let shade = (edge * 255.0).round() as u8;
            bgra.extend_from_slice(&[shade, shade, shade, 255]);
        }
        return Developed { width: w, height: h, bgra, histogram: Histogram::default() }.cropped(&settings.crop, &warp);
    }
    let maps = prepared.detail_maps(settings);
    let look = (show != Show::PointColourInput).then(|| prepared.look(settings)).flatten();
    let mask = mask_to_show(show, &prepared.luma, w as usize, h as usize, prepared.source.scale, settings);
    let local = LocalStage::new(settings, show, w as f32 / h.max(1) as f32, &prepared.source);
    let mut out = develop_core(
        Core {
            point_input: show == Show::PointColourInput,
            width: w as usize,
            height: h as usize,
            rgb: &prepared.source.rgb,
            linear: prepared.source.linear.as_deref(),
            luma: &prepared.luma,
            fine: if uses_fine(settings) { prepared.fine() } else { &[] },
            coarse: if uses_coarse(settings) { prepared.coarse() } else { &[] },
            gain: maps.as_ref().and_then(|m| m.gain.as_deref()),
            chroma: maps.as_ref().and_then(|m| m.chroma.as_deref()),
            mask: mask.as_deref(),
            origin: (0, 0),
            full: (w as f32, h as f32),
            local: local.as_ref(),
            vignette: settings.crop.frame(&warp),
            lens_gain: positive.is_none().then(|| capture.capture_gain(settings, (w, h))).flatten(),
            look: look.as_ref().map(|(table, amount)| (&**table, *amount)),
        },
        settings,
        white,
        false,
        target,
    )
    .cropped(&settings.crop, &warp);
    // Grain belongs to the finished picture: it is laid on after the geometry, in pixels of
    // the original, so no correction stretches it.
    if !matches!(show, Show::SharpenMask | Show::PointColourInput)
        && let Some(grain) = Grain::new(settings)
    {
        grain.apply(&mut out, prepared.source.scale, (0.0, 0.0));
    }
    if show == Show::Photo {
        settings.annotations.composite_preview(&mut out, target);
    }
    out
}

/// A developed photo at 16 bits per channel, for export: RGB in the colour space it was
/// developed for, which is sRGB unless [`develop16_to`] was given another.
pub struct Developed16 {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u16>,
}

/// [`develop`] at 16 bits per channel, cropped: what export starts from, so resizing, sharpening
/// and colour conversion don't round to 8 bits along the way.
#[cfg_attr(not(test), allow(dead_code))]
pub fn develop16(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Developed16 {
    develop16_to(prepared, settings, white, &Target::SRGB)
}

/// [`develop16`], with the pixels written in `target`'s colour space (its own tone curve, not
/// sRGB's).
pub fn develop16_to(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Developed16 {
    develop16_with_range(prepared, settings, white, target, false)
}

/// Extended linear sRGB with four stops above reference white, stored as RGB16.
pub(crate) fn develop_hdr(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Developed16 {
    develop16_with_range(prepared, settings, white, &Target::SRGB, true)
}

fn develop16_with_range(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target, hdr: bool) -> Developed16 {
    let corrected = prepared.retouched(settings.retouches);
    let capture = corrected.as_deref().unwrap_or(prepared);
    let positive = capture.positive(settings);
    let prepared = positive.as_deref().unwrap_or(capture);
    let (w, h) = (prepared.width(), prepared.height());
    let warp = capture.warp(settings);
    let maps = prepared.detail_maps(settings);
    let look = prepared.look(settings);
    let local = LocalStage::new(settings, Show::Photo, w as f32 / h.max(1) as f32, &prepared.source);
    let deep = develop_core_at_range(
        Core {
            width: w as usize,
            height: h as usize,
            rgb: &prepared.source.rgb,
            linear: prepared.source.linear.as_deref(),
            luma: &prepared.luma,
            fine: if uses_fine(settings) { prepared.fine() } else { &[] },
            coarse: if uses_coarse(settings) { prepared.coarse() } else { &[] },
            gain: maps.as_ref().and_then(|m| m.gain.as_deref()),
            chroma: maps.as_ref().and_then(|m| m.chroma.as_deref()),
            point_input: false,
            mask: None,
            origin: (0, 0),
            full: (w as f32, h as f32),
            local: local.as_ref(),
            vignette: settings.crop.frame(&warp),
            lens_gain: positive.is_none().then(|| capture.capture_gain(settings, (w, h))).flatten(),
            look: look.as_ref().map(|(table, amount)| (&**table, *amount)),
        },
        settings,
        white,
        true,
        target,
        hdr,
    );
    let rgb = deep.bgra.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    let out = Developed16 { width: deep.width, height: deep.height, rgb };
    let mut out = if settings.crop.is_full() && warp.is_plain() { out } else { super::geometry::apply16(&out, &settings.crop, &warp) };
    if let Some(grain) = Grain::new(settings) {
        if hdr {
            grain.apply16_at_range(&mut out, prepared.source.scale, true);
        } else {
            grain.apply16(&mut out, prepared.source.scale);
        }
    }
    out
}

impl Developed {
    /// Bend, straighten and crop, if anything asks for it.
    fn cropped(self, crop: &Crop, warp: &Warp) -> Developed {
        if crop.is_full() && warp.is_unwarped() {
            warp.orientation.develop(self)
        } else {
            super::geometry::apply(&self, crop, warp)
        }
    }
}

/// What one develop pass reads: pixels, their detail maps, and where they sit in the whole
/// image (the vignette is measured on the whole image).
struct Core<'a> {
    point_input: bool,
    width: usize,
    height: usize,
    rgb: &'a [u8],
    linear: Option<&'a [f32]>,
    luma: &'a [f32],
    fine: &'a [f32],
    coarse: &'a [f32],
    /// Sharpening and luminance noise reduction: what each pixel's brightness is multiplied by.
    gain: Option<&'a [f32]>,
    /// Colour noise reduction: what is added to each pixel's red and blue, less its brightness.
    chroma: Option<&'a [[f32; 2]]>,
    /// The sharpening mask, when it is shown instead of the photo.
    mask: Option<&'a [f32]>,
    origin: (i64, i64),
    /// The whole image's size in these pixels: masks are placed by fractions of it.
    full: (f32, f32),
    /// The local adjustments, when the photo has masks that change something.
    local: Option<&'a LocalStage>,
    /// Measures the post-crop vignette on the crop, wherever these pixels sit in the photo.
    vignette: super::geometry::VignetteFrame<'a>,
    /// Lens vignetting: a gain on the light each pixel recorded, by its place in the photo.
    lens_gain: Option<LensGain>,
    /// The profile's look and how much of it to apply.
    look: Option<(&'a Lut3, f32)>,
}

/// The colour stage for one pixel: the tone curve channel by channel, the mixer band by band
/// (or the black & white mix), vibrance and saturation, then the grade. A profile's look is
/// this same stage run with the profile's own settings.
pub(crate) struct ColourStage {
    curve: Option<CurveLut>,
    mixer: Option<Mixer>,
    grade: Option<Grade>,
    bw: bool,
    vibrance: f32,
    saturation: f32,
    dehaze: f32,
}

impl ColourStage {
    pub(crate) fn new(settings: &Settings) -> Self {
        let s = |p: Param| settings.get(p) / 100.0;
        ColourStage {
            curve: CurveLut::new(settings),
            mixer: Mixer::new(settings),
            grade: Grade::new(settings),
            bw: settings.bw,
            vibrance: s(Param::Vibrance),
            saturation: s(Param::Saturation),
            dehaze: s(Param::Dehaze),
        }
    }

    #[inline]
    pub(crate) fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        self.apply_grade(self.apply_mixer(v, 0.0, 0.0))
    }

    // Always inlined: it runs once for every pixel, and left to choose, the compiler makes a
    // call of it, which was measured to cost the preview's develop about a tenth of its time
    // with nothing set and a fifth with a few sliders.
    #[inline(always)]
    fn apply_mixer(&self, mut v: [f32; 3], local_saturation: f32, local_dehaze: f32) -> [f32; 3] {
        let saturation = self.saturation + local_saturation;
        let dehaze = self.dehaze + local_dehaze;
        if let Some(curve) = &self.curve {
            for (c, value) in v.iter_mut().enumerate() {
                *value = curve.apply(c, *value);
            }
        }
        let mut lum = luma_in_range(v);
        if let Some(mixer) = &self.mixer {
            if self.bw {
                lum = mixer.grey(v);
            } else {
                v = mixer.colour(v);
                lum = luma_in_range(v);
            }
        }
        if self.bw {
            v = [lum; 3];
        } else if self.vibrance != 0.0 || saturation != 0.0 || dehaze > 0.0 {
            // Colours move away from grey (or towards it) along a straight line, which does
            // not stop at the edge of sRGB: more saturation can take a colour out of it.
            let sat = v[0].max(v[1]).max(v[2]) - v[0].min(v[1]).min(v[2]);
            let f = 1.0 + saturation + dehaze.max(0.0) * 0.25 + self.vibrance * (1.0 - (sat * 1.6).min(1.0));
            for c in &mut v {
                *c = lum + (*c - lum) * f.max(0.0);
            }
        }
        v
    }

    #[inline(always)]
    fn apply_grade(&self, v: [f32; 3]) -> [f32; 3] {
        match &self.grade {
            Some(grade) => grade.apply(v),
            None => v,
        }
    }
}

/// Develop one region of a large image, for zooming in. `region` holds the region plus `apron`
/// pixels on every side, which the texture blur needs; `origin` is where the region (apron
/// included) starts in the whole image, which is `full` pixels in size. Clarity's wide blur
/// comes from `preview`'s, which is low-frequency enough to sample at any size, so tiles agree
/// with the preview and with each other.
#[cfg(test)]
pub fn develop_region(
    region: &SourceImage,
    apron: u32,
    origin: (i64, i64),
    full: (u32, u32),
    preview: &Prepared,
    settings: &Settings,
    white: (f32, f32),
) -> Developed {
    develop_region_showing(region, apron, origin, full, preview, settings, white, Show::Photo)
}

/// [`develop_region`], painting what `show` asks for.
#[allow(clippy::too_many_arguments)]
pub fn develop_region_showing(
    region: &SourceImage,
    apron: u32,
    origin: (i64, i64),
    full: (u32, u32),
    preview: &Prepared,
    settings: &Settings,
    white: (f32, f32),
    show: Show,
) -> Developed {
    develop_region_to(region, apron, origin, full, preview, settings, white, show, &Target::SRGB)
}

/// [`develop_region_showing`], with the pixels written in `target`'s colour space.
#[allow(clippy::too_many_arguments)]
pub fn develop_region_to(
    region: &SourceImage,
    apron: u32,
    origin: (i64, i64),
    full: (u32, u32),
    preview: &Prepared,
    settings: &Settings,
    white: (f32, f32),
    show: Show,
    target: &Target,
) -> Developed {
    let lens_gain = preview.capture_gain(settings, full);
    let positive_region = settings.negative.and_then(|negative| negative.active())
        .map(|convert| convert.source(region, lens_gain.as_ref(), origin));
    let region = positive_region.as_ref().unwrap_or(region);
    let warp = preview.warp_at(settings, full.0 as f32, full.1 as f32);
    let positive_preview = preview.positive(settings);
    let preview = positive_preview.as_deref().unwrap_or(preview);
    let (rw, rh) = (region.width as usize, region.height as usize);
    let luma: Vec<f32> = region
        .rgb
        .chunks_exact(3)
        .map(|p| luma([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]))
        .collect();
    let fine = blur(&luma, rw, rh, fine_radius(full.0 as usize));
    // Sharpening and noise reduction, worked out over the apron too so tiles meet.
    let maps = DetailSettings::of(settings).map(|d| detail::maps(&luma, &region.rgb, rw, rh, region.scale, &d));
    let mask = mask_to_show(show, &luma, rw, rh, region.scale, settings);
    // Sample the preview's coarse map at each pixel's place in the whole image.
    let (pw, ph) = (preview.width() as usize, preview.height() as usize);
    let (sx, sy) = (pw as f32 / full.0 as f32, ph as f32 / full.1 as f32);
    let sample = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, (pw - 1) as f32), y.clamp(0.0, (ph - 1) as f32));
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(pw - 1), (y0 + 1).min(ph - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let c = preview.coarse();
        let top = c[y0 * pw + x0] * (1.0 - fx) + c[y0 * pw + x1] * fx;
        let bottom = c[y1 * pw + x0] * (1.0 - fx) + c[y1 * pw + x1] * fx;
        top * (1.0 - fy) + bottom * fy
    };
    let look = preview.look(settings);
    // The masks as the preview has them (its shape, its pixels for auto mask), so a tile and
    // the preview weigh every point alike and share the brush maps.
    let local = LocalStage::new(settings, show, pw as f32 / ph.max(1) as f32, &preview.source);
    let a = apron as usize;
    let (w, h) = (rw.saturating_sub(2 * a), rh.saturating_sub(2 * a));
    let mut rgb = Vec::with_capacity(w * h * 3);
    let mut linear = region.linear.as_ref().map(|_| Vec::with_capacity(w * h * 3));
    let (mut inner_luma, mut inner_fine, mut coarse) = (Vec::with_capacity(w * h), Vec::with_capacity(w * h), Vec::with_capacity(w * h));
    // The same rows of a map that covers the region, without the apron.
    fn inner<T: Copy>(map: Option<&[T]>, rw: usize, a: usize, w: usize, h: usize) -> Option<Vec<T>> {
        let map = map?;
        let mut out = Vec::with_capacity(w * h);
        for y in a..a + h {
            out.extend_from_slice(&map[y * rw + a..y * rw + a + w]);
        }
        Some(out)
    }
    let gain = inner(maps.as_ref().and_then(|m| m.gain.as_deref()), rw, a, w, h);
    let chroma = inner(maps.as_ref().and_then(|m| m.chroma.as_deref()), rw, a, w, h);
    let mask = inner(mask.as_deref(), rw, a, w, h);
    for y in a..a + h {
        let row = y * rw;
        rgb.extend_from_slice(&region.rgb[(row + a) * 3..(row + a + w) * 3]);
        if let (Some(out), Some(src)) = (linear.as_mut(), region.linear.as_ref()) {
            out.extend_from_slice(&src[(row + a) * 3..(row + a + w) * 3]);
        }
        inner_luma.extend_from_slice(&luma[row + a..row + a + w]);
        inner_fine.extend_from_slice(&fine[row + a..row + a + w]);
        let gy = (origin.1 + y as i64) as f32 + 0.5;
        for x in a..a + w {
            let gx = (origin.0 + x as i64) as f32 + 0.5;
            coarse.push(sample(gx * sx - 0.5, gy * sy - 0.5));
        }
    }
    let mut out = develop_core(
        Core {
            point_input: show == Show::PointColourInput,
            width: w,
            height: h,
            rgb: &rgb,
            linear: linear.as_deref(),
            luma: &inner_luma,
            fine: &inner_fine,
            coarse: &coarse,
            gain: gain.as_deref(),
            chroma: chroma.as_deref(),
            mask: mask.as_deref(),
            origin: (origin.0 + a as i64, origin.1 + a as i64),
            full: (full.0 as f32, full.1 as f32),
            local: local.as_ref(),
            vignette: settings.crop.frame(&warp),
            lens_gain: if positive_region.is_some() { None } else { lens_gain },
            look: look.as_ref().map(|(table, amount)| (&**table, *amount)),
        },
        settings,
        white,
        false,
        target,
    );
    let orientation = settings.orientation;
    let source_x = origin.0 + a as i64;
    let source_y = origin.1 + a as i64;
    let (x, y) = if orientation == super::orientation::Orientation::Normal {
        (source_x as f32, source_y as f32)
    } else {
        let (x, y, _, _) = orientation.rect(full, (source_x as u32, source_y as u32, out.width, out.height));
        (x as f32, y as f32)
    };
    out = orientation.develop(out);
    // The grain of this region's own place in the oriented crop.
    if show != Show::SharpenMask
        && let Some(grain) = Grain::new(settings)
    {
        let crop = settings.crop;
        let (w, h) = orientation.size(full.0, full.1);
        let place = (x - crop.left * w as f32, y - crop.top * h as f32);
        grain.apply(&mut out, region.scale, place);
    }
    out
}

/// The apron a region needs: enough for the texture blur at this image width, and for the
/// widest of the Detail panel's blurs (colour noise at full strength and smoothness).
pub fn region_apron(full_width: u32) -> u32 {
    (3 * fine_radius(full_width as usize) as u32 + 2).max(26)
}

/// Whether a develop with `settings` reads the fine blur (Texture, Defringe) and the wide one
/// (Clarity).
pub(crate) fn uses_fine(settings: &Settings) -> bool {
    settings.get(Param::Texture) != 0.0 || Defringe::new(settings).is_some() || local_uses(settings, &[Local::Texture, Local::Sharpness, Local::Noise])
}

pub(crate) fn uses_coarse(settings: &Settings) -> bool {
    settings.get(Param::Clarity) != 0.0 || local_uses(settings, &[Local::Clarity])
}

/// Whether a mask that is switched on changes any of these.
fn local_uses(settings: &Settings, which: &[Local]) -> bool {
    !settings.masks.is_none() && settings.masks.get().masks.iter().any(|mask| mask.on && mask.adjust.amount() > 0 && which.iter().any(|&local| mask.adjust.get(local) != 0.0))
}

/// What a mask adds, at full weight, to the sliders the pipeline keeps as shares (1 for a
/// slider's 100).
#[derive(Clone, Copy, Default)]
struct LocalSum {
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    texture: f32,
    clarity: f32,
    dehaze: f32,
    saturation: f32,
    sharpness: f32,
    noise: f32,
}

impl LocalSum {
    /// Add `weight` of what `mask` adds.
    #[inline]
    fn add(&mut self, mask: &LocalSum, weight: f32) {
        self.contrast += mask.contrast * weight;
        self.highlights += mask.highlights * weight;
        self.shadows += mask.shadows * weight;
        self.whites += mask.whites * weight;
        self.blacks += mask.blacks * weight;
        self.texture += mask.texture * weight;
        self.clarity += mask.clarity * weight;
        self.dehaze += mask.dehaze * weight;
        self.saturation += mask.saturation * weight;
        self.sharpness += mask.sharpness * weight;
        self.noise += mask.noise * weight;
    }
}

/// One mask that is on and changes something.
struct LocalMask {
    /// Its place in the photo's list.
    index: usize,
    /// Exposure, Temp and Tint: the matrix they multiply the balanced light by at full
    /// weight, less the identity. `None` when the mask changes none of the three.
    light: Option<[[f32; 3]; 3]>,
    sliders: LocalSum,
}

/// What the masks make of one pixel's settings.
#[derive(Clone, Copy, Default)]
struct LocalHere {
    /// What to multiply the balanced light by, if any mask here changes it.
    light: Option<[[f32; 3]; 3]>,
    sliders: LocalSum,
}

/// How far the masks may push a slider between them, as a share: twice its own range.
const LOCAL_LIMIT: f32 = 2.0;
/// Local Noise: detail (brightness less its fine blur) smaller than `QUIET` is taken away in
/// full, detail larger than `EDGE` is left alone, with a smooth step between.
const QUIET: f32 = 0.02;
const EDGE: f32 = 0.08;

/// Local adjustments (L26) for one develop pass: every mask's weight at a point, and what
/// each mask that is on does at full weight.
///
/// A pixel is developed once, with settings of its own: the photo's, changed by each mask
/// as far as that mask's weight `w` there says. Overlapping masks add up, and their order
/// doesn't matter.
///
/// - **Exposure, Temp and Tint** change the light after the photo's own white balance and
///   exposure matrix `wb`. A mask has a matrix `K = R · 2^stops`, where `R` is what the
///   Temp and Tint sliders would do to a photo with no As-shot white of its own (so a local
///   Temp of +100 warms a RAW and a JPEG alike, as much as the slider's +100 warms a JPEG).
///   The pixel's light is `F · wb · light` with `F = I + w (K − I)`: for one mask that is
///   `wb + w (wbᵢ − wb)`, a straight mix of the light without the mask and with it. Where
///   masks overlap their `F`s are multiplied (they all share the axes white balance works
///   along, so the order makes no difference): two masks of −1 stop make −2, and no pile
///   of masks can turn the light negative, as adding the differences up could.
/// - **Contrast, Highlights, Shadows, Whites, Blacks, Texture, Clarity and Dehaze**: each
///   is the photo's own plus `Σ wᵢ dᵢ / 100`, held to twice the slider's range.
/// - **Saturation** (and Dehaze's lift of colour) the same, in the colour stage. The tone
///   curve, the mixer, the grade and the profile's look are not local.
/// - **Sharpness and Noise** work on the fine detail Texture uses (brightness less its fine
///   blur). Sharpness adds `s ×` that detail (a negative amount softens, −100 leaving the
///   blur); Noise takes the detail away where it is small and leaves edges. Both are much
///   simpler than the Detail panel's sharpening and noise reduction: one fixed radius, no
///   Detail or Masking, and nothing for colour noise.
pub(crate) struct LocalStage {
    field: Field,
    masks: Vec<LocalMask>,
    point_colours: Vec<(usize, f32, std::sync::Arc<[super::point_colour::Swatch]>)>,
    /// The mask to tint the photo with, the colour (display values) and how strongly.
    overlay: Option<(usize, [f32; 3], f32)>,
}

impl LocalStage {
    /// `None` when no mask changes anything and none is shown: the pass is then exactly the
    /// one a photo without masks gets. `aspect` and `guide` are the whole image's.
    fn new(settings: &Settings, show: Show, aspect: f32, guide: &SourceImage) -> Option<LocalStage> {
        if settings.masks.is_none() || show == Show::SharpenMask {
            return None;
        }
        let set = settings.masks.get();
        let overlay = match show {
            Show::Overlay { mask, colour, opacity } if (mask as usize) < set.masks.len() && opacity > 0 => {
                Some((mask as usize, colour.map(|c| c as f32 / 255.0), opacity as f32 / 255.0))
            }
            _ => None,
        };
        let masks: Vec<LocalMask> = set
            .masks
            .iter()
            .enumerate()
            .filter(|(_, mask)| mask.on && mask.adjust.amount() > 0 && !mask.adjust.sliders_are_zero())
            .map(|(index, mask)| {
                let d = |local: Local| mask.adjust.get(local) * mask.adjust.strength();
                let s = |local: Local| d(local) / 100.0;
                let light = (d(Local::Exposure) != 0.0 || d(Local::Temp) != 0.0 || d(Local::Tint) != 0.0).then(|| {
                    let ev = 2f32.powf(d(Local::Exposure));
                    let mut k = white_balance_matrix(DEFAULT_WHITE, d(Local::Temp), d(Local::Tint)).map(|row| row.map(|v| v * ev));
                    for (i, row) in k.iter_mut().enumerate() {
                        row[i] -= 1.0;
                    }
                    k
                });
                let sliders = LocalSum {
                    contrast: s(Local::Contrast),
                    highlights: s(Local::Highlights),
                    shadows: s(Local::Shadows),
                    whites: s(Local::Whites),
                    blacks: s(Local::Blacks),
                    texture: s(Local::Texture),
                    clarity: s(Local::Clarity),
                    dehaze: s(Local::Dehaze),
                    saturation: s(Local::Saturation),
                    sharpness: s(Local::Sharpness),
                    noise: s(Local::Noise),
                };
                LocalMask { index, light, sliders }
            })
            .collect();
        let point_colours = if settings.bw || show == Show::PointColourInput {
            Vec::new()
        } else {
            set.masks.iter().enumerate().filter(|(_, mask)| mask.on && mask.adjust.amount() > 0)
                .filter_map(|(index, mask)| Some((index, mask.adjust.strength(), mask.adjust.point_colours.active()?)))
                .collect()
        };
        if masks.is_empty() && overlay.is_none() && point_colours.is_empty() {
            return None;
        }
        Some(LocalStage { field: Field::new(&set, aspect, Some(guide)), masks, point_colours, overlay })
    }

    /// What the masks make of the settings at a point (fractions of the whole image), or
    /// `None` where no mask reaches: such a pixel is developed exactly as without masks.
    #[inline]
    fn at(&self, x: f32, y: f32) -> Option<LocalHere> {
        let mut here: Option<LocalHere> = None;
        for mask in &self.masks {
            let weight = self.field.weight(mask.index, x, y);
            if weight <= 0.0 {
                continue;
            }
            let here = here.get_or_insert_with(LocalHere::default);
            here.sliders.add(&mask.sliders, weight);
            if let Some(k) = &mask.light {
                // F = I + w (K − I), times whatever the masks before made.
                here.light = Some(match here.light {
                    None => {
                        let mut f = k.map(|row| row.map(|v| v * weight));
                        for (i, row) in f.iter_mut().enumerate() {
                            row[i] += 1.0;
                        }
                        f
                    }
                    Some(f) => [0, 1, 2].map(|r| [0, 1, 2].map(|c| f[r][c] + weight * (k[r][0] * f[0][c] + k[r][1] * f[1][c] + k[r][2] * f[2][c]))),
                });
            }
        }
        here
    }
}

/// What the pipeline's first step multiplies the photo's light by: white balance (a chromatic
/// adaptation in linear light) and exposure, with Calibration's primaries moved first.
pub(crate) fn light_matrix(settings: &Settings, white: (f32, f32)) -> [[f32; 3]; 3] {
    let ev = 2f32.powf(settings.get(Param::Exposure));
    let wb = white_balance_matrix(white, settings.get(Param::Temp), settings.get(Param::Tint)).map(|row| row.map(|v| v * ev));
    // Calibration moves the primaries the light is measured in, before anything else sees it.
    match Calibration::new(settings) {
        Some(calibration) => calibration.before(wb),
        None => wb,
    }
}

/// Display values for linear ones from 0 to 1, in 4096 steps: read without interpolating.
pub(crate) fn display_table() -> Vec<f32> {
    (0..=4096).map(|i| linear_to_srgb(i as f32 / 4096.0)).collect()
}

/// The pipeline itself. `deep` writes 16-bit RGB (little-endian bytes in `bgra`, no histogram)
/// instead of 8-bit BGRA.
fn develop_core(core: Core, settings: &Settings, white: (f32, f32), deep: bool, target: &Target) -> Developed {
    develop_core_at_range(core, settings, white, deep, target, false)
}

fn develop_core_at_range(core: Core, settings: &Settings, white: (f32, f32), deep: bool, target: &Target, hdr: bool) -> Developed {
    // A photo without masks runs the loop built without the local stage, and pixels for sRGB
    // the one built without a colour space to convert to: neither costs them anything.
    match (core.local.is_some(), target.is_srgb()) {
        (false, true) => develop_pixels::<false, false>(core, settings, white, deep, target, hdr),
        (true, true) => develop_pixels::<true, false>(core, settings, white, deep, target, hdr),
        (false, false) => develop_pixels::<false, true>(core, settings, white, deep, target, hdr),
        (true, false) => develop_pixels::<true, true>(core, settings, white, deep, target, hdr),
    }
}

/// A colour's brightness as the pipeline measures it: that of the part of it sRGB holds. A
/// channel below zero (a colour outside sRGB) counts for nothing rather than against, so the
/// colour reads as bright as the nearest one sRGB has, and as the photo's own maps (which are
/// made from its 8-bit view) have it. For a colour inside sRGB this is its luma.
#[inline]
pub(crate) fn luma_in_range(v: [f32; 3]) -> f32 {
    luma([v[0].max(0.0), v[1].max(0.0), v[2].max(0.0)])
}

/// [`develop_core`]'s loop, built with the local adjustments (`LOCAL`) or without them, and
/// for a target other than sRGB (`WIDE`) or for sRGB.
///
/// The values it works on follow the sRGB tone curve but are not held to 0..1: a channel
/// below zero belongs to a colour outside sRGB, and no stage pulls it up to zero for being
/// there. Only `target` decides what the finished pixel can hold.
fn develop_pixels<const LOCAL: bool, const WIDE: bool>(core: Core, settings: &Settings, white: (f32, f32), deep: bool, target: &Target, hdr: bool) -> Developed {
    let (w, h) = (core.width, core.height);
    let src = core.rgb;
    let linear_src = core.linear;
    let frame = core.vignette;
    let s = |p: Param| settings.get(p) / 100.0;
    let (contrast, highlights, shadows) = (s(Param::Contrast), s(Param::Highlights), s(Param::Shadows));
    let (whites, blacks) = (s(Param::Whites), s(Param::Blacks));
    let (texture, clarity, dehaze) = (s(Param::Texture), s(Param::Clarity), s(Param::Dehaze));
    let vignette = (!core.point_input).then(|| Vignette::new(settings)).flatten();
    let colour = ColourStage::new(settings);
    let point_colours = (!settings.bw && settings.mixer_on && !core.point_input).then(|| settings.point_colours.active()).flatten();
    let look = if core.point_input { None } else { core.look };
    let calibration = Calibration::new(settings);
    let defringe = Defringe::new(settings);
    let lens_gain = core.lens_gain;
    let local = if LOCAL { core.local } else { None };

    let wb = light_matrix(settings, white);

    let to_linear: Vec<f32> = (0..256).map(|i| srgb_to_linear(i as f32 / 255.0)).collect();
    let to_display = display_table();
    // Light below zero (a colour outside sRGB has some) goes through the curve mirrored: it
    // comes out as far below zero as the same light above zero comes out above it. That is
    // extended sRGB, and what `Target::encode` undoes.
    let positive = |x: f32| if x < 1.0 { to_display[(x * 4096.0) as usize] } else { linear_to_srgb(x) };
    let display = |x: f32| if x < 0.0 { -positive(-x) } else { positive(x) };

    let stride = if deep { 6 } else { 4 };
    let mut bgra = vec![0u8; w * h * stride];
    let bands = par_rows(&mut bgra, w * stride, |first_row, band| {
        let mut out = RowBand { histogram: Histogram::empty(), low: 0, high: 0 };
        for (row_i, row) in band.chunks_mut(w * stride).enumerate() {
            let y = first_row + row_i;
            let gy = (core.origin.1 + y as i64) as f32 + 0.5;
            for x in 0..w {
                let i = y * w + x;
                if let Some(mask) = core.mask {
                    // The mask in place of the photo: white where sharpening applies.
                    let grey = (mask[i].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    row[x * stride..x * stride + stride].fill(grey);
                    if !deep {
                        row[x * 4 + 3] = 255;
                        for channel in [&mut out.histogram.r, &mut out.histogram.g, &mut out.histogram.b] {
                            channel[grey as usize >> 2] += 1;
                        }
                    }
                    continue;
                }
                let lin = match linear_src {
                    Some(linear) => [linear[i * 3], linear[i * 3 + 1], linear[i * 3 + 2]],
                    None => {
                        let p = &src[i * 3..i * 3 + 3];
                        [to_linear[p[0] as usize], to_linear[p[1] as usize], to_linear[p[2] as usize]]
                    }
                };
                // Lens vignetting is a loss of light, so it is made up in linear light.
                let lin = match &lens_gain {
                    Some(gain) => {
                        let k = gain.at((core.origin.0 + x as i64) as f32 + 0.5, gy);
                        lin.map(|c| c * k)
                    }
                    None => lin,
                };
                // Local adjustments: what the masks add to the settings at this pixel. Where
                // none reaches (and for a photo without masks) everything below is as it was.
                let here = |x: usize| (((core.origin.0 + x as i64) as f32 + 0.5) / core.full.0, gy / core.full.1);
                let more = match local {
                    Some(local) if LOCAL => {
                        let (fx, fy) = here(x);
                        local.at(fx, fy)
                    }
                    _ => None,
                };
                let (contrast, highlights, shadows, whites, blacks, texture, clarity, dehaze) = match more.as_ref().map(|more| &more.sliders) {
                    Some(more) => {
                        let sum = |own: f32, more: f32| (own + more).clamp(-LOCAL_LIMIT, LOCAL_LIMIT);
                        (
                            sum(contrast, more.contrast),
                            sum(highlights, more.highlights),
                            sum(shadows, more.shadows),
                            sum(whites, more.whites),
                            sum(blacks, more.blacks),
                            sum(texture, more.texture),
                            sum(clarity, more.clarity),
                            sum(dehaze, more.dehaze),
                        )
                    }
                    None => (contrast, highlights, shadows, whites, blacks, texture, clarity, dehaze),
                };
                let mut v = [0.0f32; 3];
                match more.as_ref().and_then(|more| more.light.as_ref()) {
                    None => {
                        for c in 0..3 {
                            v[c] = display(wb[c][0] * lin[0] + wb[c][1] * lin[1] + wb[c][2] * lin[2]);
                        }
                    }
                    // The masks' exposure and white balance, on the light the photo's own have made.
                    Some(f) => {
                        let own = [0, 1, 2].map(|c| wb[c][0] * lin[0] + wb[c][1] * lin[1] + wb[c][2] * lin[2]);
                        for c in 0..3 {
                            v[c] = display(f[c][0] * own[0] + f[c][1] * own[1] + f[c][2] * own[2]);
                        }
                    }
                }
                if let Some(calibration) = &calibration {
                    v = calibration.tint_shadows(v);
                }
                if let Some(defringe) = &defringe {
                    v = defringe.apply(v, core.luma[i] - core.fine[i]);
                }

                // Detail: colour noise reduction changes the pixel's colour, and luminance noise
                // reduction and sharpening its brightness. Both follow whatever white balance
                // and exposure have already made of the pixel.
                if let Some(chroma) = core.chroma {
                    let [red, blue] = chroma[i];
                    let source = core.luma[i];
                    let k = if source > 0.02 { (luma_in_range(v) / source).clamp(0.0, 4.0) } else { 1.0 };
                    v[0] += red * k;
                    v[2] += blue * k;
                    v[1] -= (0.2126 * red + 0.0722 * blue) / 0.7152 * k;
                }

                // Tone: luminance edits, region by region. The colour is then scaled as its
                // brightness was, channels below zero with the rest: it keeps its place
                // outside sRGB.
                let l0 = luma_in_range(v);
                let mut l = l0;
                if let Some(gain) = core.gain {
                    l *= gain[i];
                }
                if shadows != 0.0 {
                    l += shadows * 0.28 * smooth(0.0, 0.12, l0) * (1.0 - smooth(0.25, 0.62, l0));
                }
                if highlights != 0.0 {
                    l += highlights * 0.28 * smooth(0.42, 0.85, l0);
                    if hdr || highlights < 0.0 {
                        // The HDR highlight control also raises detail above reference white.
                        l += highlights * 0.85 * (l0 - 1.0).max(0.0);
                    }
                }
                if whites != 0.0 {
                    l += whites * 0.2 * smooth(0.55, 1.0, l0);
                }
                if blacks != 0.0 {
                    l += blacks * 0.16 * (1.0 - smooth(0.0, 0.32, l0));
                }

                // Presence: local contrast from the source's own detail.
                if texture != 0.0 || clarity != 0.0 {
                    // A blur its slider doesn't use may not have been worked out.
                    let fine = if texture != 0.0 { core.luma[i] - core.fine[i] } else { 0.0 };
                    let coarse = if clarity != 0.0 { core.luma[i] - core.coarse[i] } else { 0.0 };
                    let mid = (1.0 - (2.0 * l - 1.0).powi(2)).max(0.0);
                    l += texture * 1.6 * fine + clarity * 1.1 * coarse * mid;
                }
                // Local sharpness and noise, on the same fine detail, scaled as exposure has
                // scaled the pixel.
                if let Some(more) = more.as_ref().map(|more| &more.sliders)
                    && (more.sharpness != 0.0 || more.noise != 0.0)
                {
                    let source = core.luma[i];
                    let detail = source - core.fine[i];
                    let k = if source > 0.02 { (l0 / source).clamp(0.0, 4.0) } else { 1.0 };
                    let quiet = 1.0 - smooth(QUIET, EDGE, detail.abs());
                    l += (more.sharpness.clamp(-1.0, LOCAL_LIMIT) - more.noise.clamp(0.0, 1.0) * quiet) * detail * k;
                }

                let lc = l.clamp(0.0, 1.0);
                let s_curve = lc * lc * (3.0 - 2.0 * lc) - lc;
                l += contrast * 1.4 * s_curve;
                if dehaze > 0.0 {
                    l = (l - 0.07 * dehaze) / (1.0 - 0.07 * dehaze) + dehaze * 0.8 * s_curve;
                } else if dehaze < 0.0 {
                    let haze = -dehaze * 0.4;
                    l = l * (1.0 - haze) + haze * 0.82;
                }

                if l0 > 0.004 {
                    let ratio = (l / l0).clamp(0.0, 16.0);
                    for c in &mut v {
                        *c *= ratio;
                    }
                } else {
                    for c in &mut v {
                        *c += l - l0;
                    }
                }

                // Point Colour selects the result of the tone curve, mixer and saturation.
                v = match &more {
                    Some(more) => colour.apply_mixer(v, more.sliders.saturation, more.sliders.dehaze),
                    None => colour.apply_mixer(v, 0.0, 0.0),
                };

                if let Some(swatches) = &point_colours {
                    v = super::point_colour::apply(v, swatches, 1.0);
                }
                if LOCAL && let Some(local) = local && !local.point_colours.is_empty() {
                    let (fx, fy) = here(x);
                    for (index, strength, swatches) in &local.point_colours {
                        let weight = local.field.weight(*index, fx, fy) * strength;
                        if weight > 0.0 {
                            v = super::point_colour::apply(v, swatches, weight);
                        }
                    }
                }

                if !core.point_input {
                    v = colour.apply_grade(v);
                }

                // The profile's look, over everything the sliders have done.
                if let Some((look, amount)) = &look {
                    v = look.apply(v, *amount);
                }

                // Post-crop vignette.
                if let Some(vignette) = &vignette {
                    let (nx, ny) = frame.at((core.origin.0 + x as i64) as f32 + 0.5, gy);
                    v = vignette.apply(v, vignette.strength(nx, ny, frame.aspect()));
                }

                // The mask being shown, as a tint over the finished pixel.
                if LOCAL
                    && let Some(local) = local
                    && let Some((index, colour, strength)) = local.overlay
                {
                    let (fx, fy) = here(x);
                    let a = local.field.weight(index, fx, fy) * strength;
                    if a > 0.0 {
                        for c in 0..3 {
                            // What the pixel has below zero fades out as the tint comes in,
                            // so the edge of a mask shows no step on a colour outside sRGB.
                            let own = v[c].clamp(0.0, 1.0);
                            v[c] = own + (colour[c] - own) * a + v[c].min(0.0) * (1.0 - a);
                        }
                    }
                }

                // Into the target's colour space: for sRGB that is the clamp alone.
                let v = if hdr {
                    v.map(|c| super::hdr::pack(srgb_to_linear(c.max(0.0))))
                } else if WIDE {
                    target.encode(v)
                } else {
                    v.map(|c| c.clamp(0.0, 1.0))
                };
                if deep {
                    let o = &mut row[x * 6..x * 6 + 6];
                    for c in 0..3 {
                        let q = (v[c] * 65535.0 + 0.5) as u16;
                        o[c * 2..c * 2 + 2].copy_from_slice(&q.to_le_bytes());
                    }
                    continue;
                }
                let q = v.map(|c| (c * 255.0 + 0.5) as u8);
                let o = &mut row[x * 4..x * 4 + 4];
                o[0] = q[2];
                o[1] = q[1];
                o[2] = q[0];
                o[3] = 255;
                let hist = &mut out.histogram;
                hist.r[q[0] as usize >> 2] += 1;
                hist.g[q[1] as usize >> 2] += 1;
                hist.b[q[2] as usize >> 2] += 1;
                if q[0] == 0 && q[1] == 0 && q[2] == 0 {
                    out.low += 1;
                }
                if q[0] == 255 || q[1] == 255 || q[2] == 255 {
                    out.high += 1;
                }
            }
        }
        out
    });

    let mut histogram = Histogram::empty();
    let (mut low, mut high) = (0, 0);
    for band in bands {
        for i in 0..HISTOGRAM_BINS {
            histogram.r[i] += band.histogram.r[i];
            histogram.g[i] += band.histogram.g[i];
            histogram.b[i] += band.histogram.b[i];
        }
        low += band.low;
        high += band.high;
    }
    // Flag clipping once more than 0.2% of the frame is pinned.
    let limit = (w * h) as f32 * 0.002;
    histogram.clipped_shadows = low as f32 > limit;
    histogram.clipped_highlights = high as f32 > limit;
    Developed { width: w as u32, height: h as u32, bgra, histogram }
}

/// Auto tone from the source's luminance distribution: centre the midtones, set the white and black
/// points, and open shadows or recover highlights where the frame needs it.
pub fn auto_tone(prepared: &Prepared, current: &Settings) -> Settings {
    let positive = prepared.positive(current);
    current.with(&auto_tone_adjustments(positive.as_deref().unwrap_or(prepared)))
}

pub(crate) fn auto_tone_adjustments(prepared: &Prepared) -> [(Param, f32); 7] {
    let mut counts = [0u32; 256];
    for &l in &prepared.luma {
        counts[(l.clamp(0.0, 1.0) * 255.0) as usize] += 1;
    }
    let total = prepared.luma.len() as f32;
    let percentile = |p: f32| {
        let target = total * p;
        let mut seen = 0.0;
        for (i, &c) in counts.iter().enumerate() {
            seen += c as f32;
            if seen >= target {
                return i as f32 / 255.0;
            }
        }
        1.0
    };
    // Move the midtones most of the way to middle grey, but never by more than a stop: a dark
    // frame such as a sunset should stay a sunset.
    let p50 = percentile(0.50);
    let full = (srgb_to_linear(0.44) / srgb_to_linear(p50.max(0.02))).log2();
    // Keep the brightest 1% below white; Highlights recovers the rest.
    let headroom = (srgb_to_linear(0.97) / srgb_to_linear(percentile(0.99).max(0.02))).log2();
    let exposure = (((full * 0.7).min(headroom)).clamp(-1.0, 1.0) * 20.0).round() / 20.0;
    // Place the white and black points on the distribution as that exposure leaves it.
    let gain = 2f32.powf(exposure);
    let after = |p: f32| linear_to_srgb(srgb_to_linear(percentile(p)) * gain);
    let (p01, p10, p90, p99, p995) =
        (after(0.01), after(0.10), after(0.90), after(0.99), after(0.995));
    let round = |v: f32| v.round();
    [
        (Param::Exposure, exposure),
        (Param::Contrast, 8.0),
        (
            Param::Highlights,
            round(-((p90 - 0.68) * 180.0).max((p995 - 0.9) * 250.0).clamp(0.0, 70.0)),
        ),
        (Param::Shadows, round(((0.26 - p10) * 120.0).clamp(0.0, 40.0))),
        (Param::Whites, round(((0.95 - p99) * 110.0).clamp(-40.0, 30.0))),
        (Param::Blacks, round(((0.03 - p01) * 220.0).clamp(-40.0, 20.0))),
        (Param::Vibrance, 12.0),
    ]
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// Linear light to the sRGB transfer curve (no clamping).
pub fn encode_srgb(v: f32) -> f32 {
    linear_to_srgb(v)
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Clipping marks land on exactly the pixels the histogram counts as clipped: any channel
    /// at 255 (red), or all channels at 0 (blue), and only for the ends asked for.
    #[test]
    fn clipping_marks_paint_blown_and_crushed_pixels() {
        let pixels: [[u8; 3]; 5] = [[0, 0, 0], [255, 10, 10], [10, 255, 255], [1, 0, 0], [254, 254, 254]];
        let image = || Developed {
            width: 5,
            height: 1,
            bgra: pixels.iter().flat_map(|p| [p[2], p[1], p[0], 255]).collect(),
            histogram: Histogram::empty(),
        };
        let rgb = |d: &Developed| d.bgra.chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect::<Vec<_>>();
        let (red, blue) = ([255, 0, 0], [0, 0, 255]);
        let mut both = image();
        mark_clipping(&mut both, ClipOverlay { shadows: true, highlights: true, ..Default::default() });
        assert_eq!(rgb(&both), [blue, red, red, [1, 0, 0], [254, 254, 254]]);
        assert!(both.bgra.chunks_exact(4).all(|p| p[3] == 255));
        let mut highlights = image();
        mark_clipping(&mut highlights, ClipOverlay { shadows: false, highlights: true, ..Default::default() });
        assert_eq!(rgb(&highlights), [[0, 0, 0], red, red, [1, 0, 0], [254, 254, 254]]);
        let mut custom = image();
        mark_clipping(&mut custom, ClipOverlay {
            shadows: true, highlights: true, shadow_color: [0, 255, 255], highlight_color: [255, 255, 0],
        });
        assert_eq!(rgb(&custom), [[0, 255, 255], [255, 255, 0], [255, 255, 0], [1, 0, 0], [254, 254, 254]]);
        let mut none = image();
        mark_clipping(&mut none, ClipOverlay::default());
        assert_eq!(rgb(&none), pixels);
    }
    use crate::imaging::{Prepared, SourceImage, region_apron, scene};
    use std::sync::Arc;

    fn hero() -> Prepared {
        Prepared::new(Arc::new(scene::sample(0).render(240, 160)))
    }

    fn mean(d: &Developed) -> f32 {
        let sum: u64 = d.bgra.chunks_exact(4).map(|p| p[1] as u64).sum();
        sum as f32 / (d.width * d.height) as f32
    }

    #[test]
    fn default_settings_round_trip_the_source() {
        let p = hero();
        let d = develop(&p, &Settings::default(), DEFAULT_WHITE);
        let src = &p.source.rgb;
        let max_diff = d
            .bgra
            .chunks_exact(4)
            .zip(src.chunks_exact(3))
            .map(|(o, s)| (o[2] as i32 - s[0] as i32).abs().max((o[0] as i32 - s[2] as i32).abs()))
            .max()
            .unwrap();
        assert!(max_diff <= 1, "identity develop drifted by {max_diff}");
    }

    #[test]
    fn exposure_brightens_and_black_and_white_desaturates() {
        let p = hero();
        let base = mean(&develop(&p, &Settings::default(), DEFAULT_WHITE));
        let bright = mean(&develop(&p, &Settings::default().with(&[(Param::Exposure, 1.0)]), DEFAULT_WHITE));
        assert!(bright > base + 10.0);
        let mut bw = Settings::default();
        bw.bw = true;
        let d = develop(&p, &bw, DEFAULT_WHITE);
        assert!(d.bgra.chunks_exact(4).all(|px| px[0] == px[1] && px[1] == px[2]));
    }

    /// Tiles developed from regions (with their apron) match the whole image developed at once,
    /// with every neighbourhood and position-dependent stage on.
    #[test]
    fn regions_match_the_whole_image() {
        let source = Arc::new(scene::sample(3).render(960, 640));
        let whole = Prepared::new(source.clone());
        let settings = Settings::default().with(&[
            (Param::Texture, 60.0),
            (Param::Clarity, 50.0),
            (Param::Vignette, -40.0),
            (Param::Exposure, 0.4),
            (Param::Shadows, 30.0),
        ]);
        let expected = develop(&whole, &settings, DEFAULT_WHITE);
        let apron = region_apron(960);
        // An interior tile, away from the image edges where clamping differs.
        let (tx, ty, tw, th) = (300i64, 200i64, 160u32, 120u32);
        let (rx, ry) = (tx - apron as i64, ty - apron as i64);
        let (rw, rh) = (tw + 2 * apron, th + 2 * apron);
        let mut rgb = Vec::new();
        for y in ry..ry + rh as i64 {
            let start = ((y as usize) * 960 + rx as usize) * 3;
            rgb.extend_from_slice(&source.rgb[start..start + rw as usize * 3]);
        }
        let region = SourceImage { width: rw, height: rh, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let tile = develop_region(&region, apron, (rx, ry), (960, 640), &whole, &settings, DEFAULT_WHITE);
        assert_eq!((tile.width, tile.height), (tw, th));
        let mut worst = 0;
        for y in 0..th as usize {
            for x in 0..tw as usize {
                let a = &tile.bgra[(y * tw as usize + x) * 4..][..3];
                let b = &expected.bgra[((ty as usize + y) * 960 + tx as usize + x) * 4..][..3];
                worst = worst.max(a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap());
            }
        }
        assert!(worst <= 1, "tile differs from the whole image by {worst}/255");
    }

    /// The tone curve runs after the tone sliders and before the colour stage, in the preview,
    /// the 16-bit export and the zoom tiles alike.
    #[test]
    fn the_tone_curve_applies_before_colour_and_can_be_switched_off() {
        use crate::imaging::curve::{Channel, PointCurve};
        let p = hero();
        let base = develop(&p, &Settings::default(), DEFAULT_WHITE);
        // A point curve that halves everything: every channel of every pixel, to rounding.
        let mut halved = Settings::default();
        *halved.curve.point_mut(Channel::Rgb) = PointCurve::from_points(&[(0, 0), (255, 128)]);
        let d = develop(&p, &halved, DEFAULT_WHITE);
        let worst = d
            .bgra
            .chunks_exact(4)
            .zip(base.bgra.chunks_exact(4))
            .flat_map(|(o, b)| (0..3).map(move |c| (o[c] as f32 - b[c] as f32 * 128.0 / 255.0).abs()))
            .fold(0.0f32, f32::max);
        assert!(worst <= 1.0, "the halving curve is off by {worst}");
        // A parametric lift brightens; switched off, the photo is as it was but the value stays.
        let mut lifted = Settings::default().with(&[(Param::CurveLights, 80.0), (Param::CurveDarks, 40.0)]);
        assert!(mean(&develop(&p, &lifted, DEFAULT_WHITE)) > mean(&base) + 5.0);
        lifted.curve.enabled = false;
        assert_eq!(develop(&p, &lifted, DEFAULT_WHITE).bgra, base.bgra);
        assert!(!lifted.is_default());
        // A red-only curve leaves a black & white photo neutral: the colour stage comes after.
        let mut red = Settings::default();
        *red.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(0, 60), (255, 255)]);
        let tinted = develop(&p, &red, DEFAULT_WHITE);
        assert!(tinted.bgra.chunks_exact(4).zip(base.bgra.chunks_exact(4)).all(|(o, b)| o[2] >= b[2] && o[0] == b[0]));
        red.bw = true;
        assert!(develop(&p, &red, DEFAULT_WHITE).bgra.chunks_exact(4).all(|px| px[0] == px[1] && px[1] == px[2]));
        // Export sees the same curve.
        let deep = develop16(&p, &halved, DEFAULT_WHITE);
        let pixel = (deep.width * deep.height / 2 + deep.width / 3) as usize;
        let (a, b) = (deep.rgb[pixel * 3] as f32 / 257.0, d.bgra[pixel * 4 + 2] as f32);
        assert!((a - b).abs() <= 1.0, "16-bit {a} against 8-bit {b}");
    }

    /// The mixer sits in the colour stage: Blue luminance darkens the hero frame's sky and leaves
    /// its warm sun alone, and in black & white the grey mix decides how light the sky comes out.
    #[test]
    fn the_mixer_works_on_colours_in_the_photo() {
        use crate::imaging::mixer::{Band, Mix, hue_chroma};
        let p = hero();
        let base = develop(&p, &Settings::default(), DEFAULT_WHITE);
        let blue = Param::Mix(Mix::Luminance, Band::Blue);
        let darker = develop(&p, &Settings::default().with(&[(blue, -100.0)]), DEFAULT_WHITE);
        let rgb = |d: &Developed, i: usize| [d.bgra[i * 4 + 2], d.bgra[i * 4 + 1], d.bgra[i * 4]].map(|c| c as f32 / 255.0);
        let (mut blues, mut warms) = (0, 0);
        for i in 0..(base.width * base.height) as usize {
            let (before, after) = (rgb(&base, i), rgb(&darker, i));
            let (hue, chroma) = hue_chroma(before);
            if chroma > 0.15 && (228.0..246.0).contains(&hue) {
                blues += 1;
                assert!(luma(after) < luma(before) * 0.85, "a blue pixel stayed bright: {before:?} to {after:?}");
            } else if chroma > 0.25 && (10.0..90.0).contains(&hue) {
                warms += 1;
                assert_eq!(after, before, "a warm pixel changed");
            }
        }
        assert!(blues > 500 && warms > 500, "the frame has both: {blues} blue, {warms} warm");
        // Black & white: the same slider does nothing, the grey mix does.
        let mut bw = Settings::default().with(&[(blue, -100.0)]);
        bw.bw = true;
        let plain = develop(&p, &bw, DEFAULT_WHITE);
        bw.set(Param::Mix(Mix::Grey, Band::Blue), -100.0);
        let mixed = develop(&p, &bw, DEFAULT_WHITE);
        assert!(mixed.bgra.chunks_exact(4).all(|px| px[0] == px[1] && px[1] == px[2]));
        assert!(mean(&mixed) < mean(&plain) - 3.0, "{} against {}", mean(&mixed), mean(&plain));
        let mut plain_bw = Settings::default();
        plain_bw.bw = true;
        assert_eq!(plain.bgra, develop(&p, &plain_bw, DEFAULT_WHITE).bgra);
        // Switched off, the photo is as it was; every parameter has its own slot.
        bw.mixer_on = false;
        assert_eq!(develop(&p, &bw, DEFAULT_WHITE).bgra, plain.bgra);
        assert_eq!(Param::ALL.iter().map(|p| p.index()).collect::<std::collections::HashSet<_>>().len(), COUNT);
        assert_eq!(Param::ALL.iter().map(|p| p.key()).collect::<std::collections::HashSet<_>>().len(), COUNT);
        assert_eq!((Param::COLOUR_MIX[0], Param::GREY_MIX[7]), (Param::Mix(Mix::Hue, Band::Red), Param::Mix(Mix::Grey, Band::Magenta)));
    }

    /// The grade comes last in the colour stage, so it tints a black & white photo too (split
    /// toning), and it reaches the 16-bit export.
    #[test]
    fn the_grade_tints_colour_and_black_and_white() {
        use crate::imaging::grading::{Part, Zone};
        let p = hero();
        let tone = [
            (Param::Grade(Zone::Shadows, Part::Hue), 225.0),
            (Param::Grade(Zone::Shadows, Part::Saturation), 70.0),
            (Param::Grade(Zone::Highlights, Part::Hue), 40.0),
            (Param::Grade(Zone::Highlights, Part::Saturation), 70.0),
        ];
        let mut bw = Settings::default();
        bw.bw = true;
        let plain = develop(&p, &bw, DEFAULT_WHITE);
        let toned = develop(&p, &bw.with(&tone), DEFAULT_WHITE);
        // Dark greys lean blue and light greys lean orange; brightness stays put.
        let (mut cool, mut warm, mut drift) = (0, 0, 0.0f32);
        for (a, b) in plain.bgra.chunks_exact(4).zip(toned.bgra.chunks_exact(4)) {
            let grey = a[1];
            if (30..90).contains(&grey) && b[0] > b[2] + 6 {
                cool += 1;
            } else if (170..235).contains(&grey) && b[2] > b[0] + 6 {
                warm += 1;
            }
            let after = luma([b[2], b[1], b[0]].map(|c| c as f32 / 255.0));
            drift = drift.max((after - luma([grey as f32 / 255.0; 3])).abs());
        }
        assert!(cool > 2000 && warm > 500, "{cool} cool shadows, {warm} warm highlights");
        assert!(drift < 0.02, "the tint moved brightness by {drift}");
        // In colour the same grade shifts the photo; switched off it doesn't; and export sees it.
        let base = develop(&p, &Settings::default(), DEFAULT_WHITE);
        let mut graded = Settings::default().with(&tone);
        assert_ne!(develop(&p, &graded, DEFAULT_WHITE).bgra, base.bgra);
        let deep = develop16(&p, &graded, DEFAULT_WHITE);
        let eight = develop(&p, &graded, DEFAULT_WHITE);
        let pixel = (deep.width * deep.height / 2 + deep.width / 3) as usize;
        assert!((deep.rgb[pixel * 3 + 2] as f32 / 257.0 - eight.bgra[pixel * 4] as f32).abs() <= 1.0);
        graded.grade_on = false;
        assert_eq!(develop(&p, &graded, DEFAULT_WHITE).bgra, base.bgra);
        // Blending rests at 50, everything else at 0, and a default photo is unedited.
        assert_eq!(Settings::default().get(Param::GradeBlending), 50.0);
        assert!(Settings::default().is_default() && Param::GRADE.len() == 14);
        assert_eq!(Param::Grade(Zone::Shadows, Part::Hue).format(225.0), "225°");
        assert_eq!((Param::GradeBlending.format(50.0), Param::GradeBalance.format(15.0)), ("50".to_string(), "+15".to_string()));
    }

    /// Sharpening and noise reduction happen at the photo's own size: in full on a full-size
    /// develop (the export and 1:1), barely at all on a small preview. Tiles developed with them
    /// on still match the whole image, and the mask can be shown in place of the photo.
    #[test]
    fn detail_applies_at_full_size_and_tiles_still_meet() {
        let full = Arc::new(scene::sample(3).render(960, 640).at_scale(1.0));
        let whole = Prepared::new(full.clone());
        let base = develop(&whole, &Settings::default(), DEFAULT_WHITE);
        // (Detail at 100 so the sample's fine grain counts: at its default it is held back.)
        let sharp =
            Settings::default().with(&[(Param::SharpenAmount, 90.0), (Param::SharpenRadius, 1.2), (Param::SharpenDetail, 100.0)]);
        let sharpened = develop(&whole, &sharp, DEFAULT_WHITE);
        // Neighbouring pixels differ more once sharpened.
        let roughness = |d: &Developed| -> f64 {
            d.bgra.chunks_exact(4).zip(d.bgra.chunks_exact(4).skip(1)).map(|(a, b)| (a[1] as f64 - b[1] as f64).abs()).sum::<f64>()
                / (d.width * d.height) as f64
        };
        assert!(roughness(&sharpened) > roughness(&base) * 1.3, "{} against {}", roughness(&sharpened), roughness(&base));
        // Noise reduction takes the grain back out; switched off, the photo is as it was.
        let mut clean = Settings::default().with(&[(Param::NoiseLuminance, 80.0), (Param::NoiseColor, 50.0)]);
        assert!(roughness(&develop(&whole, &clean, DEFAULT_WHITE)) < roughness(&base) * 0.8);
        clean.detail_on = false;
        assert_eq!(develop(&whole, &clean, DEFAULT_WHITE).bgra, base.bgra);
        // The same pixels as a fifth-size preview of something larger: a one-pixel radius is
        // far below a pixel there, and nothing is done.
        let small = Prepared::new(Arc::new(scene::sample(3).render(960, 640).at_scale(0.2)));
        assert_eq!(develop(&small, &sharp, DEFAULT_WHITE).bgra, base.bgra);
        // The export gets it too.
        let deep = develop16(&whole, &sharp, DEFAULT_WHITE);
        let pixel = (deep.width * (deep.height / 2) + deep.width / 3) as usize;
        assert!((deep.rgb[pixel * 3 + 1] as f32 / 257.0 - sharpened.bgra[pixel * 4 + 1] as f32).abs() <= 1.0);

        // A tile with everything on, against the whole image.
        let settings = Settings::default().with(&[
            (Param::SharpenAmount, 80.0),
            (Param::SharpenMasking, 30.0),
            (Param::NoiseLuminance, 40.0),
            (Param::NoiseColor, 30.0),
            (Param::NoiseColorSmoothness, 0.0),
            (Param::Texture, 30.0),
        ]);
        let expected = develop(&whole, &settings, DEFAULT_WHITE);
        let apron = region_apron(960);
        let (tx, ty, tw, th) = (300i64, 200i64, 160u32, 120u32);
        let (rx, ry) = (tx - apron as i64, ty - apron as i64);
        let (rw, rh) = (tw + 2 * apron, th + 2 * apron);
        let mut rgb = Vec::new();
        for y in ry..ry + rh as i64 {
            let start = ((y as usize) * 960 + rx as usize) * 3;
            rgb.extend_from_slice(&full.rgb[start..start + rw as usize * 3]);
        }
        let region = SourceImage { width: rw, height: rh, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let tile = develop_region(&region, apron, (rx, ry), (960, 640), &whole, &settings, DEFAULT_WHITE);
        let mut worst = 0;
        for y in 0..th as usize {
            for x in 0..tw as usize {
                let a = &tile.bgra[(y * tw as usize + x) * 4..][..3];
                let b = &expected.bgra[((ty as usize + y) * 960 + tx as usize + x) * 4..][..3];
                worst = worst.max(a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap());
            }
        }
        assert!(worst <= 2, "the tile differs from the whole image by {worst}/255");

        // The mask in place of the photo: greys only, the same in a tile, and darker overall
        // the more Masking there is.
        let masked = Settings::default().with(&[(Param::SharpenAmount, 80.0), (Param::SharpenMasking, 100.0)]);
        let mask = develop_showing(&whole, &masked, DEFAULT_WHITE, Show::SharpenMask);
        assert!(mask.bgra.chunks_exact(4).all(|px| px[0] == px[1] && px[1] == px[2] && px[3] == 255));
        let black = mask.bgra.chunks_exact(4).filter(|px| px[0] == 0).count() as f32 / (mask.width * mask.height) as f32;
        assert!(black > 0.3, "only {black} of the mask is black at Masking 100");
        let open = develop_showing(&whole, &Settings::default(), DEFAULT_WHITE, Show::SharpenMask);
        assert!(open.bgra.chunks_exact(4).all(|px| px[0] == 255), "no Masking: everything is sharpened");
        let tile_mask = develop_region_showing(&region, apron, (rx, ry), (960, 640), &whole, &masked, DEFAULT_WHITE, Show::SharpenMask);
        let agree = (0..th as usize)
            .flat_map(|y| (0..tw as usize).map(move |x| (x, y)))
            .all(|(x, y)| (tile_mask.bgra[(y * tw as usize + x) * 4] as i32 - mask.bgra[((ty as usize + y) * 960 + tx as usize + x) * 4] as i32).abs() <= 2);
        assert!(agree, "the tile's mask is the whole image's");
        assert_eq!(Param::SharpenRadius.format(1.25), "1.2");
        assert_eq!((Param::SharpenRadius.default_value(), Param::SharpenAmount.format(40.0)), (1.0, "40".to_string()));
    }

    /// The backlog's checks for L22: switching profiles changes the look without moving a
    /// slider; and a profile, calibration, the vignette's styles and grain all reach the 1:1
    /// tiles and the 16-bit export as they reach the preview, grain pixel for pixel.
    #[test]
    fn a_profile_changes_the_look_and_the_effects_reach_every_path() {
        let full = Arc::new(scene::sample(3).render(960, 640).at_scale(1.0));
        let whole = Prepared::new(full.clone());
        let base = develop(&whole, &Settings::default(), DEFAULT_WHITE);
        let colour = |d: &Developed| {
            d.bgra.chunks_exact(4).map(|p| (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) as f64).sum::<f64>() / (d.width * d.height) as f64
        };
        // A profile is not a slider: everything is at rest, and the photo looks different.
        let mut vivid = Settings::default();
        vivid.profile = "vivid";
        assert!(Param::ALL.iter().all(|&p| vivid.get(p) == p.default_value()));
        let punchy = develop(&whole, &vivid, DEFAULT_WHITE);
        assert!(colour(&punchy) > colour(&base) * 1.15, "{} against {}", colour(&punchy), colour(&base));
        // Amount: none of it is the photo as it was, half of it is half way there.
        vivid.set(Param::ProfileAmount, 0.0);
        assert_eq!(develop(&whole, &vivid, DEFAULT_WHITE).bgra, base.bgra);
        vivid.set(Param::ProfileAmount, 50.0);
        let half = colour(&develop(&whole, &vivid, DEFAULT_WHITE));
        assert!(half > colour(&base) && half < colour(&punchy));
        // A black & white profile is grey without the Treatment being touched.
        let mut mono = Settings::default();
        mono.profile = "bw-red";
        assert!(!mono.bw && colour(&develop(&whole, &mono, DEFAULT_WHITE)) < 0.5);
        // The camera's profile on a photo that carries no camera rendering changes nothing.
        let mut camera = Settings::default();
        camera.profile = crate::imaging::profile::CAMERA;
        assert_eq!(develop(&whole, &camera, DEFAULT_WHITE).bgra, base.bgra);
        // Calibration moves colours and leaves a default photo alone when switched off.
        let mut calibrated = Settings::default().with(&[(Param::CalBlueHue, 80.0), (Param::CalRedSaturation, 60.0), (Param::CalShadowTint, 40.0)]);
        assert_ne!(develop(&whole, &calibrated, DEFAULT_WHITE).bgra, base.bgra);
        calibrated.calibration_on = false;
        assert_eq!(develop(&whole, &calibrated, DEFAULT_WHITE).bgra, base.bgra);

        // Everything at once, cropped, against a tile of the same photo and its export.
        let mut settings = Settings::default().with(&[
            (Param::ProfileAmount, 140.0),
            (Param::Vignette, -60.0),
            (Param::VignetteMidpoint, 30.0),
            (Param::VignetteRoundness, 40.0),
            (Param::VignetteFeather, 70.0),
            (Param::VignetteHighlights, 50.0),
            (Param::GrainAmount, 50.0),
            (Param::GrainSize, 40.0),
            (Param::CalGreenHue, -40.0),
            (Param::CalShadowTint, -30.0),
        ]);
        settings.profile = "teal-amber";
        settings.effects.style = crate::imaging::effects::VignetteStyle::HighlightPriority;
        settings.crop = Crop { left: 0.1, top: 0.125, right: 0.9, bottom: 0.875, angle: 0.0 };
        let expected = develop(&whole, &settings, DEFAULT_WHITE);
        assert_eq!((expected.width, expected.height), (768, 480));
        let apron = region_apron(960);
        let (tx, ty, tw, th) = (300i64, 200i64, 160u32, 120u32);
        let (rx, ry) = (tx - apron as i64, ty - apron as i64);
        let (rw, rh) = (tw + 2 * apron, th + 2 * apron);
        let mut rgb = Vec::new();
        for y in ry..ry + rh as i64 {
            let start = ((y as usize) * 960 + rx as usize) * 3;
            rgb.extend_from_slice(&full.rgb[start..start + rw as usize * 3]);
        }
        let region = SourceImage { width: rw, height: rh, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let tile = develop_region(&region, apron, (rx, ry), (960, 640), &whole, &settings, DEFAULT_WHITE);
        // The crop starts 96 pixels in and 80 down.
        let mut worst = 0;
        for y in 0..th as usize {
            for x in 0..tw as usize {
                let a = &tile.bgra[(y * tw as usize + x) * 4..][..3];
                let b = &expected.bgra[((ty as usize - 80 + y) * 768 + tx as usize - 96 + x) * 4..][..3];
                worst = worst.max(a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap());
            }
        }
        assert!(worst <= 2, "the tile differs from the whole photo by {worst}/255");
        let deep = develop16(&whole, &settings, DEFAULT_WHITE);
        assert_eq!((deep.width, deep.height), (768, 480));
        let off = (0..768 * 480).filter(|i| (deep.rgb[i * 3 + 1] as f32 / 257.0 - expected.bgra[i * 4 + 1] as f32).abs() > 2.0).count();
        assert!(off < 768 * 480 / 500, "{off} pixels of the export differ from the preview");
        // The Effects switch takes the vignette and the grain away and leaves the rest.
        let (mut without, mut none) = (settings, settings);
        without.set(Param::Vignette, 0.0);
        without.set(Param::GrainAmount, 0.0);
        none.effects.on = false;
        assert_eq!(develop(&whole, &none, DEFAULT_WHITE).bgra, develop(&whole, &without, DEFAULT_WHITE).bgra);
    }

    #[test]
    fn histogram_counts_every_pixel() {
        let p = hero();
        let d = develop(&p, &Settings::default(), DEFAULT_WHITE);
        assert_eq!(d.histogram.r.iter().sum::<u32>(), d.width * d.height);
    }

    #[test]
    fn auto_tone_keeps_the_hero_frame_out_of_clipping() {
        let p = hero();
        let auto = auto_tone(&p, &Settings::default());
        assert!(auto.get(Param::Exposure).abs() <= 1.0);
        let d = develop(&p, &auto, DEFAULT_WHITE);
        // The sun's core may clip a channel, as a real sunset does; nothing larger may go white.
        let white = d.bgra.chunks_exact(4).filter(|px| px[..3].iter().all(|&c| c >= 250)).count();
        let fraction = white as f32 / (d.width * d.height) as f32;
        assert!(fraction < 0.01, "auto tone blew out {:.1}% of the frame: {auto:?}", fraction * 100.0);
    }

    #[test]
    fn formats_match_the_design() {
        assert_eq!(Param::Temp.format_for(8.0, Some((5450.0, 0.0))), "5970 K");
        assert_eq!(Param::Temp.format(8.0), "+8");
        assert_eq!(Param::Tint.format_for(4.0, Some((5000.0, 10.0))), "+14");
        assert_eq!(Param::Exposure.format(0.35), "+0.35");
        assert_eq!(Param::Highlights.format(-42.0), "-42");
        assert_eq!(Param::Vibrance.format(16.0), "+16");
    }

    // --- Local adjustments (L26) ---------------------------------------------------------

    use crate::imaging::masks::tests::{brush, linear, mask, radial, stroke, three};
    use crate::imaging::masks::{Blend, Component, Mask, Masks};

    /// A photo with some colour and fine detail everywhere, and nothing near black or white.
    fn toned(w: u32, h: u32) -> Prepared {
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let rough = (crate::imaging::noise::hash(x, y) - 0.5) * 12.0;
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                rgb.extend([110.0 + 40.0 * fx + rough, 100.0 + 30.0 * fy + rough, 80.0 + 15.0 * (fx + fy) + rough].map(|v| v as u8));
            }
        }
        Prepared::new(Arc::new(SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }))
    }

    #[test]
    fn photo_backlog_mask_amount_preserves_coverage_and_round_trips() {
        let source = crate::imaging::scene::sample(0).render(96, 64);
        let prepared = Prepared::new(std::sync::Arc::new(source));
        let mut masks = crate::imaging::masks::tests::three();
        let original = with_masks(masks.clone());
        let render = |settings| develop(&prepared, &settings, DEFAULT_WHITE).bgra;
        let baseline = render(original);
        let mut off = masks.clone();
        off.masks[0].on = false;
        masks.masks[0].adjust.set_amount(0.0);
        assert_eq!(render(with_masks(masks.clone())), render(with_masks(off)));
        masks.masks[0].adjust.set_amount(200.0);
        let stronger = with_masks(masks.clone());
        assert_ne!(render(stronger), baseline);
        let saved = Masks::from_json(&masks.to_json());
        assert_eq!(saved, masks.canonical());
        let mut restored = saved;
        restored.masks[0].adjust.set_amount(100.0);
        assert_eq!(with_masks(restored), original);
    }

    fn with_masks(masks: Masks) -> Settings {
        Settings { masks: MaskSet::of(masks), ..Settings::default() }
    }

    /// A mask over the whole photo: no components, turned over.
    fn everywhere(adjust: &[(Local, f32)]) -> Mask {
        Mask { invert: true, ..mask("Everywhere", vec![], adjust) }
    }

    /// The pixel at a place given in fractions, as red, green and blue.
    fn at(d: &Developed, fx: f32, fy: f32) -> [i32; 3] {
        let (x, y) = ((fx * d.width as f32) as usize, (fy * d.height as f32) as usize);
        let p = &d.bgra[(y * d.width as usize + x) * 4..][..3];
        [p[2] as i32, p[1] as i32, p[0] as i32]
    }

    fn brightness(p: [i32; 3]) -> f32 {
        luma(p.map(|c| c as f32))
    }

    fn chroma(p: [i32; 3]) -> i32 {
        p.iter().max().unwrap() - p.iter().min().unwrap()
    }

    /// The most any channel of any pixel differs between two develops.
    fn worst(a: &Developed, b: &Developed) -> i32 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.bgra.iter().zip(&b.bgra).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap()
    }

    /// The backlog's check, part 1: a radial mask on a face, a linear gradient over the sky
    /// and a brushed edit each change their own part of the photo, add up where they meet,
    /// and leave the rest exactly as it was.
    #[test]
    fn a_radial_a_gradient_and_a_brushed_mask_combine() {
        let p = toned(300, 200);
        let plain = develop(&p, &Settings::default(), DEFAULT_WHITE);
        let all = develop(&p, &with_masks(three()), DEFAULT_WHITE);
        let only = |i: usize| develop(&p, &with_masks(Masks { masks: vec![three().masks[i].clone()] }), DEFAULT_WHITE);
        let (face_only, brush_only) = (only(0), only(2));
        let (face, sky, brushed, both, outside) = ((0.24, 0.7), (0.6, 0.05), (0.7, 0.7), (0.36, 0.7), (0.1, 0.5));

        // Deep in the face: a stop brighter, every channel, and nothing else has touched it.
        let (was, now) = (at(&plain, face.0, face.1), at(&all, face.0, face.1));
        assert!((0..3).all(|c| now[c] > was[c] + 25), "{was:?} -> {now:?}");
        assert_eq!(now, at(&face_only, face.0, face.1));
        // Deep in the sky: a stop darker, and bluer (more blue for its red).
        let (was, now) = (at(&plain, sky.0, sky.1), at(&all, sky.0, sky.1));
        assert!(brightness(now) < brightness(was) - 20.0, "{was:?} -> {now:?}");
        assert!(now[2] * was[0] > was[2] * now[0] * 11 / 10, "{was:?} -> {now:?}");
        // Under the brush: more saturated, about as bright.
        let (was, now) = (at(&plain, brushed.0, brushed.1), at(&all, brushed.0, brushed.1));
        assert!(chroma(now) > chroma(was) * 14 / 10 && (brightness(now) - brightness(was)).abs() < 3.0, "{was:?} -> {now:?}");
        assert_eq!(now, at(&brush_only, brushed.0, brushed.1));
        // Where the brush runs through the face: both. Brighter than the brush alone leaves
        // it, more saturated than the radial alone leaves it.
        let now = at(&all, both.0, both.1);
        let (bright, vivid) = (at(&face_only, both.0, both.1), at(&brush_only, both.0, both.1));
        assert!(brightness(now) > brightness(vivid) + 25.0 && chroma(now) > chroma(bright) * 14 / 10, "{now:?} {bright:?} {vivid:?}");
        // Outside all three: the very same bytes, there and wherever no mask reaches.
        assert_eq!(at(&all, outside.0, outside.1), at(&plain, outside.0, outside.1));
        let field = Field::new(&three(), 1.5, Some(&p.source));
        let (mut untouched, mut changed) = (0, 0);
        for y in 0..200 {
            for x in 0..300 {
                let (fx, fy) = ((x as f32 + 0.5) / 300.0, (y as f32 + 0.5) / 200.0);
                let i = (y * 300 + x) * 4;
                if (0..3).all(|m| field.weight(m, fx, fy) == 0.0) {
                    untouched += 1;
                    assert_eq!(all.bgra[i..i + 4], plain.bgra[i..i + 4], "at {x}, {y}");
                } else if all.bgra[i..i + 4] != plain.bgra[i..i + 4] {
                    changed += 1;
                }
            }
        }
        assert!(untouched > 15_000 && changed > 15_000, "{untouched} untouched, {changed} changed");
        // The histogram is of the masked photo.
        assert_eq!(all.histogram.g.iter().sum::<u32>(), 300 * 200);
        assert_ne!(all.histogram.g, plain.histogram.g);

        // The order of the masks doesn't matter (to a rounding).
        let mut reversed = three();
        reversed.masks.reverse();
        assert!(worst(&develop(&p, &with_masks(reversed), DEFAULT_WHITE), &all) <= 1);
        // The 16-bit develop gets the same masks.
        let deep = develop16(&p, &with_masks(three()), DEFAULT_WHITE);
        let off = (0..300 * 200).filter(|i| (0..3).any(|c| (deep.rgb[i * 3 + c] as f32 / 257.0 - all.bgra[i * 4 + 2 - c] as f32).abs() > 1.0)).count();
        assert_eq!(off, 0);
    }

    /// A mask that is switched off, or that changes nothing, leaves every byte as it was; so
    /// does a photo's develop when its masks are all like that (8 and 16 bits).
    #[test]
    fn masks_that_are_off_or_empty_change_no_byte() {
        let p = Prepared::new(Arc::new(scene::sample(1).render(300, 200)));
        let busy = Settings::default().with(&[
            (Param::Temp, 12.0),
            (Param::Exposure, 0.4),
            (Param::Contrast, 20.0),
            (Param::Highlights, -40.0),
            (Param::Shadows, 30.0),
            (Param::Texture, 20.0),
            (Param::Clarity, 25.0),
            (Param::Dehaze, 10.0),
            (Param::Vibrance, 20.0),
            (Param::Saturation, -10.0),
            (Param::SharpenAmount, 60.0),
            (Param::Vignette, -25.0),
        ]);
        let mut off = three();
        for mask in &mut off.masks {
            mask.on = false;
        }
        let mut idle = three();
        for mask in &mut idle.masks {
            mask.adjust = Default::default();
        }
        for base in [Settings::default(), busy] {
            let (plain, deep) = (develop(&p, &base, DEFAULT_WHITE), develop16(&p, &base, DEFAULT_WHITE));
            for masks in [off.clone(), idle.clone()] {
                let masked = Settings { masks: MaskSet::of(masks), ..base };
                assert_ne!(masked, base);
                assert!(LocalStage::new(&masked, Show::Photo, 1.5, &p.source).is_none());
                assert_eq!(develop(&p, &masked, DEFAULT_WHITE).bgra, plain.bgra);
                assert_eq!(develop16(&p, &masked, DEFAULT_WHITE).rgb, deep.rgb);
                assert_eq!((uses_fine(&masked), uses_coarse(&masked)), (uses_fine(&base), uses_coarse(&base)));
            }
        }
        // One of three switched off: the photo as the other two leave it.
        let mut two = three();
        two.masks[1].on = false;
        let mut without = three();
        without.masks.remove(1);
        assert_eq!(develop(&p, &with_masks(two), DEFAULT_WHITE).bgra, develop(&p, &with_masks(without), DEFAULT_WHITE).bgra);
        // A switched-off mask's sliders don't ask for the blurs; a live one's do.
        let texture = |on: bool| with_masks(Masks { masks: vec![Mask { on, ..everywhere(&[(Local::Noise, 30.0), (Local::Clarity, 10.0)]) }] });
        assert_eq!((uses_fine(&texture(false)), uses_coarse(&texture(false))), (false, false));
        assert_eq!((uses_fine(&texture(true)), uses_coarse(&texture(true))), (true, true));
    }

    /// A pixel is developed with the photo's settings plus each mask's, by the mask's weight:
    /// so a mask over the whole photo is the slider of the same name, and masks add up.
    #[test]
    fn a_mask_over_everything_does_what_the_slider_of_the_same_name_does() {
        let p = hero();
        let base = Settings::default().with(&[(Param::Exposure, 0.2), (Param::Contrast, 10.0), (Param::Vibrance, 15.0)]);
        let pairs = [
            (Local::Exposure, Param::Exposure, 0.8),
            (Local::Exposure, Param::Exposure, -1.5),
            (Local::Temp, Param::Temp, 40.0),
            (Local::Tint, Param::Tint, -35.0),
            (Local::Contrast, Param::Contrast, 45.0),
            (Local::Highlights, Param::Highlights, -60.0),
            (Local::Shadows, Param::Shadows, 50.0),
            (Local::Whites, Param::Whites, 30.0),
            (Local::Blacks, Param::Blacks, -30.0),
            (Local::Texture, Param::Texture, 50.0),
            (Local::Clarity, Param::Clarity, 40.0),
            (Local::Dehaze, Param::Dehaze, 35.0),
            (Local::Dehaze, Param::Dehaze, -35.0),
            (Local::Saturation, Param::Saturation, -50.0),
        ];
        let plain = develop(&p, &base, DEFAULT_WHITE);
        for (local, param, amount) in pairs {
            let by_slider = develop(&p, &base.with(&[(param, base.get(param) + amount)]), DEFAULT_WHITE);
            let by_mask = develop(&p, &Settings { masks: MaskSet::of(Masks { masks: vec![everywhere(&[(local, amount)])] }), ..base }, DEFAULT_WHITE);
            assert!(worst(&by_mask, &by_slider) <= 1, "{local:?} {amount}: off by {}", worst(&by_mask, &by_slider));
            assert!(worst(&by_mask, &plain) > 3, "{local:?} {amount} changed nothing");
            // Two masks of half the amount each add up to the same.
            let halves = Masks { masks: vec![everywhere(&[(local, amount / 2.0)]), Mask { name: "Again".into(), ..everywhere(&[(local, amount / 2.0)]) }] };
            let by_two = develop(&p, &Settings { masks: MaskSet::of(halves), ..base }, DEFAULT_WHITE);
            // Two steps of white balance are close to one of twice the size, not the same.
            let within = if matches!(local, Local::Temp | Local::Tint) { 4 } else { 1 };
            assert!(worst(&by_two, &by_slider) <= within, "{local:?} {amount} in halves: off by {}", worst(&by_two, &by_slider));
        }
        // A local amount may take the total beyond the slider's own range.
        let hot = base.with(&[(Param::Temp, 90.0)]);
        let hotter = develop(&p, &Settings { masks: MaskSet::of(Masks { masks: vec![everywhere(&[(Local::Temp, 60.0)])] }), ..hot }, DEFAULT_WHITE);
        let mean_red = |d: &Developed| d.bgra.chunks_exact(4).map(|px| px[2] as f32 - px[0] as f32).sum::<f32>() / (d.width * d.height) as f32;
        assert!(mean_red(&hotter) > mean_red(&develop(&p, &hot, DEFAULT_WHITE)) + 2.0);
    }

    /// Local Temp is in the Temp slider's units for every kind of photo: +100 warms a RAW
    /// about as much as it, and the slider, warm a JPEG.
    #[test]
    fn local_temp_warms_raw_and_other_photos_alike() {
        let grey = |linear: bool, as_shot: (f32, f32)| {
            let (w, h) = (64u32, 48u32);
            let source = if linear {
                SourceImage::from_linear(w, h, vec![0.18; (w * h * 3) as usize], as_shot)
            } else {
                SourceImage { width: w, height: h, rgb: vec![118; (w * h * 3) as usize], linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
            };
            Prepared::new(Arc::new(source))
        };
        // How much warmer: the change in red over blue, in stops.
        let warmth = |p: &Prepared, white: (f32, f32), settings: &Settings| {
            let d = develop(p, settings, white);
            let px = at(&d, 0.5, 0.5);
            (srgb_to_linear(px[0] as f32 / 255.0) / srgb_to_linear(px[2] as f32 / 255.0)).log2()
        };
        let local = with_masks(Masks { masks: vec![everywhere(&[(Local::Temp, 100.0)])] });
        let slider = Settings::default().with(&[(Param::Temp, 100.0)]);
        let jpeg = grey(false, DEFAULT_WHITE);
        let by_slider = warmth(&jpeg, DEFAULT_WHITE, &slider);
        let on_jpeg = warmth(&jpeg, DEFAULT_WHITE, &local);
        assert!((on_jpeg - by_slider).abs() < 0.02 && by_slider > 1.0, "{on_jpeg} {by_slider}");
        for as_shot in [(3200.0, 8.0), (4300.0, -5.0), (5500.0, 0.0), (7500.0, 12.0)] {
            let raw = grey(true, as_shot);
            let on_raw = warmth(&raw, as_shot, &local) - warmth(&raw, as_shot, &Settings::default());
            assert!((on_raw - by_slider).abs() < 0.05, "as shot {as_shot:?}: {on_raw} stops against {by_slider}");
        }
    }

    /// How rough a patch is: the mean difference between neighbours across, in levels.
    fn roughness(d: &Developed, x0: usize, x1: usize, y0: usize, y1: usize) -> f32 {
        let green = |x: usize, y: usize| d.bgra[(y * d.width as usize + x) * 4 + 1] as f32;
        let mut sum = 0.0;
        for y in y0..y1 {
            for x in x0..x1 - 1 {
                sum += (green(x + 1, y) - green(x, y)).abs();
            }
        }
        sum / ((y1 - y0) * (x1 - x0 - 1)) as f32
    }

    /// Local Sharpness adds the fine detail (and takes it away when negative); local Noise
    /// takes away the small detail and leaves an edge standing.
    #[test]
    fn local_sharpness_and_noise_work_on_the_fine_detail() {
        // A rough grey field with a step from dark to light down the middle.
        let (w, h) = (240u32, 160u32);
        let rgb: Vec<u8> = (0..w * h).flat_map(|i| [((if i % w < w / 2 { 90.0 } else { 170.0 }) + (crate::imaging::noise::hash(i % w, i / w) - 0.5) * 8.0) as u8; 3]).collect();
        let p = Prepared::new(Arc::new(SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }));
        // The mask: the left three quarters, so the step is inside it and the right edge is not.
        let left = |adjust: &[(Local, f32)]| with_masks(Masks { masks: vec![mask("Left", vec![linear([0.7, 0.5], [0.8, 0.5])], adjust)] });
        let plain = develop(&p, &Settings::default(), DEFAULT_WHITE);
        let flat = |d: &Developed| roughness(d, 20, 100, 20, 140);
        let beyond = |d: &Developed| roughness(d, 200, 236, 20, 140);
        let sharp = develop(&p, &left(&[(Local::Sharpness, 100.0)]), DEFAULT_WHITE);
        let soft = develop(&p, &left(&[(Local::Sharpness, -100.0)]), DEFAULT_WHITE);
        let quiet = develop(&p, &left(&[(Local::Noise, 100.0)]), DEFAULT_WHITE);
        assert!(flat(&sharp) > flat(&plain) * 1.6, "{} {}", flat(&sharp), flat(&plain));
        assert!(flat(&soft) < flat(&plain) * 0.5, "{} {}", flat(&soft), flat(&plain));
        assert!(flat(&quiet) < flat(&plain) * 0.5, "{} {}", flat(&quiet), flat(&plain));
        // Outside the mask nothing moves.
        for d in [&sharp, &soft, &quiet] {
            assert_eq!(beyond(d), beyond(&plain));
        }
        // The step: Noise leaves the two pixels either side of it as they were (to a level
        // or two), where softening by Sharpness pulls them together.
        let step = |d: &Developed| (0..h as usize).map(|y| d.bgra[(y * w as usize + 120) * 4 + 1] as f32 - d.bgra[(y * w as usize + 119) * 4 + 1] as f32).sum::<f32>() / h as f32;
        assert!((step(&quiet) - step(&plain)).abs() < 2.0, "{} {}", step(&quiet), step(&plain));
        assert!(step(&soft) < step(&plain) * 0.75 && step(&sharp) > step(&plain) * 1.2, "{} {} {}", step(&soft), step(&plain), step(&sharp));
        // Half the Noise takes half the roughness's fall.
        let half = develop(&p, &left(&[(Local::Noise, 50.0)]), DEFAULT_WHITE);
        assert!(flat(&half) < flat(&plain) * 0.85 && flat(&half) > flat(&quiet) * 1.2);
    }

    /// `Show::Overlay` tints the photo towards the colour by the mask's weight and the
    /// opacity, also for a mask that is switched off; the photo underneath is developed as
    /// usual.
    #[test]
    fn the_overlay_tints_by_the_masks_weight() {
        let p = toned(300, 200);
        let mut masks = three();
        masks.masks[1].on = false;
        let settings = with_masks(masks.clone());
        let photo = develop(&p, &settings, DEFAULT_WHITE);
        let field = Field::new(&masks, 1.5, Some(&p.source));
        for (index, colour, opacity) in [(0u8, [255u8, 0, 0], 128u8), (1, [0, 255, 0], 255), (2, [20, 40, 250], 64)] {
            let shown = develop_showing(&p, &settings, DEFAULT_WHITE, Show::Overlay { mask: index, colour, opacity });
            let (mut tinted, mut far) = (0, 0);
            for y in 0..200 {
                for x in 0..300 {
                    let weight = field.weight(index as usize, (x as f32 + 0.5) / 300.0, (y as f32 + 0.5) / 200.0) * opacity as f32 / 255.0;
                    let i = (y * 300 + x) * 4;
                    for (c, &towards) in colour.iter().enumerate() {
                        let own = photo.bgra[i + 2 - c] as f32;
                        let expected = own + (towards as f32 - own) * weight;
                        assert!((shown.bgra[i + 2 - c] as f32 - expected).abs() <= 1.0, "mask {index} at {x}, {y}");
                    }
                    tinted += (weight > 0.2) as usize;
                    far += (weight == 0.0) as usize;
                    if weight == 0.0 {
                        assert_eq!(shown.bgra[i..i + 4], photo.bgra[i..i + 4]);
                    }
                }
            }
            assert!(tinted > 2000 && far > 2000, "mask {index}: {tinted} tinted, {far} not");
        }
        // The switched-off sky is shown, though it changes nothing in the photo.
        let sky = at(&develop_showing(&p, &settings, DEFAULT_WHITE, Show::Overlay { mask: 1, colour: [0, 255, 0], opacity: 255 }), 0.6, 0.05);
        assert_eq!(sky, [0, 255, 0]);
        let mut without = masks.clone();
        without.masks.remove(1);
        assert_eq!(at(&photo, 0.6, 0.05), at(&develop(&p, &with_masks(without), DEFAULT_WHITE), 0.6, 0.05));
        // No opacity, or a mask that isn't there: the photo.
        for show in [Show::Overlay { mask: 0, colour: [255, 0, 0], opacity: 0 }, Show::Overlay { mask: 9, colour: [255, 0, 0], opacity: 255 }] {
            assert_eq!(develop_showing(&p, &settings, DEFAULT_WHITE, show).bgra, photo.bgra);
        }
        // On a photo without masks there is nothing to show.
        let none = develop_showing(&p, &Settings::default(), DEFAULT_WHITE, Show::Overlay { mask: 0, colour: [255, 0, 0], opacity: 255 });
        assert_eq!(none.bgra, develop(&p, &Settings::default(), DEFAULT_WHITE).bgra);
    }

    /// Masks with something of everything, for the tests that compare one develop with another.
    pub(crate) fn busy_masks() -> Masks {
        let mut masks = three();
        masks.masks[0].adjust = masks.masks[0].adjust.with(&[(Local::Clarity, 30.0), (Local::Shadows, 25.0), (Local::Texture, 20.0)]);
        masks.masks[1].adjust = masks.masks[1].adjust.with(&[(Local::Dehaze, 25.0), (Local::Contrast, 20.0), (Local::Highlights, -30.0)]);
        masks.masks[2].adjust = masks.masks[2].adjust.with(&[(Local::Tint, 20.0), (Local::Whites, 15.0), (Local::Blacks, -10.0)]);
        // The sky, less a soft circle; and a second brush stroke that rubs part of the first out.
        masks.masks[1].components.push(Component { blend: Blend::Subtract, ..radial([0.75, 0.2], [0.12, 0.08], 20.0, 0.6) });
        masks.masks[2].components.push(brush(vec![crate::imaging::masks::Stroke { erase: true, ..stroke(0.03, 0.5, [0.55, 0.62], [0.6, 0.78], 12) }]));
        masks.masks[2].components[1].blend = Blend::Subtract;
        masks
    }

    /// Zoom tiles weigh every point as the preview does: a tile through the face and the
    /// brushed line matches the same pixels of the whole photo, masks, overlay and all.
    #[test]
    fn tiles_agree_with_the_preview_where_masks_apply() {
        let source = Arc::new(scene::sample(3).render(960, 640));
        let whole = Prepared::new(source.clone());
        let settings = Settings { masks: MaskSet::of(busy_masks()), ..Settings::default().with(&[(Param::Texture, 30.0), (Param::Exposure, 0.3), (Param::Vignette, -30.0)]) };
        let plain = develop(&whole, &Settings { masks: MaskSet::NONE, ..settings }, DEFAULT_WHITE);
        let apron = region_apron(960);
        for (show, (tx, ty, tw, th)) in [
            (Show::Photo, (220i64, 380i64, 200u32, 120u32)),
            (Show::Photo, (500, 60, 240, 200)),
            (Show::Overlay { mask: 2, colour: [255, 40, 40], opacity: 150 }, (220, 380, 200, 120)),
        ] {
            let expected = develop_showing(&whole, &settings, DEFAULT_WHITE, show);
            let (rx, ry) = (tx - apron as i64, ty - apron as i64);
            let (rw, rh) = (tw + 2 * apron, th + 2 * apron);
            let mut rgb = Vec::new();
            for y in ry..ry + rh as i64 {
                let start = ((y as usize) * 960 + rx as usize) * 3;
                rgb.extend_from_slice(&source.rgb[start..start + rw as usize * 3]);
            }
            let region = SourceImage { width: rw, height: rh, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
            let tile = develop_region_showing(&region, apron, (rx, ry), (960, 640), &whole, &settings, DEFAULT_WHITE, show);
            assert_eq!((tile.width, tile.height), (tw, th));
            let (mut worst, mut masked) = (0, 0);
            for y in 0..th as usize {
                for x in 0..tw as usize {
                    let a = &tile.bgra[(y * tw as usize + x) * 4..][..3];
                    let at = ((ty as usize + y) * 960 + tx as usize + x) * 4;
                    let b = &expected.bgra[at..at + 3];
                    worst = worst.max(a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap());
                    masked += (b.iter().zip(&plain.bgra[at..at + 3]).any(|(b, p)| (*b as i32 - *p as i32).abs() > 8)) as usize;
                }
            }
            assert!(worst <= 1, "the tile at {tx}, {ty} differs from the whole image by {worst}/255");
            assert!(masked > (tw * th) as usize / 4, "the masks hardly touch the tile at {tx}, {ty}: {masked} pixels");
        }
    }

    /// A 16-bit develop brought down to `w` × `h` by averaging, as 8-bit values.
    fn brought_down(deep: &Developed16, w: usize, h: usize) -> Vec<f32> {
        let (dw, dh) = (deep.width as usize, deep.height as usize);
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let (y0, y1) = (y * dh / h, ((y + 1) * dh / h).max(y * dh / h + 1));
            for x in 0..w {
                let (x0, x1) = (x * dw / w, ((x + 1) * dw / w).max(x * dw / w + 1));
                let mut sum = [0.0f32; 3];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        for (c, sum) in sum.iter_mut().enumerate() {
                            *sum += deep.rgb[(sy * dw + sx) * 3 + c] as f32;
                        }
                    }
                }
                out.extend(sum.map(|s| s / ((y1 - y0) * (x1 - x0)) as f32 / 257.0));
            }
        }
        out
    }

    /// How the export (brought down) and the preview differ: the mean over all values, and
    /// the share of pixels more than `far` levels apart in some channel.
    pub(crate) fn apart(deep: &Developed16, preview: &Developed, far: f32) -> (f32, f32) {
        let (w, h) = (preview.width as usize, preview.height as usize);
        let down = brought_down(deep, w, h);
        let (mut sum, mut count) = (0.0, 0);
        for i in 0..w * h {
            let mut most = 0.0f32;
            for c in 0..3 {
                let d = (down[i * 3 + c] - preview.bgra[i * 4 + 2 - c] as f32).abs();
                sum += d;
                most = most.max(d);
            }
            count += (most > far) as usize;
        }
        (sum / (w * h * 3) as f32, count as f32 / (w * h) as f32)
    }

    /// The backlog's check, part 3: the full-size 16-bit develop puts every mask where the
    /// preview shows it, with and without a crop, a straighten angle and a lens and
    /// perspective warp. The tolerance: brought down to the preview's size, the export is
    /// within 0.6 of a level (of 255) of the preview on average and at most 0.15 further
    /// than the same photo without masks is; and at most 0.2% more of its pixels are over 6
    /// levels off in some channel than without masks. Masks a twentieth of the frame out of
    /// place fail both.
    #[test]
    fn the_export_puts_each_mask_where_the_preview_shows_it() {
        let full = Arc::new(scene::sample(2).render(1800, 1200));
        let small = Prepared::new(Arc::new(full.shrunk(600)));
        let large = Prepared::for_one_develop(full);
        assert_eq!((small.width(), small.height()), (600, 400));
        let crop = Crop { left: 0.1, top: 0.15, right: 0.85, bottom: 0.9, angle: 0.0 };
        let geometries: [(&str, Settings); 4] = [
            ("as shot", Settings::default()),
            ("cropped", Settings { crop, ..Settings::default() }),
            ("cropped and straightened", Settings { crop: Crop { angle: 6.0, ..crop }, ..Settings::default() }),
            (
                "warped, cropped and straightened",
                Settings { crop: Crop { angle: -4.0, ..crop }, ..Settings::default().with(&[(Param::LensDistortion, 30.0), (Param::PerspVertical, 25.0), (Param::PerspRotate, 2.0)]) },
            ),
        ];
        for (name, geometry) in geometries {
            let masked = Settings { masks: MaskSet::of(busy_masks()), ..geometry };
            let (preview, export) = (develop(&small, &masked, DEFAULT_WHITE), develop16(&large, &masked, DEFAULT_WHITE));
            let (plain_preview, plain_export) = (develop(&small, &geometry, DEFAULT_WHITE), develop16(&large, &geometry, DEFAULT_WHITE));
            assert!((export.width as f32 / preview.width as f32 - 3.0).abs() < 0.05 && (export.height as f32 / preview.height as f32 - 3.0).abs() < 0.05, "{name}");
            let (mean, far) = apart(&export, &preview, 6.0);
            let (plain_mean, plain_far) = apart(&plain_export, &plain_preview, 6.0);
            assert!(mean < 0.6 && mean < plain_mean + 0.15, "{name}: {mean} levels apart ({plain_mean} without masks)");
            assert!(far < plain_far + 0.002, "{name}: {far} of the pixels far apart ({plain_far} without masks)");
            // The masks do change a good part of the picture, so the agreement means something.
            let changed = preview.bgra.chunks_exact(4).zip(plain_preview.bgra.chunks_exact(4)).filter(|(a, b)| (a[1] as i32 - b[1] as i32).abs() > 8).count();
            assert!(changed > (preview.width * preview.height) as usize / 6, "{name}: {changed}");
            // Put somewhere else (a twentieth of the frame along), the same masks would not pass.
            let mut moved = busy_masks();
            for mask in &mut moved.masks {
                for component in &mut mask.components {
                    match &mut component.shape {
                        crate::imaging::masks::Shape::Linear { from, to } => (from[1], to[1]) = (from[1] + 0.05, to[1] + 0.05),
                        crate::imaging::masks::Shape::Radial { centre, .. } => centre[0] += 0.05,
                        crate::imaging::masks::Shape::Brush { strokes } => {
                            for stroke in strokes {
                                for dab in &mut Arc::make_mut(stroke).dabs {
                                    dab.y += 0.05;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            let misplaced = develop16(&large, &Settings { masks: MaskSet::of(moved), ..geometry }, DEFAULT_WHITE);
            let (moved_mean, moved_far) = apart(&misplaced, &preview, 6.0);
            assert!(moved_mean > mean * 2.0 && moved_far > far + 0.03, "{name}: masks a twentieth out pass too ({moved_mean} levels, {moved_far} far)");
        }
    }

    /// The preview develop (1800 px on the long edge) without masks and with a radial, a
    /// linear and a brushed mask, each with a few adjustments; then the develop alone, for
    /// sRGB and for a wider space.
    /// `cargo test --offline --bin laika preview_develop_time_with_and_without_masks -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preview_develop_time_with_and_without_masks() {
        let p = Prepared::new(Arc::new(scene::sample(0).render(1800, 1200)));
        let base = Settings::default().with(&[(Param::Exposure, 0.3), (Param::Contrast, 15.0), (Param::Shadows, 20.0), (Param::Vibrance, 15.0)]);
        let mut strokes = busy_masks();
        // A longer brushed edit: twenty strokes of a hundred dabs.
        strokes.masks[2].components[0] = brush((0..20).map(|i| stroke(0.03, 0.5, [0.1, 0.3 + 0.03 * i as f32], [0.9, 0.35 + 0.03 * i as f32], 100)).collect());
        let time = |what: &str, settings: &Settings| {
            let first = std::time::Instant::now();
            let _ = develop(&p, settings, DEFAULT_WHITE);
            let first = first.elapsed().as_secs_f64() * 1e3;
            let again = std::time::Instant::now();
            for _ in 0..10 {
                let _ = develop(&p, settings, DEFAULT_WHITE);
            }
            println!("{what:<58} first {first:>7.1} ms   again {:>7.1} ms", again.elapsed().as_secs_f64() * 100.0);
        };
        // What weighing the masks costs by itself, on one core.
        let one = |i: usize| Masks { masks: vec![three().masks[i].clone()] };
        for (name, masks) in [("radial", one(0)), ("linear", one(1)), ("brush", one(2)), ("all three, busy", busy_masks())] {
            let local = LocalStage::new(&Settings { masks: MaskSet::of(masks), ..base }, Show::Photo, 1.5, &p.source).unwrap();
            let started = std::time::Instant::now();
            let mut reached = 0usize;
            for y in 0..1200 {
                for x in 0..1800 {
                    reached += local.at((x as f32 + 0.5) / 1800.0, (y as f32 + 0.5) / 1200.0).is_some() as usize;
                }
            }
            println!("weighing {name:<20} {:>6.1} ns a pixel, {:.0}% of the photo reached", started.elapsed().as_secs_f64() * 1e9 / (1800.0 * 1200.0), reached as f64 / 21_600.0);
        }
        time("no masks", &base);
        time("masks that are all switched off", &Settings { masks: MaskSet::of(Masks { masks: three().masks.into_iter().map(|m| Mask { on: false, ..m }).collect() }), ..base });
        time("radial + linear + brush (one stroke)", &Settings { masks: MaskSet::of(busy_masks()), ..base });
        for (i, name) in ["radial alone", "linear less a radial, alone", "brush less a brush, alone"].into_iter().enumerate() {
            time(name, &Settings { masks: MaskSet::of(Masks { masks: vec![busy_masks().masks[i].clone()] }), ..base });
        }
        for (i, name) in ["radial alone, exposure only", "linear alone, exposure only", "brush alone, saturation only"].into_iter().enumerate() {
            time(name, &Settings { masks: MaskSet::of(Masks { masks: vec![three().masks[i].clone()] }), ..base });
        }
        time("radial + linear + brush (20 strokes of 100 dabs)", &Settings { masks: MaskSet::of(strokes.clone()), ..base });
        // One more dab on the last stroke, as while painting.
        if let crate::imaging::masks::Shape::Brush { strokes } = &mut strokes.masks[2].components[0].shape {
            let last = strokes.last_mut().unwrap();
            let dab = last.dabs[99];
            Arc::make_mut(last).dabs.push(crate::imaging::masks::Dab { x: dab.x + 0.004, ..dab });
        }
        time("the same with one more dab on the last stroke", &Settings { masks: MaskSet::transient(strokes), ..base });
        // The develop alone, the best of thirty: what a change to the pipeline is measured by.
        let best = |what: &str, run: &dyn Fn()| {
            let fastest = (0..30)
                .map(|_| {
                    let started = std::time::Instant::now();
                    run();
                    started.elapsed().as_secs_f64() * 1e3
                })
                .fold(f64::MAX, f64::min);
            println!("{what:<58} best  {fastest:>7.1} ms");
        };
        let busy = base.with(&[(Param::Saturation, 20.0), (Param::CurveLights, 20.0), (Param::Vignette, -30.0), (Param::Grade(Zone::Shadows, Part::Saturation), 30.0)]);
        best("default settings, to sRGB", &|| drop(develop(&p, &Settings::default(), DEFAULT_WHITE)));
        best("a few sliders, to sRGB", &|| drop(develop(&p, &base, DEFAULT_WHITE)));
        best("curve, grade, saturation and vignette, to sRGB", &|| drop(develop(&p, &busy, DEFAULT_WHITE)));
        // The same into a wider space (L29): a matrix and three curves more for each pixel.
        let p3 = Target::of(crate::imaging::output::ColorSpace::DisplayP3);
        assert!(!p3.is_srgb());
        best("default settings, to Display P3", &|| drop(develop_to(&p, &Settings::default(), DEFAULT_WHITE, Show::Photo, &p3)));
        best("a few sliders, to Display P3", &|| drop(develop_to(&p, &base, DEFAULT_WHITE, Show::Photo, &p3)));
        best("curve, grade, saturation and vignette, to Display P3", &|| drop(develop_to(&p, &busy, DEFAULT_WHITE, Show::Photo, &p3)));
        best("a few sliders, to the proofing space", &|| drop(develop_to(&p, &base, DEFAULT_WHITE, Show::Photo, &Target::proofing())));
        if crate::imaging::gpu::available() {
            best("a few sliders, to sRGB, on the GPU", &|| drop(crate::imaging::gpu::develop_to(&p, &base, DEFAULT_WHITE, &Target::SRGB)));
            best("a few sliders, to Display P3, on the GPU", &|| drop(crate::imaging::gpu::develop_to(&p, &base, DEFAULT_WHITE, &p3)));
        }
    }

    // --- Colours outside sRGB (L29) ------------------------------------------------------

    use crate::imaging::gpu::tests::wide_photo;
    use crate::imaging::output::ColorSpace;

    /// Display P3's red as linear sRGB light: its green and blue are below zero.
    const P3_RED: [f32; 3] = [1.2249, -0.0421, -0.0197];

    /// A photo of one colour, given as linear sRGB light.
    fn flat(light: [f32; 3], w: u32, h: u32) -> Prepared {
        Prepared::new(Arc::new(SourceImage::from_linear(w, h, light.repeat((w * h) as usize), DEFAULT_WHITE)))
    }

    fn display_p3() -> Target {
        let p3 = Target::of(ColorSpace::DisplayP3);
        assert!(!p3.is_srgb(), "Display P3 has a profile here");
        p3
    }

    /// What a photo developed for sRGB looks like once those bytes are put into `target`:
    /// every colour sRGB could not hold is at sRGB's edge.
    fn held_to_srgb(p: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Developed {
        let mut held = develop(p, settings, white);
        target.convert_bgra(&mut held.bgra, held.width as usize);
        held
    }

    /// How many pixels differ by more than `levels` in some channel.
    fn pixels_apart(a: &Developed, b: &Developed, levels: i32) -> usize {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.bgra.chunks_exact(4).zip(b.bgra.chunks_exact(4)).filter(|(a, b)| (0..3).any(|c| (a[c] as i32 - b[c] as i32).abs() > levels)).count()
    }

    /// The backlog's check for L29: with nothing set, a colour outside sRGB comes through
    /// the pipeline as it went in. Display P3's own red, developed for Display P3, is that
    /// space's (255, 0, 0); for sRGB it is held at sRGB's red. The same at 16 bits and in a
    /// 1:1 tile, and the histogram counts the bytes of the space they were written in.
    #[test]
    fn a_colour_outside_srgb_comes_through_as_it_went_in() {
        let p3 = display_p3();
        let p = flat(P3_RED, 200, 120);
        let settings = Settings::default();
        let wide = develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &p3);
        let red = at(&wide, 0.5, 0.5);
        assert!(red[0] >= 254 && red[1] <= 1 && red[2] <= 1, "Display P3's red in Display P3 is {red:?}");
        let pixels = 200 * 120;
        assert_eq!((wide.histogram.r[HISTOGRAM_BINS - 1], wide.histogram.g[0], wide.histogram.b[0]), (pixels, pixels, pixels));
        assert!(wide.histogram.clipped_highlights && !wide.histogram.clipped_shadows);
        // For sRGB: its own red, and exactly what the functions without a target give.
        let held = develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &Target::SRGB);
        assert_eq!(at(&held, 0.5, 0.5), [255, 0, 0]);
        assert_eq!(held.bgra, develop(&p, &settings, DEFAULT_WHITE).bgra);
        // sRGB's red, put into Display P3, is well inside it: the two are different colours.
        let inside = at(&held_to_srgb(&p, &settings, DEFAULT_WHITE, &p3), 0.5, 0.5);
        assert!((inside[0] - 234).abs() <= 1 && (inside[1] - 51).abs() <= 1 && (inside[2] - 35).abs() <= 1, "{inside:?}");
        // At 16 bits.
        let deep = develop16_to(&p, &settings, DEFAULT_WHITE, &p3);
        assert!(deep.rgb.chunks_exact(3).all(|px| px[0] >= 65535 - 257 && px[1] <= 257 && px[2] <= 257), "{:?}", &deep.rgb[..3]);
        let deep_held = develop16_to(&p, &settings, DEFAULT_WHITE, &Target::SRGB);
        assert!(deep_held.rgb.chunks_exact(3).all(|px| px == [65535, 0, 0]));
        assert_eq!(deep_held.rgb, develop16(&p, &settings, DEFAULT_WHITE).rgb);
        // A tile of the same photo, as zooming in develops it.
        let apron = region_apron(200);
        let (tx, ty, tw, th) = (60i64, 40i64, 40u32, 30u32);
        let region = SourceImage::from_linear(tw + 2 * apron, th + 2 * apron, P3_RED.repeat(((tw + 2 * apron) * (th + 2 * apron)) as usize), DEFAULT_WHITE);
        let origin = (tx - apron as i64, ty - apron as i64);
        let tile = develop_region_to(&region, apron, origin, (200, 120), &p, &settings, DEFAULT_WHITE, Show::Photo, &p3);
        assert_eq!((tile.width, tile.height), (tw, th));
        assert!(worst(&tile, &Developed { width: tw, height: th, bgra: wide.bgra[..(tw * th * 4) as usize].to_vec(), histogram: Histogram::empty() }) <= 1);
        let tile_held = develop_region_to(&region, apron, origin, (200, 120), &p, &settings, DEFAULT_WHITE, Show::Photo, &Target::SRGB);
        assert_eq!(tile_held.bgra, develop_region_showing(&region, apron, origin, (200, 120), &p, &settings, DEFAULT_WHITE, Show::Photo).bgra);
        assert_eq!(at(&tile_held, 0.5, 0.5), [255, 0, 0]);
        // The sharpening mask is not a photo: it is the same greys whatever the space.
        let sharpened = Settings::default().with(&[(Param::SharpenAmount, 80.0), (Param::SharpenMasking, 60.0)]);
        assert_eq!(develop_to(&p, &sharpened, DEFAULT_WHITE, Show::SharpenMask, &p3).bgra, develop_showing(&p, &sharpened, DEFAULT_WHITE, Show::SharpenMask).bgra);
    }

    /// A photo inside sRGB is the same picture in any space: developed for Display P3 it is
    /// what developing it for sRGB and converting those bytes gives, as long as its settings
    /// take nothing past white or out of sRGB.
    #[test]
    fn a_photo_inside_srgb_is_the_same_picture_in_any_space() {
        let p3 = display_p3();
        let p = hero();
        for (name, settings) in [("unset", Settings::default()), ("darker and paler", Settings::default().with(&[(Param::Exposure, -0.4), (Param::Saturation, -25.0)]))] {
            let wide = develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &p3);
            let held = held_to_srgb(&p, &settings, DEFAULT_WHITE, &p3);
            // (Two levels: both are rounded to 8 bits, the one converted twice.)
            assert!(worst(&wide, &held) <= 2, "{name}: {} levels apart", worst(&wide, &held));
            assert_eq!(develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &Target::SRGB).bgra, develop(&p, &settings, DEFAULT_WHITE).bgra);
        }
    }

    /// Every stage keeps a colour outside sRGB where it is, each set alone on a photo most
    /// of which is outside sRGB: of the pixels a setting changes, most are still colours
    /// that developing for sRGB could not have given.
    #[test]
    fn every_stage_keeps_colours_outside_srgb() {
        use crate::imaging::curve::{Channel, PointCurve};
        use crate::imaging::effects::VignetteStyle;
        use crate::imaging::grading::{Part, Zone};
        let p3 = display_p3();
        let white = (5200.0, 4.0);
        let p = wide_photo(300, 200);
        let with = |values: &[(Param, f32)]| Settings::default().with(values);
        let mut stages: Vec<(&str, Settings)> = vec![
            ("exposure up", with(&[(Param::Exposure, 0.6)])),
            ("exposure down", with(&[(Param::Exposure, -1.2)])),
            ("white balance", with(&[(Param::Temp, 30.0), (Param::Tint, -15.0)])),
            ("contrast", with(&[(Param::Contrast, 50.0)])),
            ("highlights", with(&[(Param::Highlights, -70.0)])),
            ("shadows", with(&[(Param::Shadows, 70.0)])),
            ("whites", with(&[(Param::Whites, -60.0)])),
            ("blacks", with(&[(Param::Blacks, 60.0)])),
            ("texture", with(&[(Param::Texture, 80.0)])),
            ("clarity", with(&[(Param::Clarity, 80.0)])),
            ("dehaze", with(&[(Param::Dehaze, 50.0)])),
            ("haze", with(&[(Param::Dehaze, -50.0)])),
            ("parametric curve", with(&[(Param::CurveLights, 40.0), (Param::CurveDarks, -30.0), (Param::CurveShadows, 30.0)])),
            (
                "mixer",
                with(&[
                    (Param::Mix(Mix::Hue, Band::Red), 60.0),
                    (Param::Mix(Mix::Hue, Band::Green), -50.0),
                    (Param::Mix(Mix::Hue, Band::Blue), 40.0),
                    (Param::Mix(Mix::Saturation, Band::Orange), -40.0),
                    (Param::Mix(Mix::Saturation, Band::Aqua), 40.0),
                    (Param::Mix(Mix::Luminance, Band::Yellow), 40.0),
                    (Param::Mix(Mix::Luminance, Band::Blue), -40.0),
                ]),
            ),
            ("vibrance", with(&[(Param::Vibrance, 60.0)])),
            ("saturation up", with(&[(Param::Saturation, 40.0)])),
            ("saturation down", with(&[(Param::Saturation, -40.0)])),
            (
                "grade",
                with(&[
                    (Param::Grade(Zone::Shadows, Part::Hue), 220.0),
                    (Param::Grade(Zone::Shadows, Part::Saturation), 45.0),
                    (Param::Grade(Zone::Highlights, Part::Hue), 40.0),
                    (Param::Grade(Zone::Highlights, Part::Saturation), 50.0),
                    (Param::Grade(Zone::Midtones, Part::Luminance), 20.0),
                ]),
            ),
            ("calibration", with(&[(Param::CalRedHue, 50.0), (Param::CalGreenSaturation, -40.0), (Param::CalBlueHue, -40.0), (Param::CalShadowTint, 40.0)])),
        ];
        let mut curve = Settings::default();
        *curve.curve.point_mut(Channel::Rgb) = PointCurve::from_points(&[(0, 12), (70, 50), (180, 205), (255, 240)]);
        *curve.curve.point_mut(Channel::Blue) = PointCurve::from_points(&[(0, 0), (128, 150), (255, 255)]);
        stages.push(("point curves", curve));
        for (name, style, amount) in [
            ("vignette, paint overlay", VignetteStyle::PaintOverlay, -70.0),
            ("vignette, colour priority", VignetteStyle::ColorPriority, -70.0),
            ("vignette, highlight priority", VignetteStyle::HighlightPriority, -70.0),
            ("vignette, lightening", VignetteStyle::PaintOverlay, 60.0),
        ] {
            let mut s = with(&[(Param::Vignette, amount), (Param::VignetteMidpoint, 20.0)]);
            s.effects.style = style;
            stages.push((name, s));
        }
        for profile in ["vivid", "faded-film", "teal-amber"] {
            let mut s = Settings::default();
            s.profile = profile;
            stages.push((profile, s));
        }
        for (name, adjust) in [
            ("a mask's exposure and white balance", vec![(Local::Exposure, 0.7), (Local::Temp, 30.0)]),
            ("a mask's tone", vec![(Local::Contrast, 50.0), (Local::Shadows, 50.0), (Local::Highlights, -40.0), (Local::Clarity, 40.0)]),
            ("a mask's saturation", vec![(Local::Saturation, 40.0)]),
        ] {
            stages.push((name, with_masks(Masks { masks: vec![everywhere(&adjust)] })));
        }

        let pixels = 300 * 200;
        let unset = develop_to(&p, &Settings::default(), white, Show::Photo, &p3);
        let outside = pixels_apart(&unset, &held_to_srgb(&p, &Settings::default(), white, &p3), 3);
        assert!(outside * 2 > pixels, "the photo is mostly outside sRGB: {outside} of {pixels}");
        for (name, settings) in stages {
            let wide = develop_to(&p, &settings, white, Show::Photo, &p3);
            let held = held_to_srgb(&p, &settings, white, &p3);
            // The pixels the setting changed, and those of them still outside sRGB.
            let (mut changed, mut kept) = (0, 0);
            for ((w, h), u) in wide.bgra.chunks_exact(4).zip(held.bgra.chunks_exact(4)).zip(unset.bgra.chunks_exact(4)) {
                let far = |a: &[u8], b: &[u8]| (0..3).map(|c| (a[c] as i32 - b[c] as i32).abs()).max().unwrap();
                if far(w, u) > 2 {
                    changed += 1;
                    kept += (far(w, h) > 3) as usize;
                }
            }
            assert!(changed * 20 > pixels, "{name} changes the photo: {changed} of {pixels} pixels");
            // Mixing white in brings a colour inside sRGB by itself, with nothing held back:
            // a lightening vignette leaves fewer outside than anything else does.
            let most = if name == "vignette, lightening" { 6 } else { 2 };
            assert!(kept * most > changed, "{name}: of {changed} pixels it changed, only {kept} are still outside sRGB");
        }
    }

    /// Saturation can take a colour that was inside sRGB out of it: the pixel is not held
    /// to sRGB until it is written, and a wider space keeps what sRGB would cut off.
    #[test]
    fn saturation_can_leave_srgb() {
        let p3 = display_p3();
        // A strong orange-red, well inside sRGB.
        let rgb = [210u8, 70, 40].repeat(16 * 12);
        let p = Prepared::new(Arc::new(SourceImage { width: 16, height: 12, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }));
        let unset = Settings::default();
        assert!(worst(&develop_to(&p, &unset, DEFAULT_WHITE, Show::Photo, &p3), &held_to_srgb(&p, &unset, DEFAULT_WHITE, &p3)) <= 1, "inside sRGB as it comes");
        for (name, settings) in [
            ("saturation", Settings::default().with(&[(Param::Saturation, 100.0)])),
            ("a mask's saturation", with_masks(Masks { masks: vec![everywhere(&[(Local::Saturation, 100.0)])] })),
            ("the mixer's saturation", Settings::default().with(&[(Param::Mix(Mix::Saturation, Band::Red), 100.0), (Param::Mix(Mix::Saturation, Band::Orange), 100.0)])),
        ] {
            // For sRGB the colour is cut off at sRGB's edge: no green or blue left to take away.
            let srgb = at(&develop(&p, &settings, DEFAULT_WHITE), 0.5, 0.5);
            assert!(srgb[0] == 255 && srgb[2] == 0, "{name}: {srgb:?} in sRGB");
            // Display P3 has room past that edge, and gets the colour as saturation made it.
            let wide = at(&develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &p3), 0.5, 0.5);
            let held = at(&held_to_srgb(&p, &settings, DEFAULT_WHITE, &p3), 0.5, 0.5);
            assert!(chroma(wide) > chroma(held) + 8, "{name}: {wide:?} for Display P3, {held:?} had it been held to sRGB first");
            // The export's 16 bits hold the same colour.
            let deep = develop16_to(&p, &settings, DEFAULT_WHITE, &p3);
            assert!((0..3).all(|c| (deep.rgb[c] as f32 / 257.0 - wide[c] as f32).abs() <= 1.0), "{name} at 16 bits: {:?} against {wide:?}", &deep.rgb[..3]);
        }
    }

    /// A black & white profile gives greys for a colour outside sRGB too: what the colour
    /// has below zero is not carried past a look that takes its colour away. And the mask
    /// overlay tints such a colour without a step where the mask begins.
    #[test]
    fn a_grey_look_and_the_overlay_on_colours_outside_srgb() {
        let p3 = display_p3();
        // Display P3's red at half strength: outside sRGB, nothing past white.
        let p = flat(P3_RED.map(|c| c * 0.5), 120, 80);
        let mut mono = Settings::default();
        mono.profile = "bw-red";
        for target in [&p3, &Target::SRGB] {
            let grey = at(&develop_to(&p, &mono, DEFAULT_WHITE, Show::Photo, target), 0.5, 0.5);
            assert!(grey[0] > 40 && chroma(grey) <= 1, "{}: {grey:?}", target.name());
        }
        // Less of the look takes less of the colour away: half of it is part of the way to
        // grey, and a fifth of it leaves the colour outside sRGB still.
        let unset = at(&develop_to(&p, &Settings::default(), DEFAULT_WHITE, Show::Photo, &p3), 0.5, 0.5);
        mono.set(Param::ProfileAmount, 50.0);
        let half = at(&develop_to(&p, &mono, DEFAULT_WHITE, Show::Photo, &p3), 0.5, 0.5);
        assert!(chroma(half) > 40 && chroma(half) < chroma(unset) - 40, "{half:?} between {unset:?} and grey");
        mono.set(Param::ProfileAmount, 20.0);
        let fifth = at(&develop_to(&p, &mono, DEFAULT_WHITE, Show::Photo, &p3), 0.5, 0.5);
        let held = at(&held_to_srgb(&p, &mono, DEFAULT_WHITE, &p3), 0.5, 0.5);
        assert!(chroma(fifth) > chroma(held) + 4, "{fifth:?} against {held:?}");

        // A mask over the left of the photo, shown in blue at full strength.
        let settings = with_masks(Masks { masks: vec![mask("Left", vec![linear([0.4, 0.5], [0.6, 0.5])], &[(Local::Exposure, 0.0)])] });
        let plain = develop_to(&p, &settings, DEFAULT_WHITE, Show::Photo, &p3);
        let shown = develop_to(&p, &settings, DEFAULT_WHITE, Show::Overlay { mask: 0, colour: [0, 0, 255], opacity: 255 }, &p3);
        // Beyond the mask the pixel is the photo's own, still outside sRGB; under all of it,
        // the overlay's colour as Display P3 writes that sRGB blue.
        assert_eq!(at(&shown, 0.9, 0.5), at(&plain, 0.9, 0.5));
        let blue = p3.encode([0.0, 0.0, 1.0]).map(|c| (c * 255.0 + 0.5) as i32);
        let covered = at(&shown, 0.1, 0.5);
        assert!((0..3).all(|c| (covered[c] - blue[c]).abs() <= 1), "{covered:?} for {blue:?}");
        // Across the mask's edge the tint comes in gradually: no pixel jumps from its neighbour.
        let row = 40 * 120 * 4;
        let step = (1..120).map(|x| (0..3).map(|c| (shown.bgra[row + x * 4 + c] as i32 - shown.bgra[row + x * 4 - 4 + c] as i32).abs()).max().unwrap()).max().unwrap();
        assert!(step <= 24, "a step of {step} levels across the mask's edge");
    }

    // --- Found things and ranges (L27) ---------------------------------------------------

    use crate::imaging::masks::tests::{left_half, range};
    use crate::imaging::masks::{Range, Shape};

    /// A region of `source` with its apron, as the zoom tiles are cut.
    fn region_of(source: &SourceImage, tile: (i64, i64, u32, u32), apron: u32) -> (SourceImage, (i64, i64)) {
        let (rx, ry) = (tile.0 - apron as i64, tile.1 - apron as i64);
        let (rw, rh) = (tile.2 + 2 * apron, tile.3 + 2 * apron);
        let mut rgb = Vec::new();
        for y in ry..ry + rh as i64 {
            let start = (y as usize * source.width as usize + rx as usize) * 3;
            rgb.extend_from_slice(&source.rgb[start..start + rw as usize * 3]);
        }
        (SourceImage { width: rw, height: rh, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }, (rx, ry))
    }

    /// A mask made from a map of something found changes what the map covers and nothing
    /// else: in the preview, in a zoom tile across the map's edge, and at 16 bits.
    #[test]
    fn a_found_thing_changes_only_what_its_map_covers() {
        let source = Arc::new(scene::sample(3).render(960, 640));
        let p = Prepared::new(source.clone());
        // The map is far smaller than the photo, as a detector's is.
        let masks = Masks { masks: vec![mask("Subject", vec![left_half(96, 64)], &[(Local::Exposure, 0.8), (Local::Saturation, 30.0)])] };
        let settings = with_masks(masks.clone());
        let (plain, masked) = (develop(&p, &Settings::default(), DEFAULT_WHITE), develop(&p, &settings, DEFAULT_WHITE));
        // What the whole photo would be with the same adjustments everywhere.
        let all = develop(&p, &with_masks(Masks { masks: vec![everywhere(&[(Local::Exposure, 0.8), (Local::Saturation, 30.0)])] }), DEFAULT_WHITE);
        // Left of the seam (one map pixel wide: ten photo pixels) every pixel is exactly
        // that; right of it every pixel is exactly as without the mask.
        let (mut adjusted, mut untouched, mut differing) = (0, 0, 0);
        for y in 0..640 {
            for x in 0..960 {
                let i = (y * 960 + x) * 4;
                if x < 474 {
                    adjusted += (masked.bgra[i..i + 4] == all.bgra[i..i + 4]) as usize;
                    differing += (all.bgra[i..i + 4] != plain.bgra[i..i + 4]) as usize;
                } else if x >= 486 {
                    untouched += (masked.bgra[i..i + 4] == plain.bgra[i..i + 4]) as usize;
                }
            }
        }
        assert_eq!((adjusted, untouched), (474 * 640, 474 * 640));
        assert!(differing > 474 * 640 * 9 / 10, "{differing}");
        // On the seam, half-way between the two.
        let seam = |d: &Developed| brightness(at(d, 0.5, 0.5));
        assert!(seam(&masked) > seam(&plain) + 5.0 && seam(&masked) < seam(&all) - 5.0, "{} {} {}", seam(&plain), seam(&masked), seam(&all));
        // Before it is found (no map) the mask does nothing; the overlay shows where it is.
        let mut unfound = masks.clone();
        unfound.masks[0].components[0].shape = Shape::Detected { what: crate::imaging::detect::Detect::Subject, map: None, of: "a photo".into() };
        assert_eq!(develop(&p, &with_masks(unfound), DEFAULT_WHITE).bgra, plain.bgra);
        let shown = develop_showing(&p, &settings, DEFAULT_WHITE, Show::Overlay { mask: 0, colour: [255, 0, 0], opacity: 255 });
        assert_eq!((at(&shown, 0.2, 0.5), at(&shown, 0.8, 0.5)), ([255, 0, 0], at(&plain, 0.8, 0.5)));
        // A zoom tile across the seam matches the same pixels of the whole photo.
        let apron = region_apron(960);
        let tile = (400i64, 250i64, 180u32, 120u32);
        let (region, origin) = region_of(&source, tile, apron);
        let zoomed = develop_region(&region, apron, origin, (960, 640), &p, &settings, DEFAULT_WHITE);
        let mut worst = 0;
        for y in 0..tile.3 as usize {
            for x in 0..tile.2 as usize {
                let a = &zoomed.bgra[(y * tile.2 as usize + x) * 4..][..3];
                let b = &masked.bgra[((tile.1 as usize + y) * 960 + tile.0 as usize + x) * 4..][..3];
                worst = worst.max(a.iter().zip(b).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap());
            }
        }
        assert!(worst <= 1, "the tile differs from the whole photo by {worst}/255");
        // At 16 bits: the same picture.
        let deep = develop16(&p, &settings, DEFAULT_WHITE);
        let off = (0..960 * 640).filter(|i| (0..3).any(|c| (deep.rgb[i * 3 + c] as f32 / 257.0 - masked.bgra[i * 4 + 2 - c] as f32).abs() > 1.0)).count();
        assert_eq!(off, 0);
    }

    /// Masks of every new kind at once, for comparing one develop with another: the left of
    /// the photo as something found, the bright parts, the parts of one colour, and the
    /// nearer half by a depth map that runs from the top (near) to the bottom (far).
    pub(crate) fn found_and_ranges(like: [u8; 3]) -> Masks {
        let depth = crate::imaging::masks::put_map(crate::imaging::masks::tests::map_of(64, 96, |_, y| (y * 255 / 95) as u8));
        Masks {
            masks: vec![
                mask("Found", vec![left_half(128, 86)], &[(Local::Exposure, 0.7)]),
                mask("Bright", vec![range(Range::Luminance { low: 0.6, high: 1.0, feather: 0.15 })], &[(Local::Exposure, -0.8), (Local::Temp, 30.0)]),
                mask("Coloured", vec![range(Range::Colour { like, tolerance: 0.3 })], &[(Local::Saturation, 70.0)]),
                mask("Near", vec![Component { shape: Shape::Range { range: Range::Depth { near: 0.0, far: 0.4, feather: 0.2 }, map: Some(depth), of: "a photo".into() }, blend: Blend::Add, invert: false }], &[(Local::Contrast, 40.0), (Local::Shadows, 30.0)]),
            ],
        }
    }

    /// A colour that a good part of `photo` has: the one at a place in it.
    pub(crate) fn colour_at(photo: &SourceImage, fx: f32, fy: f32) -> [u8; 3] {
        let at = ((fy * photo.height as f32) as usize * photo.width as usize + (fx * photo.width as f32) as usize) * 3;
        [photo.rgb[at], photo.rgb[at + 1], photo.rgb[at + 2]]
    }

    /// [`found_and_ranges`] with every mask a little wrong: the found thing's edge a
    /// twentieth of the photo along, and the ranges' ends moved by a tenth.
    pub(crate) fn a_little_out(masks: &Masks) -> Masks {
        let mut out = masks.clone();
        let wider = crate::imaging::masks::put_map(crate::imaging::masks::tests::map_of(128, 86, |x, _| if x < 70 { 255 } else { 0 }));
        for mask in &mut out.masks {
            match &mut mask.components[0].shape {
                Shape::Detected { map, .. } => *map = Some(wider),
                Shape::Range { range: Range::Luminance { low, .. }, .. } => *low += 0.1,
                Shape::Range { range: Range::Colour { tolerance, .. }, .. } => *tolerance -= 0.1,
                Shape::Range { range: Range::Depth { far, .. }, .. } => *far += 0.1,
                _ => {}
            }
        }
        out
    }

    /// Found things and ranges land in the same place at every size: as shot, and warped,
    /// cropped and straightened. The tolerance: the full-size 16-bit develop, brought down
    /// to the preview's size, is within 0.6 of a level of the preview on average and at
    /// most 0.25 further than without masks (strong saturation over most of the picture
    /// magnifies the grain the two sizes don't share); and at most 0.4% more of its pixels
    /// are over 6 levels off (a pixel at the very end of a brightness range can fall either
    /// side of it, depending on the size the photo is read at). Masks a little out fail both.
    #[test]
    fn found_things_and_ranges_agree_between_the_preview_and_full_size() {
        let full = Arc::new(scene::sample(2).render(3600, 2400));
        let small = Prepared::new(Arc::new(full.shrunk(1200)));
        let large = Prepared::for_one_develop(full);
        let masks = found_and_ranges(colour_at(&small.source, 0.7, 0.3));
        let mut warped = Settings::default().with(&[(Param::LensDistortion, 30.0), (Param::PerspVertical, 25.0)]);
        warped.crop = Crop { left: 0.1, top: 0.15, right: 0.85, bottom: 0.9, angle: -4.0 };
        for (name, geometry) in [("as shot", Settings::default()), ("warped, cropped and straightened", warped)] {
            let masked = Settings { masks: MaskSet::of(masks.clone()), ..geometry };
            let (preview, export) = (develop(&small, &masked, DEFAULT_WHITE), develop16(&large, &masked, DEFAULT_WHITE));
            let (plain_preview, plain_export) = (develop(&small, &geometry, DEFAULT_WHITE), develop16(&large, &geometry, DEFAULT_WHITE));
            let (mean, far) = apart(&export, &preview, 6.0);
            let (plain_mean, plain_far) = apart(&plain_export, &plain_preview, 6.0);
            assert!(mean < 0.6 && mean < plain_mean + 0.25, "{name}: {mean} levels apart ({plain_mean} without masks)");
            assert!(far < plain_far + 0.004, "{name}: {far} of the pixels far apart ({plain_far} without masks)");
            // Masks a little out (the found thing's edge a twentieth along, the ranges' ends
            // moved by a tenth) would not pass.
            let wrong = Settings { masks: MaskSet::of(a_little_out(&masks)), ..geometry };
            let (wrong_mean, wrong_far) = apart(&develop16(&large, &wrong, DEFAULT_WHITE), &preview, 6.0);
            assert!(wrong_mean > mean * 2.0 && wrong_far > far + 0.03, "{name}: masks a little out pass too ({wrong_mean} levels, {wrong_far} far)");
            // Each of the four changes a fair part of the picture by itself.
            for (i, mask) in masks.masks.iter().enumerate() {
                let alone = develop(&small, &Settings { masks: MaskSet::of(Masks { masks: vec![mask.clone()] }), ..geometry }, DEFAULT_WHITE);
                let changed = alone.bgra.chunks_exact(4).zip(plain_preview.bgra.chunks_exact(4)).filter(|(a, b)| (0..3).any(|c| (a[c] as i32 - b[c] as i32).abs() > 6)).count();
                let share = changed as f32 / (alone.width * alone.height) as f32;
                assert!(share > 0.05 && share < 0.95, "{name}: mask {i} changes {share} of the picture");
            }
        }
    }
}
