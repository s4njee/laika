//! Colour grading (L19): a tint and a brightness shift for the shadows, the midtones and the
//! highlights, and one for the whole photo, with Blending and Balance, as Lightroom's Color
//! Grading panel (and Split Toning before it) has them.
//!
//! Each zone has a hue (degrees), a saturation (how strong its tint is) and a luminance. A
//! pixel's brightness decides how much of each zone it gets. **Balance** moves the point where
//! shadows hand over to highlights: positive gives the highlights more of the photo.
//! **Blending** sets how far the zones run into each other.
//!
//! A tint fades towards pure black and pure white, which stay neutral. It works on a black &
//! white photo too: that is split toning.
//!
//! Adobe doesn't publish its maths. This follows what Lightroom Classic does to a test chart,
//! which `grade_reference.rs` keeps as a test: on that chart the two differ by about one
//! percent of the scale on average.

use super::develop::{Param, Settings};

/// The parts of the tonal range a wheel works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Zone {
    Shadows,
    Midtones,
    Highlights,
    Global,
}

impl Zone {
    pub const ALL: [Zone; 4] = [Zone::Shadows, Zone::Midtones, Zone::Highlights, Zone::Global];

    pub fn label(self) -> &'static str {
        match self {
            Zone::Shadows => "Shadows",
            Zone::Midtones => "Midtones",
            Zone::Highlights => "Highlights",
            Zone::Global => "Global",
        }
    }
}

/// What a grading slider sets for its zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Hue,
    Saturation,
    Luminance,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Hue, Part::Saturation, Part::Luminance];

    pub fn label(self) -> &'static str {
        match self {
            Part::Hue => "Hue",
            Part::Saturation => "Saturation",
            Part::Luminance => "Luminance",
        }
    }
}

const KEYS: [[&str; 3]; 4] = [
    ["grade_shadows_hue", "grade_shadows_saturation", "grade_shadows_luminance"],
    ["grade_midtones_hue", "grade_midtones_saturation", "grade_midtones_luminance"],
    ["grade_highlights_hue", "grade_highlights_saturation", "grade_highlights_luminance"],
    ["grade_global_hue", "grade_global_saturation", "grade_global_luminance"],
];
const HISTORY: [[&str; 3]; 4] = [
    ["Shadows hue", "Shadows saturation", "Shadows luminance"],
    ["Midtones hue", "Midtones saturation", "Midtones luminance"],
    ["Highlights hue", "Highlights saturation", "Highlights luminance"],
    ["Global hue", "Global saturation", "Global luminance"],
];
/// Camera Raw's names. The shadows' and highlights' colour, and Balance, keep the names Split
/// Toning gave them; the rest came with Color Grading.
const CRS: [[&str; 3]; 4] = [
    ["crs:SplitToningShadowHue", "crs:SplitToningShadowSaturation", "crs:ColorGradeShadowLum"],
    ["crs:ColorGradeMidtoneHue", "crs:ColorGradeMidtoneSat", "crs:ColorGradeMidtoneLum"],
    ["crs:SplitToningHighlightHue", "crs:SplitToningHighlightSaturation", "crs:ColorGradeHighlightLum"],
    ["crs:ColorGradeGlobalHue", "crs:ColorGradeGlobalSat", "crs:ColorGradeGlobalLum"],
];
pub const CRS_BLENDING: &str = "crs:ColorGradeBlending";
pub const CRS_BALANCE: &str = "crs:SplitToningBalance";

/// The stable name a grading value is stored under.
pub fn key(zone: Zone, part: Part) -> &'static str {
    KEYS[zone as usize][part as usize]
}

/// What a change to it is called in the History panel.
pub fn history_label(zone: Zone, part: Part) -> &'static str {
    HISTORY[zone as usize][part as usize]
}

pub fn crs_path(zone: Zone, part: Part) -> &'static str {
    CRS[zone as usize][part as usize]
}

// Lightroom's renderings of a test chart (see `grade_reference.rs`) show that it grades in
// ProPhoto RGB with the sRGB tone curve, adding colour to each pixel by brightness; the shapes
// and strengths below were fitted to those renderings.

