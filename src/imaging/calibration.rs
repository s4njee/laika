//! Calibration (L22): where the three primaries sit, and a tint for the shadows.
//!
//! Each primary has a Hue (which way it leans towards its neighbours) and a Saturation (how
//! pure it is). Moving one changes every colour that has some of that primary in it, and
//! leaves greys alone. It is done once, as a matrix on the light before white balance.
//! Shadow tint leans the dark tones towards green (negative) or magenta (positive).
//!
//! The directions are Lightroom's: positive Hue leans red towards orange, green towards aqua
//! and blue towards purple. How far each goes is Laika's own.

use super::develop::{Param, Settings};

/// How far a primary leans at ±100 Hue, and how much purer or paler it gets at ±100 Saturation.
const LEAN: f32 = 0.3;
const PURITY: f32 = 0.35;
/// The shadow tint at ±100, in display units at black.
const TINT: f32 = 0.06;

pub struct Calibration {
    /// Rows sum to 1: a grey stays the grey it was. `None` when the primaries are at rest.
    primaries: Option<[[f32; 3]; 3]>,
    pub(crate) tint: f32,
}

impl Calibration {
    pub fn new(settings: &Settings) -> Option<Calibration> {
        if !settings.calibration_on || Param::CALIBRATION.iter().all(|&p| settings.get(p) == 0.0) {
            return None;
        }
        let get = |p: Param| settings.get(p) / 100.0;
        let moves = [
            (get(Param::CalRedHue), get(Param::CalRedSaturation)),
            (get(Param::CalGreenHue), get(Param::CalGreenSaturation)),
            (get(Param::CalBlueHue), get(Param::CalBlueSaturation)),
        ];
        let primaries = moves.iter().any(|&m| m != (0.0, 0.0)).then(|| {
            // What each primary becomes: leaning towards the next primary (red, green, blue,
            // red) or the one before, then drawn towards grey or pushed away from it.
            let mut columns = [[0.0f32; 3]; 3];
            for (i, &(hue, saturation)) in moves.iter().enumerate() {
                let (next, before) = ((i + 1) % 3, (i + 2) % 3);
                let mut colour = [0.0f32; 3];
                colour[i] = 1.0;
                colour[next] = hue.max(0.0) * LEAN;
                colour[before] = (-hue).max(0.0) * LEAN;
                let grey = (colour[0] + colour[1] + colour[2]) / 3.0;
                columns[i] = colour.map(|c| grey + (c - grey) * (1.0 + saturation * PURITY));
            }
            // As rows, scaled so that equal red, green and blue still come out equal.
            let mut rows = [[0.0f32; 3]; 3];
            for (r, row) in rows.iter_mut().enumerate() {
                let sum: f32 = (0..3).map(|c| columns[c][r]).sum();
                for (c, cell) in row.iter_mut().enumerate() {
                    *cell = columns[c][r] / sum;
                }
            }
            rows
        });
        Some(Calibration { primaries, tint: get(Param::CalShadowTint) * TINT })
    }

    /// `matrix` (white balance and exposure) with the primaries moved first.
    pub fn before(&self, matrix: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
        let Some(p) = &self.primaries else { return matrix };
        let mut out = [[0.0f32; 3]; 3];
        for (r, row) in out.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| matrix[r][k] * p[k][c]).sum();
            }
        }
        out
    }

    /// The light as white balance is given it: with the primaries moved.
    pub fn moved(&self, light: [f32; 3]) -> [f32; 3] {
        match &self.primaries {
            Some(p) => [0, 1, 2].map(|r| p[r][0] * light[0] + p[r][1] * light[1] + p[r][2] * light[2]),
            None => light,
        }
    }

    /// A display colour with the shadow tint on it: all of it at black, none from the
    /// midtones up, and as bright as it was. The tint is added, so a colour outside sRGB (a
    /// channel below zero) keeps what it has there.
    #[inline]
    pub fn tint_shadows(&self, v: [f32; 3]) -> [f32; 3] {
        if self.tint == 0.0 {
            return v;
        }
        let l = super::develop::luma_in_range(v).clamp(0.0, 1.0);
        let dark = (1.0 - l / 0.5).max(0.0);
        let t = self.tint * dark * dark;
        // Magenta is red and blue up and green down, in the proportions that keep brightness.
        [v[0] + t, v[1] - t * (0.2126 + 0.0722) / 0.7152, v[2] + t]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn through(calibration: &Calibration, colour: [f32; 3]) -> [f32; 3] {
        let m = calibration.before([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        [0, 1, 2].map(|r| m[r][0] * colour[0] + m[r][1] * colour[1] + m[r][2] * colour[2])
    }

    /// Greys stay grey whatever the primaries do; a primary leans the way its Hue says and
    /// gets purer or paler with its Saturation; the others are left where they were.
    #[test]
    fn primaries_move_colours_and_leave_greys() {
        assert!(Calibration::new(&Settings::default()).is_none());
        let all = Settings::default().with(&[
            (Param::CalRedHue, 60.0),
            (Param::CalRedSaturation, -40.0),
            (Param::CalGreenHue, -80.0),
            (Param::CalGreenSaturation, 100.0),
            (Param::CalBlueHue, 30.0),
            (Param::CalBlueSaturation, 50.0),
        ]);
        let grey = through(&Calibration::new(&all).unwrap(), [0.4, 0.4, 0.4]);
        assert!(grey.iter().all(|c| (c - 0.4).abs() < 1e-5), "{grey:?}");

        let red = [0.8, 0.1, 0.1];
        let lean = |hue: f32| through(&Calibration::new(&Settings::default().with(&[(Param::CalRedHue, hue)])).unwrap(), red);
        // Towards orange: more green in a red. Towards magenta: more blue.
        assert!(lean(100.0)[1] > red[1] + 0.1 && lean(100.0)[2] < red[2] + 0.02, "{:?}", lean(100.0));
        assert!(lean(-100.0)[2] > red[2] + 0.1 && lean(-100.0)[1] < red[1] + 0.02, "{:?}", lean(-100.0));
        let pure = |saturation: f32| {
            let out = through(&Calibration::new(&Settings::default().with(&[(Param::CalRedSaturation, saturation)])).unwrap(), red);
            out[0] - out[1].max(out[2])
        };
        assert!(pure(100.0) > 0.7 + 0.05 && pure(-100.0) < 0.7 - 0.05, "{} and {}", pure(100.0), pure(-100.0));
        // The red primary's sliders leave a pure blue almost where it was.
        let blue = through(&Calibration::new(&Settings::default().with(&[(Param::CalRedHue, 100.0)])).unwrap(), [0.0, 0.0, 0.9]);
        assert!((blue[2] - 0.9).abs() < 0.2 && blue[0].abs() < 0.05, "{blue:?}");
        // The panel's switch turns it off.
        let mut off = all;
        off.calibration_on = false;
        assert!(Calibration::new(&off).is_none());
    }

    /// Calibration on a colour outside sRGB (light below zero in a channel): the primaries
    /// move it as they move any light, and the shadow tint is added to it as it is, weighed
    /// by the brightness of the part of it sRGB holds.
    #[test]
    fn colours_outside_srgb_are_calibrated_as_they_are() {
        let calibration = Calibration::new(&Settings::default().with(&[(Param::CalRedHue, 60.0), (Param::CalBlueSaturation, 50.0), (Param::CalShadowTint, 100.0)])).unwrap();
        let (wide, mirror) = ([0.6, -0.02, -0.01], [-0.6, 0.02, 0.01]);
        let (moved, back) = (calibration.moved(wide), calibration.moved(mirror));
        assert!((0..3).all(|c| (moved[c] + back[c]).abs() < 1e-6), "the matrix has no floor at zero: {moved:?} {back:?}");
        assert!(through(&calibration, wide)[2] < 0.0, "still outside sRGB");
        // The tint: what it adds to a dark colour outside sRGB is what it adds to the nearest
        // one inside, and the channels below zero stay there.
        let (outside, inside) = (calibration.tint_shadows([0.2, -0.1, -0.05]), calibration.tint_shadows([0.2, 0.0, 0.0]));
        assert!(outside[0] > 0.2 && outside[1] < -0.1 && (outside[0] - inside[0]).abs() < 1e-6);
        assert!((outside[1] + 0.1 - inside[1]).abs() < 1e-6 && (outside[2] + 0.05 - inside[2]).abs() < 1e-6);
    }

    #[test]
    fn the_shadow_tint_reaches_the_dark_tones_only() {
        let magenta = Calibration::new(&Settings::default().with(&[(Param::CalShadowTint, 100.0)])).unwrap();
        let dark = magenta.tint_shadows([0.05, 0.05, 0.05]);
        assert!(dark[0] > 0.08 && dark[2] > 0.08 && dark[1] < 0.05, "{dark:?}");
        assert!((crate::imaging::luma(dark) - 0.05).abs() < 1e-4, "as bright as it was");
        assert_eq!(magenta.tint_shadows([0.6, 0.6, 0.6]), [0.6, 0.6, 0.6]);
        let green = Calibration::new(&Settings::default().with(&[(Param::CalShadowTint, -100.0)])).unwrap().tint_shadows([0.05; 3]);
        assert!(green[1] > 0.05 && green[0] < 0.05);
    }
}