/// Linear ProPhoto RGB (D50) to linear sRGB (D65), and back.
const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.034193, -0.7274198, -0.3067655],
    [-0.2288108, 1.231729, -0.0029216],
    [-0.0085649, -0.1532726, 1.161839],
];
const SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529317, 0.330092, 0.140588],
    [0.09836802, 0.873465, 0.02816899],
    [0.01687899, 0.117663, 0.865457],
];

/// A tint adds a hue's colour less this weighting of it, which is what keeps greys about as
/// bright as they were (reds and blues come out a little darker, greens a little lighter).
const TINT_NEUTRAL: [f32; 3] = [0.48, 0.42, 0.10];
/// How strong a tint at saturation 100 is where its zone is at full strength.
const TINT: f32 = 0.5434;
/// The Global wheel's tint is weaker than a zone's.
const GLOBAL_TINT: f32 = 0.6231;
/// How much a luminance of 100 moves each zone, as a fraction of the whole scale.
const LIFT: [f32; 4] = [0.1189, 0.1287, 0.1281, 0.1393];
/// The highlights' lift fades out over this much of the scale below white.
const WHITE_ROLL_OFF: f32 = 0.1468;
/// Entries in the lookups, less one.
const STEPS: usize = 1024;

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much room a tone has for colour: none at black and at white, most a little above the
/// middle.
fn room(tone: f32) -> f32 {
    let tone = tone.clamp(0.0, 1.0);
    tone.powf(0.6506) * (1.0 - tone.powf(3.8363))
}

/// How much of the shadows, midtones and highlights a tone (0–1) gets, each 0 to 1.
///
/// `balance` is −1 to 1 and `blending` 0 to 1. The shadows fade out and the highlights fade in
/// across the scale, each with a tail into the other's end that Blending lengthens (none at 0);
/// the midtones are what the two leave. At the default Blending the three add up to one.
pub fn zone_weights(tone: f32, balance: f32, blending: f32) -> [f32; 3] {
    // Balance bends the scale: positive lifts every tone towards the highlights.
    let t = tone.clamp(0.0, 1.0).powf(2f32.powf(-1.5775 * balance));
    let spread = (blending - 0.5) * 2.0;
    let width = 1.0 - 0.5898 * spread;
    let tail = (1.0 + 2.8688 * spread).max(0.0);
    let (shadow_width, highlight_width) = (0.3714 * width, 0.3332 * width);
    let shadows = (1.0 - smooth(0.3428 - shadow_width, 0.3428 + shadow_width, t)).max((0.3795 * tail * (1.0 - t)).min(1.0));
    let highlights = smooth(0.7003 - highlight_width, 0.7003 + highlight_width, t).max((0.3329 * tail * t).min(1.0));
    [shadows, (1.0 - shadows - highlights).clamp(0.0, 1.0), highlights]
}

/// What a tint of this hue adds to a pixel, in ProPhoto RGB.
fn tint_of(hue: f32) -> [f32; 3] {
    let sector = hue.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (sector.rem_euclid(2.0) - 1.0).abs();
    let rgb = match sector as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    };
    let neutral = rgb[0] * TINT_NEUTRAL[0] + rgb[1] * TINT_NEUTRAL[1] + rgb[2] * TINT_NEUTRAL[2];
    rgb.map(|c| c - neutral)
}

fn decode(v: f32) -> f32 {
    if v <= 0.04045 { v.max(0.0) / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v.max(0.0) * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn transform(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// A table of evenly spaced values over 0–1, read between entries.
fn lookup(table: &[f32], x: f32) -> f32 {
    let position = x.clamp(0.0, 1.0) * (table.len() - 1) as f32;
    let i = (position as usize).min(table.len() - 2);
    let f = position - i as f32;
    table[i] * (1.0 - f) + table[i + 1] * f
}

/// The grade for one develop pass: for each brightness, the colour and the lift to add.
pub struct Grade {
    /// Added to red, green and blue (in ProPhoto RGB, tone-curve encoded) by brightness: the
    /// tints and the lift together.
    pub(crate) add: Vec<[f32; 3]>,
    pub(crate) decode: Vec<f32>,
    pub(crate) encode: Vec<f32>,
}

impl Grade {
    /// The grade for `settings`, or `None` when it changes nothing: no zone has any saturation
    /// or luminance (a hue alone does nothing), or the panel is switched off.
    pub fn new(settings: &Settings) -> Option<Self> {
        let value = |zone: Zone, part: Part| settings.get(Param::Grade(zone, part));
        let active = Zone::ALL
            .iter()
            .any(|&zone| value(zone, Part::Saturation) != 0.0 || value(zone, Part::Luminance) != 0.0);
        if !settings.grade_on || !active {
            return None;
        }
        let balance = settings.get(Param::GradeBalance) / 100.0;
        let blending = settings.get(Param::GradeBlending) / 100.0;
        let colours = Zone::ALL.map(|zone| {
            let strength = value(zone, Part::Saturation) / 100.0 * TINT;
            tint_of(value(zone, Part::Hue)).map(|c| c * strength)
        });
        let lifts: [f32; 4] = std::array::from_fn(|zone| value(Zone::ALL[zone], Part::Luminance) / 100.0 * LIFT[zone]);
        let add = (0..=STEPS)
            .map(|i| {
                let tone = i as f32 / STEPS as f32;
                let [shadows, midtones, highlights] = zone_weights(tone, balance, blending);
                let room = room(tone);
                // The tints: each zone's by its share, Global's everywhere, all within the room
                // the tone has.
                let shares = [shadows, midtones, highlights, GLOBAL_TINT];
                let mut out = [0.0f32; 3];
                for zone in 0..4 {
                    for c in 0..3 {
                        out[c] += room * shares[zone] * colours[zone][c];
                    }
                }
                // The lifts: the shadows' reaches black, the highlights' fades out before
                // white, and Global's keeps both ends where they are.
                let lift = lifts[0] * shadows
                    + lifts[1] * midtones
                    + lifts[2] * highlights * ((1.0 - tone) / WHITE_ROLL_OFF).min(1.0)
                    + lifts[3] * room;
                out.map(|c| c + lift)
            })
            .collect();
        const CURVE: usize = 4096;
        Some(Grade {
            add,
            decode: (0..=CURVE).map(|i| decode(i as f32 / CURVE as f32)).collect(),
            encode: (0..=CURVE).map(|i| encode(i as f32 / CURVE as f32)).collect(),
        })
    }

    /// A pixel (sRGB, tone-curve encoded) through the grade.
    ///
    /// The pixel may be a colour outside sRGB (a channel below zero) and may leave as one: the
    /// tone curve is mirrored below zero on the way in and on the way out. ProPhoto RGB holds
    /// nearly every such colour with all three channels above zero, where the grade is what
    /// it always was; what little a colour has below zero even there is set aside while the
    /// tint is added and put back after. Values past white are held at white, as before.
    pub fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        let linear = v.map(|c| mirrored(&self.decode, c));
        let light = transform(&SRGB_TO_PROPHOTO, linear);
        let wide = light.map(|c| lookup(&self.encode, c));
        // The pixel's brightness picks what it gets.
        let position = ((wide[0] + wide[1] + wide[2]) / 3.0).clamp(0.0, 1.0) * STEPS as f32;
        let i = (position as usize).min(STEPS - 1);
        let f = position - i as f32;
        let (a, b) = (self.add[i], self.add[i + 1]);
        let graded = [0, 1, 2].map(|c| lookup(&self.decode, wide[c] + a[c] * (1.0 - f) + b[c] * f) + light[c].min(0.0));
        transform(&PROPHOTO_TO_SRGB, graded).map(|c| mirrored(&self.encode, c))
    }
}

/// [`lookup`] for a curve that runs the same way either side of zero.
#[inline]
fn mirrored(table: &[f32], x: f32) -> f32 {
    if x < 0.0 { -lookup(table, -x) } else { lookup(table, x) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::luma;

    fn settings(values: &[(Zone, Part, f32)]) -> Settings {
        let pairs: Vec<(Param, f32)> = values.iter().map(|&(zone, part, v)| (Param::Grade(zone, part), v)).collect();
        Settings::default().with(&pairs)
    }

    fn chroma(v: [f32; 3]) -> f32 {
        v[0].max(v[1]).max(v[2]) - v[0].min(v[1]).min(v[2])
    }

    #[test]
    fn zones_follow_brightness_and_balance_and_blending_reshape_them() {
        let [s, m, h] = zone_weights(0.05, 0.0, 0.5);
        assert!(s > 0.9 && h < 0.05 && m < 0.1, "{s} {m} {h}");
        let [s, m, h] = zone_weights(0.5, 0.0, 0.5);
        assert!(m > 0.5 && s < 0.3 && h < 0.3, "{s} {m} {h}");
        let [s, _, h] = zone_weights(0.95, 0.0, 0.5);
        assert!(h > 0.85 && s < 0.05);
        // At the default Blending the three share every tone between them, and every weight
        // moves smoothly up the scale whatever the sliders say.
        // (From just above black: Balance bends the scale steeply there, where a tone has no
        // room for colour anyway.)
        let mut tone = 0.01;
        while tone < 1.0 {
            let [s, m, h] = zone_weights(tone, 0.0, 0.5);
            assert!((s + m + h - 1.0).abs() < 1e-5, "{tone}: {s} {m} {h}");
            for (balance, blending) in [(0.0, 0.5), (0.6, 0.0), (-1.0, 1.0)] {
                let (a, b) = (zone_weights(tone, balance, blending), zone_weights(tone + 0.002, balance, blending));
                assert!((0..3).all(|i| (a[i] - b[i]).abs() < 0.03), "a jump at {tone} with {balance} {blending}");
            }
            tone += 0.002;
        }
        // Positive Balance gives a mid grey more of the highlights; negative, of the shadows.
        assert!(zone_weights(0.4, 0.8, 0.5)[2] > zone_weights(0.4, 0.0, 0.5)[2] + 0.2);
        assert!(zone_weights(0.4, -0.8, 0.5)[0] > zone_weights(0.4, 0.0, 0.5)[0] + 0.2);
        // More Blending runs the shadows and the highlights further into each other.
        assert!(zone_weights(0.75, 0.0, 1.0)[0] > zone_weights(0.75, 0.0, 0.5)[0] + 0.1);
        assert!(zone_weights(0.75, 0.0, 0.5)[0] > zone_weights(0.75, 0.0, 0.0)[0]);
        assert!(zone_weights(0.25, 0.0, 1.0)[2] > zone_weights(0.25, 0.0, 0.5)[2] + 0.1);
    }

    #[test]
    fn a_tint_colours_its_zone_and_leaves_black_and_white_alone() {
        assert!(Grade::new(&Settings::default()).is_none());
        assert!(Grade::new(&settings(&[(Zone::Shadows, Part::Hue, 220.0)])).is_none(), "a hue alone does nothing");
        // Blue shadows, orange highlights: the classic split tone.
        let grade = Grade::new(&settings(&[
            (Zone::Shadows, Part::Hue, 230.0),
            (Zone::Shadows, Part::Saturation, 60.0),
            (Zone::Highlights, Part::Hue, 40.0),
            (Zone::Highlights, Part::Saturation, 60.0),
        ]))
        .unwrap();
        let (dark, light) = (grade.apply([0.2; 3]), grade.apply([0.8; 3]));
        assert!(dark[2] > dark[0] + 0.08 && dark[2] > dark[1], "shadows go blue: {dark:?}");
        assert!(light[0] > light[2] + 0.08 && light[0] > light[1], "highlights go orange: {light:?}");
        // Brightness stays about where it was.
        for (before, after) in [(0.2, dark), (0.8, light)] {
            assert!((luma(after) - before).abs() < 0.02, "{before} to {}", luma(after));
        }
        // Black and white stay neutral, and a grey the tints don't reach comes through as it was.
        assert_eq!(grade.apply([0.0; 3]), [0.0; 3]);
        let white = grade.apply([1.0; 3]);
        assert!(white.iter().all(|c| (c - 1.0).abs() < 2e-3), "{white:?}");
        // More saturation, more colour; and the tint fades smoothly up the scale.
        let weak = Grade::new(&settings(&[(Zone::Shadows, Part::Hue, 230.0), (Zone::Shadows, Part::Saturation, 20.0)])).unwrap();
        assert!(chroma(weak.apply([0.2; 3])) < chroma(dark) * 0.5);
        let mut grey = 0.0;
        while grey < 1.0 {
            let (a, b) = (grade.apply([grey; 3]), grade.apply([grey + 0.004; 3]));
            assert!((0..3).all(|c| (b[c] - a[c]).abs() < 0.03), "a step at {grey}");
            grey += 0.004;
        }
        // The trip into ProPhoto and back leaves an untinted colour where it was.
        let lifted = Grade::new(&settings(&[(Zone::Shadows, Part::Luminance, 1.0)])).unwrap();
        let colour = lifted.apply([0.9, 0.6, 0.3]);
        assert!(colour.iter().zip([0.9, 0.6, 0.3]).all(|(a, b)| (a - b).abs() < 2e-3), "{colour:?}");
    }

    /// A colour outside sRGB (a channel below zero) is graded like any other and may stay
    /// outside; a tint may take a colour out of sRGB; values past white are held at white
    /// as they always were.
    #[test]
    fn colours_outside_srgb_go_in_and_come_out() {
        // A grade that all but does nothing gives such colours back: one Display P3 holds,
        // and one so far out that ProPhoto RGB has a channel below zero for it too.
        let slight = Grade::new(&settings(&[(Zone::Shadows, Part::Luminance, 1.0)])).unwrap();
        for wide in [[0.9, -0.23, -0.15], [0.5, -0.1, 0.3], [-0.4, 0.8, -0.2], [-0.6, 0.2, 1.0]] {
            let out = slight.apply(wide);
            assert!((0..3).all(|c| (out[c] - wide[c]).abs() < 5e-3), "{wide:?} came back as {out:?}");
        }
        let prophoto = transform(&SRGB_TO_PROPHOTO, [-0.6f32, 0.2, 1.0].map(|c| c.signum() * decode(c.abs())));
        assert!(prophoto[0] < 0.0, "outside ProPhoto RGB: {prophoto:?}");
        // Orange highlights on a red sRGB cannot hold: tinted, and still outside sRGB. Had the
        // colour been pulled inside first, the result would be another colour.
        let grade = Grade::new(&settings(&[(Zone::Highlights, Part::Hue, 40.0), (Zone::Highlights, Part::Saturation, 60.0), (Zone::Shadows, Part::Hue, 230.0), (Zone::Shadows, Part::Saturation, 60.0)])).unwrap();
        let (wide, held) = (grade.apply([0.9, -0.23, -0.15]), grade.apply([0.9, 0.0, 0.0]));
        assert!(wide[1] < -0.02 || wide[2] < -0.02, "{wide:?}");
        assert!((0..3).any(|c| (wide[c] - held[c]).abs() > 0.05), "{wide:?} against {held:?}");
        // A blue tint on a red inside sRGB takes it out of sRGB: more blue than the red has
        // room for goes below zero in green.
        let tinted = Grade::new(&settings(&[(Zone::Global, Part::Hue, 250.0), (Zone::Global, Part::Saturation, 100.0)])).unwrap().apply([0.7, 0.02, 0.02]);
        assert!(tinted.iter().any(|&c| c < -0.01), "{tinted:?}");
        // No step where a channel crosses zero.
        let (above, below) = (grade.apply([0.5, 1e-5, 0.3]), grade.apply([0.5, -1e-5, 0.3]));
        assert!((0..3).all(|c| (above[c] - below[c]).abs() < 2e-3), "{above:?} and {below:?}");
        // Past white: held at white, on the way in and on the way out.
        assert_eq!(grade.apply([1.4, 1.2, 1.1]), grade.apply([1.0, 1.0, 1.0]));
        assert!(grade.apply([1.4, 0.9, 0.2]).iter().all(|&c| c <= 1.0));
    }

    #[test]
    fn midtones_global_and_luminance() {
        // A midtone tint is strongest in the middle and leaves the ends nearly alone.
        let mid = Grade::new(&settings(&[(Zone::Midtones, Part::Hue, 120.0), (Zone::Midtones, Part::Saturation, 80.0)])).unwrap();
        assert!(chroma(mid.apply([0.5; 3])) > 3.0 * chroma(mid.apply([0.1; 3])));
        let out = mid.apply([0.5; 3]);
        assert!(out[1] > out[0] && out[1] > out[2], "green: {out:?}");
        // Global tints every tone that has room for it, more weakly than a zone does its own.
        let global = Grade::new(&settings(&[(Zone::Global, Part::Hue, 0.0), (Zone::Global, Part::Saturation, 50.0)])).unwrap();
        for grey in [0.15, 0.5, 0.85] {
            let out = global.apply([grey; 3]);
            assert!(out[0] > out[1] + 0.04 && out[0] > out[2] + 0.04, "red at {grey}: {out:?}");
        }
        let zone = Grade::new(&settings(&[(Zone::Midtones, Part::Hue, 0.0), (Zone::Midtones, Part::Saturation, 50.0)])).unwrap();
        assert!(chroma(zone.apply([0.15; 3])) < chroma(global.apply([0.15; 3])), "the midtones don't reach the shadows");
        // Luminance: the shadows' lifts black itself and leaves the top alone; the highlights'
        // stops short of white; Global's keeps both ends.
        let lifted = Grade::new(&settings(&[(Zone::Shadows, Part::Luminance, 100.0)])).unwrap();
        assert!(lifted.apply([0.0; 3])[0] > 0.08 && lifted.apply([0.1; 3])[0] > 0.18);
        assert!((lifted.apply([0.95; 3])[0] - 0.95).abs() < 0.01);
        let bright = Grade::new(&settings(&[(Zone::Highlights, Part::Luminance, 100.0)])).unwrap();
        assert!(bright.apply([0.75; 3])[0] > 0.82 && (bright.apply([1.0; 3])[0] - 1.0).abs() < 2e-3);
        assert!((bright.apply([0.1; 3])[0] - 0.1).abs() < 0.01);
        let darker = Grade::new(&settings(&[(Zone::Global, Part::Luminance, -50.0)])).unwrap();
        assert!(darker.apply([0.5; 3])[0] < 0.46 && darker.apply([0.0; 3])[0] == 0.0);
        assert!((darker.apply([1.0; 3])[0] - 1.0).abs() < 2e-3);
        // Switched off, there is no grade; the values stay.
        let mut off = settings(&[(Zone::Global, Part::Saturation, 50.0)]);
        off.grade_on = false;
        assert!(Grade::new(&off).is_none() && off.get(Param::Grade(Zone::Global, Part::Saturation)) == 50.0);
    }

    #[test]
    fn names_are_stable() {
        assert_eq!(key(Zone::Midtones, Part::Saturation), "grade_midtones_saturation");
        assert_eq!(history_label(Zone::Global, Part::Luminance), "Global luminance");
        assert_eq!(crs_path(Zone::Shadows, Part::Hue), "crs:SplitToningShadowHue");
        assert_eq!(crs_path(Zone::Shadows, Part::Luminance), "crs:ColorGradeShadowLum");
        assert_eq!(crs_path(Zone::Midtones, Part::Saturation), "crs:ColorGradeMidtoneSat");
        assert_eq!(crs_path(Zone::Highlights, Part::Saturation), "crs:SplitToningHighlightSaturation");
        assert_eq!(crs_path(Zone::Global, Part::Hue), "crs:ColorGradeGlobalHue");
    }
}
