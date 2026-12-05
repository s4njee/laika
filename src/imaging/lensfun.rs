//! Lens corrections from the Lensfun database.
//!
//! This module reads the Lensfun lens database (the XML files of `data/db` in the Lensfun
//! repository, CC BY-SA 3.0, shipped with the application as data) and turns a lens plus the
//! parameters of one photograph into correction coefficients: radial distortion, lateral
//! chromatic aberration (TCA) and vignetting.
//!
//! It is an independent implementation, written from the formulas and conventions that Lensfun
//! documents. No Lensfun library code (LGPL-3) is contained here. The references below name the
//! place in the Lensfun sources (git master, database format version 2) where each convention is
//! defined, so that it can be checked again.
//!
//! # The convention of this module
//!
//! All radii are measured from the centre of the photograph in units of the photograph's
//! half-diagonal: `r = 1` at the corner of the photo, whatever its sensor size or aspect ratio.
//! See [`Correction`] for the exact meaning of each coefficient set.
//!
//! # The conventions of the database, and how they are converted
//!
//! ## Units of the radius
//!
//! (Lensfun: the comment "About coordinate systems in Lensfun" at the top of
//! `libs/lensfun/modifier.cpp`, and the three `rescale_polynomial_coefficients` functions in
//! `mod-coord.cpp`, `mod-subpix.cpp` and `mod-color.cpp`.)
//!
//! * The distortion models `ptlens`, `poly3`, `poly5` and the TCA models `linear`, `poly3` use the
//!   Hugin (PanoTools) radius: `r = 1` at **half the shorter side** of the *calibration* images.
//!   In millimetres on the sensor that is
//!   `h = 43.267 / crop_calib / sqrt(1 + aspect_calib^2) / 2`, with 43.267 = hypot(36, 24), the
//!   lens entry's `<cropfactor>` and its `<aspect-ratio>` (longer over shorter side, 1.5 when
//!   absent).
//! * The vignetting model `pa` uses `r = 1` at the **corner** of the calibration images, that is
//!   `43.267 / crop_calib / 2` millimetres. The aspect ratio does not enter.
//! * Lensfun itself works in units of the focal length (pixel -> millimetres through the
//!   *photo's* crop factor and pixel diagonal, then divided by the real focal length, see
//!   `lfModifier::lfModifier`), and rescales the database coefficients into those units. The
//!   focal length cancels for every polynomial model; what remains is that a coefficient set is
//!   tied to a physical distance on the sensor. This is the whole "crop factor / aspect ratio
//!   rescaling": the photo's half-diagonal is `43.267 / crop_photo / 2` mm, therefore
//!
//!   ```text
//!   s = (Hugin unit) / (photo half-diagonal) = (crop_photo / crop_calib) / sqrt(1 + aspect_calib^2)
//!   v = (pa unit)    / (photo half-diagonal) =  crop_photo / crop_calib
//!   ```
//!
//!   Only the photo's diagonal (its crop factor) matters. The photo's own aspect ratio never
//!   enters: [`Shot::aspect`] is part of the API but is not needed by the mathematics, because
//!   this module's unit is already the photo's half-diagonal.
//!
//! ## Distortion
//!
//! (Lensfun: `ModifyCoord_Dist_PTLens`, `ModifyCoord_Dist_Poly3`, `ModifyCoord_Dist_Poly5` and the
//! note about PT-based models at the top of `mod-coord.cpp`.) With `ru` the radius in the
//! corrected image and `rd` the radius in the image as shot, both in Hugin units:
//!
//! ```text
//! ptlens  rd = ru (a ru^3 + b ru^2 + c ru + d),   d = 1 - a - b - c
//! poly3   rd = ru (k1 ru^2 + d),                  d = 1 - k1
//! poly5   rd = ru (1 + k1 ru^2 + k2 ru^4)
//! ```
//!
//! Substituting `r_hugin = r / s` gives the quartic of [`Correction::distortion`] exactly; no
//! approximation is involved for any of the three models:
//!
//! ```text
//! ptlens  [d, c/s, b/s^2, a/s^3, 0]
//! poly3   [d, 0,   k1/s^2, 0,    0]
//! poly5   [1, 0,   k1/s^2, 0,    k2/s^4]
//! ```
//!
//! The term `d` is where two conventions exist, and they differ only by a uniform magnification
//! of the corrected image:
//!
//! * Hugin and PTLens, where the models come from and in whose terms the coefficients were
//!   fitted, keep `d`. The circle through the middle of the longer edges (half the shorter side
//!   of the calibration frame) stays where it is, and the centre of the corrected image is
//!   magnified by `1/d`. **This is what [`Correction::distortion`] returns** (`c[0] = d`).
//! * Lensfun git master divides `d` out (`a' = a/d^4`, `b' = b/d^3`, `c' = c/d^2`, `d' = 1`, in
//!   `rescale_polynomial_coefficients` of `mod-coord.cpp`), which scales the corrected image by
//!   the factor `d` so that its centre keeps the magnification of the original and the focal
//!   length is preserved for the projection changes that follow.
//!   [`Correction::distortion_unit_centre`] returns that form; [`Correction::distortion_scaled`]
//!   gives any other magnification.
//!
//! ## What database version 2 and the "real focal length" change
//!
//! Version 1 added `<aspect-ratio>` (before that 3:2 was assumed). Version 2 moved the real focal
//! length from a `<real-focal-length>` element into the `real-focal` attribute of `<distortion>`
//! and added the `acm` models. When `real-focal` is absent Lensfun derives it as
//! `focal * d` for ptlens and poly3 (`_xml_start_element` in `database.cpp`). The real focal
//! length is the unit of Lensfun's internal coordinates and is needed for changing the
//! projection (fisheye to rectilinear) and for perspective correction. For the polynomial models
//! it cancels out of the correction, so this module parses and ignores it.
//!
//! ## Lateral chromatic aberration
//!
//! (Lensfun: `ModifyCoord_TCA_Linear`, `ModifyCoord_TCA_Poly3` in `mod-subpix.cpp`.) In Hugin
//! units, in the image *as shot* (Lensfun applies it after the distortion step of the same
//! lookup, i.e. on distorted coordinates):
//!
//! ```text
//! linear  r_red = r kr,                      r_blue = r kb
//! poly3   r_red = r (br r^2 + cr r + vr),    r_blue = r (bb r^2 + cb r + vb)
//! ```
//!
//! Converted: `[v, c/s, b/s^2, 0, 0]` per channel (`[k, 0, 0, 0, 0]` for linear). Exact.
//!
//! ## Vignetting
//!
//! (Lensfun: `ModifyColor_DeVignetting_PA` in `mod-color.cpp`.) The `pa` model says the lens
//! recorded the pixel at radius `r` multiplied by `1 + k1 r^2 + k2 r^4 + k3 r^6`, `r = 1` at the
//! corner of the calibration frame; the correction divides by it. Converted:
//! `[k1/v^2, k2/v^4, k3/v^6]`. Vignetting is measured on, and applied to, the image as shot.
//!
//! ## A calibration made on a different sensor
//!
//! Lensfun uses a calibration only when `crop_photo / crop_calib >= 0.96`, i.e. when the photo's
//! sensor is not larger than the calibration's (`lfLens::InterpolateDistortion` and its siblings
//! in `lens.cpp`): the polynomials say nothing about the image circle outside the frame they were
//! fitted on. [`Lens::correction`] follows that rule and returns an empty [`Correction`]
//! otherwise ([`Lens::covers`]). For a smaller sensor (larger crop factor) the coefficients are
//! rescaled with `s` and `v` above.
//!
//! # Interpolation between calibrations
//!
//! (Lensfun: the comment "Coefficient interpolation" and `InterpolateDistortion`,
//! `InterpolateTCA`, `InterpolateVignetting` in `lens.cpp`; described there, implemented here
//! independently.)
//!
//! * **Distortion and TCA** are interpolated by focal length, on the raw database coefficients
//!   and before the unit conversion. Because the coefficients fall off roughly as `1/f`, each is
//!   multiplied by the focal length of its entry, interpolated, and divided by the wanted focal
//!   length; the constant terms of TCA (`vr`, `vb`, `kr`, `kb`) are interpolated as they are.
//!   The curve is a cubic Hermite segment between the two bracketing entries, with tangents taken
//!   from the entries before and after (half the difference of the neighbours; the chord itself
//!   at either end of the table). With only two entries this is a straight line in `k * f`,
//!   which keeps every coefficient between the two calibrated values. Outside the calibrated
//!   focal range the nearest entry is used unchanged.
//! * **Vignetting** depends on focal length, aperture and focus distance. It is interpolated by
//!   inverse distance weighting with exponent 3.5 in the space
//!   `((f - fmin) / (fmax - fmin), 4 / aperture, 0.1 / distance)`, where `fmin..fmax` is the
//!   focal range of the lens. An entry closer than 1e-4 is used as it is. Differences from
//!   Lensfun: the three coordinates of the shot are first clamped to the calibrated range of the
//!   lens (Lensfun instead gives up when the nearest entry is further than 1 away), a missing
//!   distance is taken as 1000 m (the database's value for infinity), and without an aperture
//!   there is no vignetting correction.
//! * When a lens mixes models within one kind of correction, the model of the first entry is
//!   used and entries of another model are dropped, as in Lensfun.
//!
//! # What is not represented
//!
//! * The `acm` (Adobe camera model) distortion, TCA and vignetting entries: they are of degree 6
//!   with tangential terms and in focal-length units, and do not fit the quartic. They are
//!   skipped while parsing. (The shipped database contains none.)
//! * `<crop>`, `<center>` (decentred optical axis), `<field_of_view>`, `<type>` conversions: the
//!   distortion polynomial of a fisheye lens corrects towards the ideal projection of that lens
//!   type, not towards a rectilinear image. [`Lens::projection`] tells which.
//! * Translated names (`<maker lang="..">`, `<model lang="..">`): only the element without `lang`
//!   is kept, as it is the one that identifies the camera or lens.
//! * `cropfactor` / `aspect-ratio` attributes on `<calibration>`: the lens-level values are used
//!   (Lensfun master overrides the attributes with them too; the database has none).
//!
//! # Matching
//!
//! [`Database::find_camera`] compares names reduced to lower-case letters and digits, accepting
//! the model alone, make and model run together, or a model whose leading maker word is missing;
//! then falls back to a token comparison that tolerates extra words on one side but never
//! differing numbers or version numerals.
//!
//! [`Database::find_lens`] takes a lens name apart into a focal range, an aperture range and
//! words (letters and digits are separate words, as in Lensfun: "EF24" is "ef" and "24"). The
//! maker of the lens under comparison is ignored on both sides. Then:
//!
//! * The following must not contradict: focal range (0.75 %), aperture range (2 %; "f/4" against
//!   "f/4-5.6" contradicts), the letter glued to the aperture ("2.8G" against "2.8E"), the
//!   version numerals II, III, IV (an entry named "... I/II" stands for all versions), a
//!   converter on the lens ("+ 1.4x extender"), and a maker named in the wanted name.
//! * *Exact*: nothing is left over on either side.
//! * *Partial*: the remaining words of one name are all contained in the other, at least one
//!   word is shared, and `2 * common / (2 * common + left over)` is at least 0.7, where the focal
//!   range weighs 3, the aperture 2 and every word 1. Extra words are thus tolerated on one side
//!   only; a substituted word ("GM" for "ZA") is not.
//! * *Numbers only* ("24.0-70.0 mm f/2.8", as Nikon bodies report lenses): accepted when exactly
//!   one lens that fits the mount has these numbers, or when exactly one lens made for the
//!   camera's own mount is called just that in the database. Otherwise the name is ambiguous and
//!   `find_lens` returns nothing; [`Database::find_lenses`] lists the candidates.
//!
//! Exact beats partial beats numbers; within a class, lenses that fit the camera's mount
//! (directly or through the database's `<compat>` list) come first, then the better overlap,
//! then the calibration whose sensor is closest to the camera's. A lens that does not fit the
//! mount is returned only for an exact name or an overlap of 0.9 (adapted lenses). Lenses
//! calibrated on a smaller sensor than the camera's are left out, as their calibration does not
//! cover the frame. Fixed-lens cameras have a private mount (lower-case first letter): their lens
//! is found through it whatever the lens name says, preferring the entry marked "(Standard)" and
//! never assuming an entry for the lens with a converter attached.

use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Lensfun's limit for using a calibration on a slightly larger sensor.
const MIN_CROP_RATIO: f32 = 0.96;

/// The newest `<lensdatabase version="..">` understood.
const MAX_DB_VERSION: u32 = 2;

/// A usable focal length, f-number, distance or crop factor.
fn is_positive(x: f32) -> bool {
    x.is_finite() && x > 0.0
}

// ---------------------------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------------------------

/// The Lensfun database: cameras, lenses and mount compatibility.
#[derive(Clone, Debug, Default)]
pub struct Database {
    cameras: Vec<Camera>,
    camera_keys: Vec<CameraKey>,
    lenses: Vec<Lens>,
    lens_by_id: HashMap<u32, usize>,
    /// Lower-cased mount name -> lower-cased names of the mounts whose lenses fit it.
    mounts: HashMap<String, Vec<String>>,
    /// Words that name a lens maker ("tamron", "sigma"): in a wanted name they must not be
    /// ignored as an extra word.
    maker_vocabulary: HashSet<String>,
}

/// A camera body.
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    pub maker: String,
    pub model: String,
    pub mount: String,
    pub crop_factor: f32,
}

/// A lens with its calibrations.
#[derive(Clone, Debug)]
pub struct Lens {
    pub maker: String,
    pub model: String,
    pub mounts: Vec<String>,
    pub crop_factor: f32,
    /// Width over height of the calibration images (Lensfun's `aspect-ratio`, 1.5 when absent).
    pub aspect_ratio: f32,
    id: u32,
    projection: String,
    /// Focal range used to normalise the focal axis of the vignetting interpolation.
    focal_range: (f32, f32),
    distortion_model: DistortionModel,
    distortion: Vec<FocalEntry<3>>,
    tca_model: TcaModel,
    tca: Vec<FocalEntry<6>>,
    vignetting: Vec<VignettingEntry>,
    name: NameKey,
    maker_words: Vec<String>,
}

/// What the lens did for one photograph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    /// Focal length in millimetres, the real one from EXIF (not the 35 mm equivalent).
    pub focal: f32,
    /// f-number.
    pub aperture: Option<f32>,
    /// Subject distance in metres.
    pub distance: Option<f32>,
    /// Crop factor of the camera the photo was taken with.
    pub crop_factor: f32,
    /// Width over height of the photo (landscape orientation value, >= 1). Not needed by the
    /// mathematics (see the module documentation); kept so that callers describe the shot fully.
    pub aspect: f32,
}

/// Correction coefficients for one shot. Radii are in units of the PHOTO's half-diagonal
/// (r = 1 at the photo's corner), measured from the photo's centre.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Correction {
    /// `rd = ru * P(ru)`, `P(x) = c[0] + c[1] x + c[2] x^2 + c[3] x^3 + c[4] x^4`.
    /// ru is a radius in the corrected photo, rd the radius of the same point in the photo as shot.
    ///
    /// `c[0]` is Hugin's `d` and usually not exactly 1: the corrected photo keeps the circle at
    /// half the shorter side of the calibration frame in place and is magnified by `1/c[0]` at
    /// its centre. See [`Correction::distortion_unit_centre`] for Lensfun master's scaling.
    pub distortion: Option<[f32; 5]>,
    /// The same form for lateral chromatic aberration, red then blue:
    /// `r_channel = r_green * P(r_green)`, radii in the photo as shot.
    pub tca: Option<[[f32; 5]; 2]>,
    /// The lens recorded a pixel at radius r darker by the factor
    /// `1 + k[0] r^2 + k[1] r^4 + k[2] r^6` (k mostly negative); the correction divides by it.
    pub vignetting: Option<[f32; 3]>,
}

// ---------------------------------------------------------------------------------------------
// Calibration tables
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum DistortionModel {
    #[default]
    None,
    /// terms = [k1, 0, 0]
    Poly3,
    /// terms = [k1, k2, 0]
    Poly5,
    /// terms = [a, b, c]
    PtLens,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum TcaModel {
    #[default]
    None,
    /// terms = [kr, kb, 0, 0, 0, 0]
    Linear,
    /// terms = [vr, vb, cr, cb, br, bb]
    Poly3,
}

/// Coefficients calibrated at one focal length.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FocalEntry<const N: usize> {
    focal: f32,
    terms: [f32; N],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct VignettingEntry {
    focal: f32,
    aperture: f32,
    distance: f32,
    k: [f32; 3],
}

// ---------------------------------------------------------------------------------------------
// Correction
// ---------------------------------------------------------------------------------------------

impl Correction {
    /// `c[0] + c[1] x + c[2] x^2 + c[3] x^3 + c[4] x^4`.
    pub fn poly(c: &[f32; 5], x: f32) -> f32 {
        c[0] + x * (c[1] + x * (c[2] + x * (c[3] + x * c[4])))
    }

    /// The brightness factor of the lens at radius `r`: `1 + k[0] r^2 + k[1] r^4 + k[2] r^6`.
    pub fn vignetting_factor(k: &[f32; 3], r: f32) -> f32 {
        let r2 = r * r;
        1.0 + r2 * (k[0] + r2 * (k[1] + r2 * k[2]))
    }

    /// True when the lens offers nothing for this shot.
    pub fn is_empty(&self) -> bool {
        self.distortion.is_none() && self.tca.is_none() && self.vignetting.is_none()
    }

    /// The distortion polynomial for a corrected photo that is magnified by `k` relative to the
    /// one [`Correction::distortion`] describes (a point at radius `ru` there lies at `k * ru`
    /// here). The radius in the photo as shot is unchanged, hence `c'[i] = c[i] / k^(i + 1)`.
    pub fn distortion_scaled(&self, k: f32) -> Option<[f32; 5]> {
        let c = self.distortion?;
        if !is_positive(k) {
            return None;
        }
        let k = k as f64;
        let mut out = [0.0f32; 5];
        let mut power = k;
        for (o, &ci) in out.iter_mut().zip(c.iter()) {
            *o = (ci as f64 / power) as f32;
            power *= k;
        }
        Some(out)
    }

    /// The distortion polynomial in the scaling of Lensfun git master: `c[0] = 1`, the centre of
    /// the corrected photo keeps the magnification of the photo as shot (the corrected photo is
    /// the one of [`Correction::distortion`] scaled by its `c[0]`).
    pub fn distortion_unit_centre(&self) -> Option<[f32; 5]> {
        let d = self.distortion?[0];
        let mut out = self.distortion_scaled(d)?;
        out[0] = 1.0;
        Some(out)
    }
}

// ---------------------------------------------------------------------------------------------
// Lens
// ---------------------------------------------------------------------------------------------

impl Lens {
    /// Stable, non-zero, and unique within the shipped database: FNV-1a (32 bit) of maker, model
    /// and crop factor. Should two different lenses ever hash alike, the one added later gets the
    /// hash of its key with a counter appended, so the outcome depends only on the load order
    /// ([`Database::load_dir`] loads the files sorted by name).
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn has_distortion(&self) -> bool {
        !self.distortion.is_empty()
    }

    pub fn has_tca(&self) -> bool {
        !self.tca.is_empty()
    }

    pub fn has_vignetting(&self) -> bool {
        !self.vignetting.is_empty()
    }

    /// The projection the lens follows once its distortion is corrected: Lensfun's `<type>`,
    /// "rectilinear" when absent (others: "fisheye", "equisolid", "stereographic", ...).
    pub fn projection(&self) -> &str {
        &self.projection
    }

    /// The calibrated focal lengths of the distortion table, lowest and highest.
    pub fn distortion_focal_range(&self) -> Option<(f32, f32)> {
        Some((
            self.distortion.first()?.focal,
            self.distortion.last()?.focal,
        ))
    }

    /// Whether the calibration covers a sensor of this crop factor (Lensfun's rule: the photo's
    /// sensor may be at most about 4 % larger than the calibration's).
    pub fn covers(&self, crop_factor: f32) -> bool {
        is_positive(crop_factor)
            && is_positive(self.crop_factor)
            && crop_factor / self.crop_factor >= MIN_CROP_RATIO
    }

    /// The correction coefficients for one photograph, in units of its half-diagonal.
    pub fn correction(&self, shot: &Shot) -> Correction {
        let mut out = Correction::default();
        if !is_positive(shot.focal) || !self.covers(shot.crop_factor) {
            return out;
        }
        let focal = shot.focal as f64;
        // Size of the calibration frame's half-diagonal in photo half-diagonals (the `pa` unit) ...
        let v = shot.crop_factor as f64 / self.crop_factor as f64;
        // ... and of half its shorter side (the Hugin unit).
        let s = v / (1.0 + (self.aspect_ratio as f64).powi(2)).sqrt();

        if let Some(t) = interpolate_by_focal(&self.distortion, focal, [true; 3]) {
            let hugin = match self.distortion_model {
                DistortionModel::PtLens => Some([1.0 - t[0] - t[1] - t[2], t[2], t[1], t[0], 0.0]),
                DistortionModel::Poly3 => Some([1.0 - t[0], 0.0, t[0], 0.0, 0.0]),
                DistortionModel::Poly5 => Some([1.0, 0.0, t[0], 0.0, t[1]]),
                DistortionModel::None => None,
            };
            out.distortion = hugin.map(|q| hugin_to_photo(q, s));
        }

        let scaled = [false, false, true, true, true, true];
        if let Some(t) = interpolate_by_focal(&self.tca, focal, scaled) {
            out.tca = match self.tca_model {
                TcaModel::Linear => Some([
                    hugin_to_photo([t[0], 0.0, 0.0, 0.0, 0.0], s),
                    hugin_to_photo([t[1], 0.0, 0.0, 0.0, 0.0], s),
                ]),
                TcaModel::Poly3 => Some([
                    hugin_to_photo([t[0], t[2], t[4], 0.0, 0.0], s),
                    hugin_to_photo([t[1], t[3], t[5], 0.0, 0.0], s),
                ]),
                TcaModel::None => None,
            };
        }

        if let Some(aperture) = shot.aperture.filter(|a| is_positive(*a)) {
            // 1000 m is the database's value for infinity.
            let distance = shot.distance.filter(|d| is_positive(*d)).unwrap_or(1000.0);
            if let Some(k) = self.interpolate_vignetting(focal, aperture as f64, distance as f64) {
                let v2 = v * v;
                out.vignetting = Some([
                    (k[0] / v2) as f32,
                    (k[1] / (v2 * v2)) as f32,
                    (k[2] / (v2 * v2 * v2)) as f32,
                ]);
            }
        }
        out
    }

    /// Inverse distance weighting over (focal, aperture, distance); see the module documentation.
    fn interpolate_vignetting(&self, focal: f64, aperture: f64, distance: f64) -> Option<[f64; 3]> {
        let first = self.vignetting.first()?;
        let mut lo = [
            first.focal as f64,
            first.aperture as f64,
            first.distance as f64,
        ];
        let mut hi = lo;
        for e in &self.vignetting {
            for (i, x) in [e.focal as f64, e.aperture as f64, e.distance as f64]
                .into_iter()
                .enumerate()
            {
                lo[i] = lo[i].min(x);
                hi[i] = hi[i].max(x);
            }
        }
        let focal = focal.clamp(lo[0], hi[0]);
        let aperture = aperture.clamp(lo[1], hi[1]);
        let distance = distance.clamp(lo[2], hi[2]);

        let (fmin, fmax) = (self.focal_range.0 as f64, self.focal_range.1 as f64);
        let span = if fmax > fmin { fmax - fmin } else { 1.0 };
        let point = |f: f64, a: f64, d: f64| [(f - fmin) / span, 4.0 / a, 0.1 / d];
        let target = point(focal, aperture, distance);

        let mut sum = [0.0f64; 3];
        let mut total = 0.0f64;
        for e in &self.vignetting {
            let p = point(e.focal as f64, e.aperture as f64, e.distance as f64);
            let dist = ((p[0] - target[0]).powi(2)
                + (p[1] - target[1]).powi(2)
                + (p[2] - target[2]).powi(2))
            .sqrt();
            if dist < 1e-4 {
                return Some([e.k[0] as f64, e.k[1] as f64, e.k[2] as f64]);
            }
            let weight = dist.powf(-3.5);
            for (acc, &k) in sum.iter_mut().zip(e.k.iter()) {
                *acc += weight * k as f64;
            }
            total += weight;
        }
        if total > 0.0 && total.is_finite() {
            Some([sum[0] / total, sum[1] / total, sum[2] / total])
        } else {
            None
        }
    }
}

/// `rd = ru Q(ru)` with radii in Hugin units, rewritten for radii in photo half-diagonals, of
/// which the Hugin unit is `s`: `Q(ru / s)`, so the coefficient of `x^i` is divided by `s^i`.
fn hugin_to_photo(q: [f64; 5], s: f64) -> [f32; 5] {
    let mut out = [0.0f32; 5];
    let mut power = 1.0f64;
    for (o, qi) in out.iter_mut().zip(q) {
        *o = (qi / power) as f32;
        power *= s;
    }
    out
}

/// Cubic Hermite segment from `y2` (t = 0) to `y3` (t = 1). The tangents are half the difference
/// of the neighbours on either side, or the chord where a neighbour is missing.
fn hermite(y1: Option<f64>, y2: f64, y3: f64, y4: Option<f64>, t: f64) -> f64 {
    let m2 = y1.map_or(y3 - y2, |y1| 0.5 * (y3 - y1));
    let m3 = y4.map_or(y3 - y2, |y4| 0.5 * (y4 - y2));
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y2
        + (t3 - 2.0 * t2 + t) * m2
        + (3.0 * t2 - 2.0 * t3) * y3
        + (t3 - t2) * m3
}

/// Coefficients at `focal` from a table sorted by focal length. Terms flagged in `times_focal`
/// are interpolated as `term * focal` (they fall off as 1/f). Clamps outside the table.
fn interpolate_by_focal<const N: usize>(
    table: &[FocalEntry<N>],
    focal: f64,
    times_focal: [bool; N],
) -> Option<[f64; N]> {
    let plain = |e: &FocalEntry<N>| e.terms.map(|t| t as f64);
    let (first, last) = (table.first()?, table.last()?);
    if focal <= first.focal as f64 {
        return Some(plain(first));
    }
    if focal >= last.focal as f64 {
        return Some(plain(last));
    }
    // The first entry above `focal`; the checks above make sure it exists and is not the first.
    let hi = table.iter().position(|e| e.focal as f64 > focal)?;
    let lo = hi - 1;
    let (f_lo, f_hi) = (table[lo].focal as f64, table[hi].focal as f64);
    if focal == f_lo {
        return Some(plain(&table[lo]));
    }
    let t = (focal - f_lo) / (f_hi - f_lo);
    let mut out = [0.0f64; N];
    for (i, o) in out.iter_mut().enumerate() {
        let value = |e: &FocalEntry<N>| {
            let scale = if times_focal[i] { e.focal as f64 } else { 1.0 };
            e.terms[i] as f64 * scale
        };
        let before = lo.checked_sub(1).map(|j| value(&table[j]));
        let after = table.get(hi + 1).map(value);
        let y = hermite(before, value(&table[lo]), value(&table[hi]), after, t);
        *o = if times_focal[i] { y / focal } else { y };
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// A minimal XML reader
// ---------------------------------------------------------------------------------------------

enum XmlEvent<'a> {
    Start {
        name: &'a str,
        attrs: Vec<(&'a str, String)>,
        empty: bool,
    },
    End(&'a str),
    Text(String),
}

/// Just enough XML for the Lensfun files: elements, attributes, text, comments, processing
/// instructions, a DOCTYPE line, CDATA and the predefined and numeric entities.
struct XmlReader<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlReader<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: if src.starts_with('\u{feff}') { 3 } else { 0 },
        }
    }

    fn error(&self, what: &str) -> String {
        let line = self.src[..self.pos.min(self.src.len())]
            .matches('\n')
            .count()
            + 1;
        format!("XML error at line {line}: {what}")
    }

    /// Skips past the next occurrence of `end`, returning the text before it.
    fn take_until(&mut self, end: &str, what: &str) -> Result<&'a str, String> {
        match self.src[self.pos..].find(end) {
            Some(i) => {
                let text = &self.src[self.pos..self.pos + i];
                self.pos += i + end.len();
                Ok(text)
            }
            None => Err(self.error(&format!("unterminated {what}"))),
        }
    }

    fn skip_whitespace(&mut self) {
        let rest = &self.src[self.pos..];
        self.pos += rest.len() - rest.trim_start().len();
    }

    fn take_name(&mut self) -> Result<&'a str, String> {
        let rest = &self.src[self.pos..];
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | '/' | '=' | '<' | '"' | '\''))
            .unwrap_or(rest.len());
        if len == 0 {
            return Err(self.error("expected a name"));
        }
        self.pos += len;
        Ok(&rest[..len])
    }

    fn next(&mut self) -> Result<Option<XmlEvent<'a>>, String> {
        loop {
            let rest = &self.src[self.pos..];
            if rest.is_empty() {
                return Ok(None);
            }
            if !rest.starts_with('<') {
                let len = rest.find('<').unwrap_or(rest.len());
                self.pos += len;
                return Ok(Some(XmlEvent::Text(decode_entities(&rest[..len]))));
            }
            if rest.starts_with("<!--") {
                self.pos += 4;
                self.take_until("-->", "comment")?;
            } else if rest.starts_with("<![CDATA[") {
                self.pos += 9;
                let text = self.take_until("]]>", "CDATA section")?;
                return Ok(Some(XmlEvent::Text(text.to_string())));
            } else if rest.starts_with("<?") {
                self.pos += 2;
                self.take_until("?>", "processing instruction")?;
            } else if rest.starts_with("<!") {
                self.pos += 2;
                let declaration = self.take_until(">", "declaration")?;
                if declaration.contains('[') && !declaration.contains(']') {
                    self.take_until("]", "DOCTYPE subset")?;
                    self.take_until(">", "DOCTYPE")?;
                }
            } else if rest.starts_with("</") {
                self.pos += 2;
                let name = self.take_name()?;
                self.skip_whitespace();
                if !self.src[self.pos..].starts_with('>') {
                    return Err(self.error("malformed end tag"));
                }
                self.pos += 1;
                return Ok(Some(XmlEvent::End(name)));
            } else {
                self.pos += 1;
                let name = self.take_name()?;
                let mut attrs = Vec::new();
                loop {
                    self.skip_whitespace();
                    let rest = &self.src[self.pos..];
                    if rest.starts_with("/>") {
                        self.pos += 2;
                        return Ok(Some(XmlEvent::Start {
                            name,
                            attrs,
                            empty: true,
                        }));
                    }
                    if rest.starts_with('>') {
                        self.pos += 1;
                        return Ok(Some(XmlEvent::Start {
                            name,
                            attrs,
                            empty: false,
                        }));
                    }
                    if rest.is_empty() {
                        return Err(self.error("unterminated tag"));
                    }
                    let key = self.take_name()?;
                    self.skip_whitespace();
                    if !self.src[self.pos..].starts_with('=') {
                        return Err(self.error("attribute without a value"));
                    }
                    self.pos += 1;
                    self.skip_whitespace();
                    let quote = match self.src[self.pos..].chars().next() {
                        Some(q @ ('"' | '\'')) => q,
                        _ => return Err(self.error("attribute value is not quoted")),
                    };
                    self.pos += 1;
                    let mut buf = [0u8; 4];
                    let value = self.take_until(quote.encode_utf8(&mut buf), "attribute value")?;
                    attrs.push((key, decode_entities(value)));
                }
            }
        }
    }
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest[1..]
            .find(';')
            .filter(|&end| end <= 10)
            .and_then(|end| {
                let name = &rest[1..1 + end];
                let c = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => {
                        let code = name.strip_prefix('#')?;
                        let value = match code.strip_prefix(['x', 'X']) {
                            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                            None => code.parse::<u32>().ok()?,
                        };
                        char::from_u32(value)
                    }
                };
                c.map(|c| (c, end + 2))
            });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A number the way the database writes it; tolerant of trailing text, like C's `atof`.
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if let Ok(v) = text.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    let mut end = 0;
    for (i, c) in text.char_indices() {
        if c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    text[..end].parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `4:3`, `3:2` or a decimal; always returned as longer over shorter side.
fn parse_aspect_ratio(text: &str) -> Option<f32> {
    let ratio = match text.split_once(':') {
        Some((a, b)) => parse_number(a)? / parse_number(b)?,
        None => parse_number(text)?,
    };
    if !(ratio.is_finite() && ratio > 0.0) {
        return None;
    }
    Some(if ratio < 1.0 { 1.0 / ratio } else { ratio } as f32)
}

// ---------------------------------------------------------------------------------------------
// Database: loading
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct CameraDraft {
    maker: String,
    model: String,
    variant: String,
    mount: String,
    crop_factor: f32,
}

#[derive(Default)]
struct LensDraft {
    maker: String,
    model: String,
    mounts: Vec<String>,
    crop_factor: f32,
    aspect_ratio: Option<f32>,
    projection: String,
    focal_element: Option<(f32, f32)>,
    distortion: Vec<(DistortionModel, FocalEntry<3>)>,
    tca: Vec<(TcaModel, FocalEntry<6>)>,
    vignetting: Vec<VignettingEntry>,
}

fn attr<'v>(attrs: &'v [(&str, String)], name: &str) -> Option<&'v str> {
    attrs
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.as_str())
}

fn attr_number(attrs: &[(&str, String)], name: &str) -> Option<f32> {
    attr(attrs, name).and_then(parse_number).map(|v| v as f32)
}

impl LensDraft {
    fn add_distortion(&mut self, attrs: &[(&str, String)]) {
        let Some(focal) = attr_number(attrs, "focal").filter(|f| *f > 0.0) else {
            return;
        };
        let get = |name: &str| attr_number(attrs, name).unwrap_or(0.0);
        let (model, terms) = match attr(attrs, "model") {
            Some("ptlens") => (DistortionModel::PtLens, [get("a"), get("b"), get("c")]),
            Some("poly3") => (DistortionModel::Poly3, [get("k1"), 0.0, 0.0]),
            Some("poly5") => (DistortionModel::Poly5, [get("k1"), get("k2"), 0.0]),
            // "none", "acm" and anything newer: not representable, skipped.
            _ => return,
        };
        self.distortion.push((model, FocalEntry { focal, terms }));
    }

    fn add_tca(&mut self, attrs: &[(&str, String)]) {
        let Some(focal) = attr_number(attrs, "focal").filter(|f| *f > 0.0) else {
            return;
        };
        let get = |name: &str, default: f32| attr_number(attrs, name).unwrap_or(default);
        let (model, terms) = match attr(attrs, "model") {
            Some("linear") => (
                TcaModel::Linear,
                [get("kr", 1.0), get("kb", 1.0), 0.0, 0.0, 0.0, 0.0],
            ),
            Some("poly3") => (
                TcaModel::Poly3,
                [
                    get("vr", 1.0),
                    get("vb", 1.0),
                    get("cr", 0.0),
                    get("cb", 0.0),
                    get("br", 0.0),
                    get("bb", 0.0),
                ],
            ),
            _ => return,
        };
        self.tca.push((model, FocalEntry { focal, terms }));
    }

    fn add_vignetting(&mut self, attrs: &[(&str, String)]) {
        if attr(attrs, "model") != Some("pa") {
            return;
        }
        let positive = |name: &str| attr_number(attrs, name).filter(|v| *v > 0.0);
        let (Some(focal), Some(aperture), Some(distance)) = (
            positive("focal"),
            positive("aperture"),
            positive("distance"),
        ) else {
            return;
        };
        let get = |name: &str| attr_number(attrs, name).unwrap_or(0.0);
        self.vignetting.push(VignettingEntry {
            focal,
            aperture,
            distance,
            k: [get("k1"), get("k2"), get("k3")],
        });
    }

    fn finish(self) -> Option<Lens> {
        if self.model.is_empty() || !is_positive(self.crop_factor) {
            return None;
        }
        let name = NameKey::parse(&self.model);

        // The model of the first entry decides; entries of another model are dropped.
        let distortion_model = self
            .distortion
            .first()
            .map_or(DistortionModel::None, |e| e.0);
        let distortion = sorted_by_focal(
            self.distortion
                .into_iter()
                .filter(|e| e.0 == distortion_model)
                .map(|e| e.1),
        );
        let tca_model = self.tca.first().map_or(TcaModel::None, |e| e.0);
        let tca = sorted_by_focal(
            self.tca
                .into_iter()
                .filter(|e| e.0 == tca_model)
                .map(|e| e.1),
        );

        // Focal range of the lens: the <focal> element or the name, widened by the calibrations.
        let mut range = self.focal_element.or(name.focal);
        let calibrated = distortion
            .iter()
            .map(|e| e.focal)
            .chain(tca.iter().map(|e| e.focal))
            .chain(self.vignetting.iter().map(|e| e.focal));
        for f in calibrated {
            range = Some(range.map_or((f, f), |(lo, hi)| (lo.min(f), hi.max(f))));
        }

        Some(Lens {
            maker_words: name_words(&self.maker),
            maker: self.maker,
            model: self.model,
            mounts: self.mounts,
            crop_factor: self.crop_factor,
            aspect_ratio: self.aspect_ratio.unwrap_or(1.5),
            id: 0,
            projection: if self.projection.is_empty() {
                "rectilinear".to_string()
            } else {
                self.projection
            },
            focal_range: range.unwrap_or((0.0, 0.0)),
            distortion_model,
            distortion,
            tca_model,
            tca,
            vignetting: self.vignetting,
            name,
        })
    }
}

/// Sorted by focal length; of several entries at one focal length the first is kept.
fn sorted_by_focal<const N: usize>(
    entries: impl Iterator<Item = FocalEntry<N>>,
) -> Vec<FocalEntry<N>> {
    let mut out: Vec<FocalEntry<N>> = entries.collect();
    out.sort_by(|a, b| a.focal.total_cmp(&b.focal));
    out.dedup_by(|later, earlier| later.focal == earlier.focal);
    out
}

/// Words of maker names that do not tell one maker from another.
const GENERIC_MAKER_WORDS: [&str; 16] = [
    "camera",
    "corporation",
    "corp",
    "ltd",
    "inc",
    "imaging",
    "company",
    "optical",
    "digital",
    "solutions",
    "generic",
    "sun",
    "slr",
    "magic",
    "carl",
    "konica",
];

fn fnv1a(bytes: impl Iterator<Item = u8>) -> u32 {
    bytes.fold(0x811c_9dc5u32, |hash, b| {
        (hash ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

/// What a lens id is the hash of: maker, model and the crop factor in thousandths.
fn lens_hash_key(maker: &str, model: &str, crop_factor: f32) -> String {
    format!(
        "{maker}\0{model}\0{}",
        (crop_factor as f64 * 1000.0).round() as i64
    )
}

impl Database {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every `*.xml` in `dir`, in the order of their file names. Fails on the first file that
    /// cannot be read or parsed, naming it.
    pub fn load_dir(dir: &Path) -> Result<Self, String> {
        let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut files = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
            let is_xml = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"));
            if is_xml && path.is_file() {
                files.push(path);
            }
        }
        if files.is_empty() {
            return Err(format!("{}: no XML files", dir.display()));
        }
        files.sort();
        let mut db = Self::new();
        for path in files {
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let text = String::from_utf8_lossy(&bytes);
            db.add_xml(&text)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(db)
    }

    /// Adds the cameras, lenses and mounts of one database file. Nothing is added when the text
    /// is rejected. A lens (maker, model, crop factor) or camera (maker, model, variant) that
    /// exists already is replaced, so later definitions override earlier ones.
    pub fn add_xml(&mut self, xml: &str) -> Result<(), String> {
        let mut reader = XmlReader::new(xml);
        let mut stack: Vec<&str> = Vec::new();
        let mut text = String::new();
        let mut has_lang = false;
        let mut seen_root = false;

        let mut camera: Option<CameraDraft> = None;
        let mut lens: Option<LensDraft> = None;
        let mut mount: Option<(String, Vec<String>)> = None;
        let mut cameras: Vec<CameraDraft> = Vec::new();
        let mut lenses: Vec<Lens> = Vec::new();
        let mut mounts: Vec<(String, Vec<String>)> = Vec::new();

        while let Some(event) = reader.next()? {
            match event {
                XmlEvent::Start { name, attrs, empty } => {
                    let parent = stack.last().copied();
                    match (parent, name) {
                        (None, "lensdatabase") if !seen_root => {
                            seen_root = true;
                            let version = attr(&attrs, "version")
                                .and_then(parse_number)
                                .unwrap_or(0.0);
                            if version > MAX_DB_VERSION as f64 {
                                return Err(format!(
                                    "database version {version} is newer than the supported version {MAX_DB_VERSION}"
                                ));
                            }
                        }
                        (None, other) => {
                            return Err(reader.error(&format!("unexpected root element <{other}>")));
                        }
                        (Some("lensdatabase"), "camera") => camera = Some(CameraDraft::default()),
                        (Some("lensdatabase"), "lens") => lens = Some(LensDraft::default()),
                        (Some("lensdatabase"), "mount") => {
                            mount = Some((String::new(), Vec::new()))
                        }
                        (Some("lens"), "focal") => {
                            if let Some(lens) = lens.as_mut() {
                                let value = attr_number(&attrs, "value");
                                let lo = attr_number(&attrs, "min").or(value);
                                let hi = attr_number(&attrs, "max").or(value);
                                if let (Some(lo), Some(hi)) = (lo.or(hi), hi.or(lo))
                                    && lo > 0.0
                                    && hi >= lo
                                {
                                    lens.focal_element = Some((lo, hi));
                                }
                            }
                        }
                        (Some("calibration"), "distortion") => {
                            if let Some(lens) = lens.as_mut() {
                                lens.add_distortion(&attrs);
                            }
                        }
                        (Some("calibration"), "tca") => {
                            if let Some(lens) = lens.as_mut() {
                                lens.add_tca(&attrs);
                            }
                        }
                        (Some("calibration"), "vignetting") => {
                            if let Some(lens) = lens.as_mut() {
                                lens.add_vignetting(&attrs);
                            }
                        }
                        _ => {}
                    }
                    text.clear();
                    has_lang = attr(&attrs, "lang").is_some();
                    if !empty {
                        stack.push(name);
                    }
                }
                XmlEvent::Text(t) => text.push_str(&t),
                XmlEvent::End(name) => {
                    if stack.pop() != Some(name) {
                        return Err(reader.error(&format!("unexpected </{name}>")));
                    }
                    let parent = stack.last().copied();
                    let value = text.trim();
                    match (parent, name) {
                        (Some("lensdatabase"), "camera") => cameras.extend(camera.take()),
                        (Some("lensdatabase"), "lens") => {
                            lenses.extend(lens.take().and_then(LensDraft::finish))
                        }
                        (Some("lensdatabase"), "mount") => mounts.extend(mount.take()),
                        (Some("mount"), "name") if !has_lang => {
                            if let Some(mount) = mount.as_mut() {
                                mount.0 = value.to_string();
                            }
                        }
                        (Some("mount"), "compat") => {
                            if let Some(mount) = mount.as_mut() {
                                mount.1.push(value.to_string());
                            }
                        }
                        (Some("camera"), field) => {
                            if let Some(camera) = camera.as_mut() {
                                match field {
                                    "maker" if !has_lang => camera.maker = value.to_string(),
                                    "model" if !has_lang => camera.model = value.to_string(),
                                    "variant" if !has_lang => camera.variant = value.to_string(),
                                    "mount" => camera.mount = value.to_string(),
                                    "cropfactor" => {
                                        camera.crop_factor =
                                            parse_number(value).unwrap_or(0.0) as f32
                                    }
                                    _ => {}
                                }
                            }
                        }
                        (Some("lens"), field) => {
                            if let Some(lens) = lens.as_mut() {
                                match field {
                                    "maker" if !has_lang => lens.maker = value.to_string(),
                                    "model" if !has_lang => lens.model = value.to_string(),
                                    "mount" if !value.is_empty() => {
                                        lens.mounts.push(value.to_string())
                                    }
                                    "cropfactor" => {
                                        lens.crop_factor = parse_number(value).unwrap_or(0.0) as f32
                                    }
                                    "aspect-ratio" => lens.aspect_ratio = parse_aspect_ratio(value),
                                    "type" => lens.projection = value.to_ascii_lowercase(),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                    text.clear();
                    has_lang = false;
                }
            }
        }
        if !seen_root {
            return Err("not a Lensfun database: no <lensdatabase> element".to_string());
        }
        if let Some(open) = stack.last() {
            return Err(format!("XML error: <{open}> is never closed"));
        }

        for (name, compat) in mounts {
            if name.is_empty() {
                continue;
            }
            let list = self.mounts.entry(name.to_lowercase()).or_default();
            for other in compat {
                let other = other.to_lowercase();
                if !list.contains(&other) {
                    list.push(other);
                }
            }
        }
        for draft in cameras {
            self.add_camera(draft);
        }
        for lens in lenses {
            self.add_lens(lens);
        }
        Ok(())
    }

    fn add_camera(&mut self, draft: CameraDraft) {
        // Lensfun's check: a camera needs maker, model, mount and a crop factor.
        if draft.maker.is_empty()
            || draft.model.is_empty()
            || draft.mount.is_empty()
            || !is_positive(draft.crop_factor)
        {
            return;
        }
        let key = CameraKey::new(&draft.maker, &draft.model, &draft.variant);
        let camera = Camera {
            maker: draft.maker,
            model: draft.model,
            mount: draft.mount,
            crop_factor: draft.crop_factor,
        };
        let existing = (0..self.cameras.len()).find(|&i| {
            self.cameras[i].maker == camera.maker
                && self.cameras[i].model == camera.model
                && self.camera_keys[i].variant == key.variant
        });
        match existing {
            Some(i) => {
                self.cameras[i] = camera;
                self.camera_keys[i] = key;
            }
            None => {
                self.cameras.push(camera);
                self.camera_keys.push(key);
            }
        }
    }

    fn add_lens(&mut self, mut lens: Lens) {
        let key = lens_hash_key(&lens.maker, &lens.model, lens.crop_factor);
        let mut id = fnv1a(key.bytes());
        // The same lens again (same key): the later definition replaces the earlier one.
        if let Some(&i) = self.lens_by_id.get(&id)
            && lens_hash_key(
                &self.lenses[i].maker,
                &self.lenses[i].model,
                self.lenses[i].crop_factor,
            ) == key
        {
            lens.id = id;
            self.lenses[i] = lens;
            return;
        }
        // A different lens with the same hash, or a zero hash: rehash with a counter.
        let mut attempt = 0u32;
        while id == 0 || self.lens_by_id.contains_key(&id) {
            attempt += 1;
            id = fnv1a(key.bytes().chain([0]).chain(attempt.to_string().bytes()));
            let same = self.lens_by_id.get(&id).is_some_and(|&i| {
                lens_hash_key(
                    &self.lenses[i].maker,
                    &self.lenses[i].model,
                    self.lenses[i].crop_factor,
                ) == key
            });
            if same {
                let i = self.lens_by_id[&id];
                lens.id = id;
                self.lenses[i] = lens;
                return;
            }
        }
        lens.id = id;
        self.lens_by_id.insert(id, self.lenses.len());
        for word in &lens.maker_words {
            let distinctive = word.chars().count() >= 3
                && word.chars().all(char::is_alphabetic)
                && !GENERIC_MAKER_WORDS.contains(&word.as_str());
            if distinctive && !self.maker_vocabulary.contains(word) {
                self.maker_vocabulary.insert(word.clone());
            }
        }
        self.lenses.push(lens);
    }

    pub fn cameras(&self) -> &[Camera] {
        &self.cameras
    }

    pub fn lenses(&self) -> &[Lens] {
        &self.lenses
    }

    pub fn lens_by_id(&self, id: u32) -> Option<&Lens> {
        self.lens_by_id.get(&id).map(|&i| &self.lenses[i])
    }
}

// ---------------------------------------------------------------------------------------------
// Names: folding and tokens
// ---------------------------------------------------------------------------------------------

/// Lower-cases and strips the diacritics that occur in maker and model names.
fn fold_into(c: char, out: &mut String) {
    for c in c.to_lowercase() {
        match c {
            'à'..='å' => out.push('a'),
            'æ' => out.push_str("ae"),
            'ç' => out.push('c'),
            'è'..='ë' => out.push('e'),
            'ì'..='ï' => out.push('i'),
            'ñ' => out.push('n'),
            'ò'..='ö' | 'ø' => out.push('o'),
            'ù'..='ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ß' => out.push_str("ss"),
            'µ' | 'μ' => out.push('u'),
            _ => out.push(c),
        }
    }
}

fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        fold_into(c, &mut out);
    }
    out
}

/// Runs of letters and digits, folded: "ILCE-7M4" -> ["ilce", "7m4"].
fn alnum_tokens(text: &str) -> Vec<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_version_numeral(word: &str) -> bool {
    matches!(word, "ii" | "iii" | "iv" | "vi" | "vii")
}

// ---------------------------------------------------------------------------------------------
// Cameras
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct CameraKey {
    maker_tokens: Vec<String>,
    model_tokens: Vec<String>,
    /// The model without the maker words it starts with ("Nikon D800" by Nikon -> ["d800"]).
    bare_tokens: Vec<String>,
    /// Compact (letters and digits only) spellings that identify the camera:
    /// model, maker + model, bare model.
    forms: [String; 3],
    variant: String,
}

impl CameraKey {
    fn new(maker: &str, model: &str, variant: &str) -> Self {
        let maker_tokens = alnum_tokens(maker);
        let model_tokens = alnum_tokens(model);
        let lead = model_tokens
            .iter()
            .take_while(|t| maker_tokens.contains(t))
            .count();
        let bare_tokens = if lead < model_tokens.len() {
            model_tokens[lead..].to_vec()
        } else {
            model_tokens.clone()
        };
        let forms = [
            model_tokens.concat(),
            [maker_tokens.concat(), model_tokens.concat()].concat(),
            bare_tokens.concat(),
        ];
        Self {
            maker_tokens,
            model_tokens,
            bare_tokens,
            forms,
            variant: variant.to_string(),
        }
    }
}

/// A token that tells camera models apart: anything with a digit, and version numerals.
fn is_discriminator(token: &str) -> bool {
    token.chars().any(|c| c.is_ascii_digit()) || is_version_numeral(token)
}

impl Database {
    /// The camera EXIF names. `make_and_model` may be the make and the model run together
    /// ("NIKON CORPORATION NIKON D800", "SONY ILCE-7M4", "Canon Canon EOS 5D Mark III") or the model alone.
    pub fn find_camera(&self, make_and_model: &str) -> Option<&Camera> {
        let query = alnum_tokens(make_and_model);
        if query.is_empty() {
            return None;
        }
        // Of equally good cameras, one without a <variant> first, then database order.
        let pick = |candidates: &mut dyn Iterator<Item = usize>| -> Option<usize> {
            candidates.min_by_key(|&i| (!self.camera_keys[i].variant.is_empty(), i))
        };

        // 1. The name, or its tail after some leading words, is one of the camera's spellings.
        //    The leading words must belong to the camera's maker or model; failing that, the
        //    longest such tail is accepted if it is specific (has a digit, four characters).
        let mut loose: Option<usize> = None;
        for start in 0..query.len() {
            let tail = query[start..].concat();
            let lead = &query[..start];
            let matching =
                || (0..self.cameras.len()).filter(|&i| self.camera_keys[i].forms.contains(&tail));
            let strict = pick(&mut matching().filter(|&i| {
                let key = &self.camera_keys[i];
                lead.iter()
                    .all(|t| key.maker_tokens.contains(t) || key.model_tokens.contains(t))
            }));
            if strict.is_some() {
                return strict.map(|i| &self.cameras[i]);
            }
            if loose.is_none() && tail.len() >= 4 && tail.chars().any(|c| c.is_ascii_digit()) {
                loose = pick(&mut matching());
            }
        }
        if loose.is_some() {
            return loose.map(|i| &self.cameras[i]);
        }

        // 2. Token overlap: extra words on one side only, the same discriminating tokens.
        let mut best: Option<(f32, usize)> = None;
        for (i, key) in self.camera_keys.iter().enumerate() {
            let wanted: HashSet<&str> = query
                .iter()
                .map(String::as_str)
                .filter(|t| !key.maker_tokens.iter().any(|m| m == t))
                .collect();
            let model: HashSet<&str> = key.bare_tokens.iter().map(String::as_str).collect();
            let common = wanted.intersection(&model).count();
            let (extra_query, extra_model) = (wanted.len() - common, model.len() - common);
            if common == 0 || (extra_query > 0 && extra_model > 0) {
                continue;
            }
            let discriminators = |set: &HashSet<&str>| {
                let mut d: Vec<String> = set
                    .iter()
                    .filter(|t| is_discriminator(t))
                    .map(|t| t.to_string())
                    .collect();
                d.sort();
                d
            };
            let (dq, dm) = (discriminators(&wanted), discriminators(&model));
            if dq != dm || dq.is_empty() {
                continue;
            }
            let score = 2.0 * common as f32 / (2 * common + extra_query + extra_model) as f32;
            let better = best.is_none_or(|(s, j)| {
                score > s || (score == s && self.camera_keys[j].variant.len() > key.variant.len())
            });
            if score >= 0.75 && better {
                best = Some((score, i));
            }
        }
        best.map(|(_, i)| &self.cameras[i])
    }
}

// ---------------------------------------------------------------------------------------------
// Lens names
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Word(String),
    Dash,
    Slash,
    Colon,
    Bar,
    Open,
    Close,
    Gap,
}

/// Splits a lens name into numbers, words (runs of letters) and the punctuation that matters.
fn lex_name(text: &str) -> Vec<Token> {
    let folded: Vec<char> = fold(text).chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < folded.len() {
        let c = folded[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < folded.len() && folded[i].is_ascii_digit() {
                i += 1;
            }
            // A decimal part: "2.8", and "2,8" as some makers write it.
            let is_decimal_sign = |c: char| c == '.' || c == ',';
            if i + 1 < folded.len() && is_decimal_sign(folded[i]) && folded[i + 1].is_ascii_digit()
            {
                let mut end = i + 1;
                while end < folded.len() && folded[end].is_ascii_digit() {
                    end += 1;
                }
                // "1,234" style thousands or "C70Z,C7000Z" lists are not decimals.
                if folded[i] == '.' || end - (i + 1) <= 2 {
                    i = end;
                }
            }
            let text: String = folded[start..i]
                .iter()
                .map(|&c| if c == ',' { '.' } else { c })
                .collect();
            tokens.push(Token::Number(text.parse().unwrap_or(0.0)));
        } else if c.is_alphabetic() {
            let start = i;
            while i < folded.len() && folded[i].is_alphabetic() {
                i += 1;
            }
            let word: String = folded[start..i].iter().collect();
            // "24-70mmF2.8": the unit and the aperture mark run together.
            let after_number = matches!(tokens.last(), Some(Token::Number(_)));
            match word.strip_prefix("mm") {
                Some(rest) if after_number && !rest.is_empty() => {
                    tokens.push(Token::Word("mm".to_string()));
                    tokens.push(Token::Word(rest.to_string()));
                }
                _ => tokens.push(Token::Word(word)),
            }
        } else {
            i += 1;
            tokens.push(match c {
                '-' | '\u{2013}' => Token::Dash,
                '/' => Token::Slash,
                ':' => Token::Colon,
                '|' => Token::Bar,
                '[' => Token::Open,
                ']' => Token::Close,
                _ => Token::Gap,
            });
        }
    }
    // Sigma's line letters: "| A", "[A]" are "Art", C "Contemporary", S "Sports".
    for i in 0..tokens.len() {
        let Token::Word(word) = &tokens[i] else {
            continue;
        };
        let line = match word.as_str() {
            "a" => "art",
            "c" => "contemporary",
            "s" => "sports",
            _ => continue,
        };
        let before = tokens[..i].iter().rev().find(|t| **t != Token::Gap);
        let bracketed =
            i > 0 && tokens[i - 1] == Token::Open && tokens.get(i + 1) == Some(&Token::Close);
        if bracketed || before == Some(&Token::Bar) {
            tokens[i] = Token::Word(line.to_string());
        }
    }
    tokens
}

/// The words of a maker name, for removing them from model names.
fn name_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = lex_name(text)
        .into_iter()
        .filter_map(|t| match t {
            Token::Word(w) => Some(w),
            Token::Number(n) => Some(number_word(n)),
            _ => None,
        })
        .collect();
    words.sort();
    words.dedup();
    words
}

fn number_word(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Words that say a converter sits between or in front of the lens.
const CONVERTER_WORDS: [&str; 7] = [
    "extender",
    "converter",
    "teleconverter",
    "adapter",
    "adaptor",
    "reducer",
    "booster",
];

/// A lens name taken apart.
#[derive(Clone, Debug, Default, PartialEq)]
struct NameKey {
    /// Shortest and longest focal length in mm.
    focal: Option<(f32, f32)>,
    /// Widest aperture at the short and at the long end (equal for a single number).
    aperture: Option<(f32, f32)>,
    /// A letter written directly after the aperture: the G of "f/2.8G", the L of "f/4L".
    aperture_suffix: Option<String>,
    /// Everything else, lower case, sorted, without duplicates.
    words: Vec<String>,
    /// The name stands for several versions ("... OSS I/II"): version numerals are not compared.
    any_version: bool,
    /// The lens with a tele or wide converter ("... + 1.4x extender").
    converter: bool,
}

impl NameKey {
    fn parse(name: &str) -> Self {
        let tokens = lex_name(name);
        let mut used = vec![false; tokens.len()];
        let mut key = NameKey::default();

        let number = |i: usize| match tokens.get(i) {
            Some(Token::Number(n)) => Some(*n),
            _ => None,
        };
        // "24-70" or "50" starting at `i`: (low, high, index after it).
        let range_at = |i: usize| -> Option<(f64, f64, usize)> {
            let first = number(i)?;
            match (tokens.get(i + 1), number(i + 2)) {
                (Some(Token::Dash), Some(second)) => {
                    Some((first.min(second), first.max(second), i + 3))
                }
                _ => Some((first, first, i + 1)),
            }
        };
        // The same, ending just before `end`: (low, high, index where it starts).
        let range_before = |end: usize| -> Option<(f64, f64, usize)> {
            let last = number(end.checked_sub(1)?)?;
            if end >= 3
                && tokens[end - 2] == Token::Dash
                && let Some(first) = number(end - 3)
            {
                return Some((first.min(last), first.max(last), end - 3));
            }
            Some((last, last, end - 1))
        };
        let is_focal = |lo: f64, hi: f64| lo >= 1.0 && hi <= 3000.0;
        let is_aperture = |lo: f64, hi: f64| lo >= 0.5 && hi <= 64.0;
        let word_at = |i: usize, w: &str| matches!(tokens.get(i), Some(Token::Word(x)) if x == w);
        let mark = |used: &mut [bool], from: usize, to: usize| {
            used[from..to].iter_mut().for_each(|u| *u = true)
        };

        // 1. A focal length is the number or range in front of "mm".
        let mut focal_start = None;
        for i in 0..tokens.len() {
            if !word_at(i, "mm") {
                continue;
            }
            let end = if i > 0 && tokens[i - 1] == Token::Gap {
                i - 1
            } else {
                i
            };
            if let Some((lo, hi, start)) = range_before(end).filter(|r| is_focal(r.0, r.1)) {
                key.focal = Some((lo as f32, hi as f32));
                mark(&mut used, start, i + 1);
                focal_start = Some(start);
                break;
            }
        }

        // 2. An aperture follows "f", "f/", "1:" or "1/".
        let mut aperture_at = None;
        for i in 0..tokens.len() {
            if used[i] {
                continue;
            }
            let start = if word_at(i, "f") {
                match tokens.get(i + 1) {
                    Some(Token::Slash | Token::Gap) => i + 2,
                    _ => i + 1,
                }
            } else if number(i) == Some(1.0)
                && matches!(tokens.get(i + 1), Some(Token::Colon | Token::Slash))
            {
                i + 2
            } else {
                continue;
            };
            if used.get(start) != Some(&false) {
                continue;
            }
            if let Some((lo, hi, end)) = range_at(start).filter(|r| is_aperture(r.0, r.1)) {
                key.aperture = Some((lo as f32, hi as f32));
                mark(&mut used, i, end);
                aperture_at = Some((i, end));
                break;
            }
        }
        //    Or it stands before the focal length: "2.8/29mm".
        if let (None, Some(start)) = (key.aperture, focal_start)
            && start >= 2
            && tokens[start - 1] == Token::Slash
            && let Some((lo, hi, from)) =
                range_before(start - 1).filter(|r| !used[r.2] && is_aperture(r.0, r.1))
        {
            key.aperture = Some((lo as f32, hi as f32));
            mark(&mut used, from, start);
        }

        // 3. Without "mm" the focal length stands next to the aperture: "24-105/F4", "50 f2",
        //    "1:2.8/24-70" ...
        if let (None, Some((from, end))) = (key.focal, aperture_at) {
            let after = if tokens.get(end) == Some(&Token::Slash) {
                range_at(end + 1)
            } else {
                None
            };
            let before_end = match from.checked_sub(1).map(|i| &tokens[i]) {
                Some(Token::Slash | Token::Gap) => from - 1,
                _ => from,
            };
            if let Some((lo, hi, stop)) = after.filter(|r| is_focal(r.0, r.1) && r.0 >= 4.0) {
                key.focal = Some((lo as f32, hi as f32));
                mark(&mut used, end, stop);
            } else if let Some((lo, hi, start)) =
                range_before(before_end).filter(|r| !used[r.2] && is_focal(r.0, r.1) && r.0 >= 4.0)
            {
                key.focal = Some((lo as f32, hi as f32));
                mark(&mut used, start, from);
            }
        }
        //    ... or the two are written as a fraction, the smaller being the aperture:
        //    "2/25", "2.8-3.5/25-45", "56/1.4".
        if key.focal.is_none() && key.aperture.is_none() {
            for i in 0..tokens.len() {
                if used[i] || (i > 0 && tokens[i - 1] == Token::Dash) {
                    continue;
                }
                let Some((lo1, hi1, slash)) = range_at(i) else {
                    continue;
                };
                if tokens.get(slash) != Some(&Token::Slash) {
                    continue;
                }
                let Some((lo2, hi2, end)) = range_at(slash + 1) else {
                    continue;
                };
                let pair = |a: (f64, f64), f: (f64, f64), least: f64| {
                    (is_aperture(a.0, a.1)
                        && a.1 <= 32.0
                        && is_focal(f.0, f.1)
                        && f.0 >= least
                        && f.0 > a.0)
                        .then_some((a, f))
                };
                // "4/3" (the Micro 4/3 system) is neither.
                if let Some((a, f)) =
                    pair((lo1, hi1), (lo2, hi2), 4.0).or_else(|| pair((lo2, hi2), (lo1, hi1), 6.0))
                {
                    key.aperture = Some((a.0 as f32, a.1 as f32));
                    key.focal = Some((f.0 as f32, f.1 as f32));
                    mark(&mut used, i, end);
                    aperture_at = Some((i, end));
                    break;
                }
            }
        }
        // 4. Still nothing: a bare range such as "150-600" is a focal range.
        if key.focal.is_none() {
            for i in 0..tokens.len() {
                if used[i] || (i > 0 && tokens[i - 1] == Token::Dash) {
                    continue;
                }
                if let Some((lo, hi, end)) =
                    range_at(i).filter(|r| r.0 >= 6.0 && r.1 > r.0 && is_focal(r.0, r.1))
                {
                    key.focal = Some((lo as f32, hi as f32));
                    mark(&mut used, i, end);
                    break;
                }
            }
        }

        // The letter glued to the aperture: "f/2.8G", "f/4L".
        if let Some((_, end)) = aperture_at
            && let (Some(Token::Word(w)), false) =
                (tokens.get(end), used.get(end).copied().unwrap_or(true))
            && w.chars().count() <= 2
        {
            key.aperture_suffix = Some(w.clone());
        }
        // "I/II": one entry for several versions of a lens.
        for i in 0..tokens.len().saturating_sub(2) {
            let numeral = |j: usize| matches!(&tokens[j], Token::Word(w) if w == "i" || is_version_numeral(w));
            if numeral(i)
                && tokens[i + 1] == Token::Slash
                && numeral(i + 2)
                && !used[i]
                && !used[i + 2]
            {
                key.any_version = true;
                mark(&mut used, i, i + 3);
            }
        }
        // A magnification ("1.4x", "0.7x") or the word says there is a converter on the lens.
        key.converter = (1..tokens.len())
            .any(|i| word_at(i, "x") && number(i - 1).is_some_and(|n| n > 0.0 && n <= 4.0));

        for (token, used) in tokens.iter().zip(&used) {
            match token {
                Token::Word(w) if !*used && w != "mm" => key.words.push(w.clone()),
                Token::Number(n) if !*used => key.words.push(number_word(*n)),
                _ => {}
            }
        }
        key.words.sort();
        key.words.dedup();
        key.converter |= key
            .words
            .iter()
            .any(|w| CONVERTER_WORDS.contains(&w.as_str()));
        key
    }

    fn is_empty(&self) -> bool {
        self.focal.is_none() && self.aperture.is_none() && self.words.is_empty()
    }
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance * a.abs().max(b.abs())
}

/// How well a wanted name fits a lens of the database.
#[derive(Clone, Copy, Debug, PartialEq)]
enum NameMatch {
    /// The names contradict each other, or share nothing.
    No,
    /// Only numbers (and at most the maker) were asked for, and they agree; the score says how
    /// little else the lens has in its name.
    Numbers(f32),
    /// The words of one name are contained in the other's; 0..1.
    Partial(f32),
    /// Everything agrees.
    Exact,
}

impl NameMatch {
    fn tier(self) -> u8 {
        match self {
            NameMatch::No => 0,
            NameMatch::Numbers(_) => 1,
            NameMatch::Partial(_) => 2,
            NameMatch::Exact => 3,
        }
    }

    fn score(self) -> f32 {
        match self {
            NameMatch::No => 0.0,
            NameMatch::Numbers(s) | NameMatch::Partial(s) => s,
            NameMatch::Exact => 1.0,
        }
    }
}

/// Weights of the parts of a name in the overlap score.
const FOCAL_WEIGHT: u32 = 3;
const APERTURE_WEIGHT: u32 = 2;
/// A partial match needs at least this overlap (2 x common / (2 x common + unmatched)).
const PARTIAL_THRESHOLD: f32 = 0.7;
/// A lens that does not fit the camera's mount needs a match at least this good.
const OFF_MOUNT_THRESHOLD: f32 = 0.9;

impl Lens {
    /// `makers` are the words that name lens makers anywhere in the database.
    fn match_name(&self, wanted: &NameKey, makers: &HashSet<String>) -> NameMatch {
        let own = &self.name;
        let (mut common, mut unmatched) = (0u32, 0u32);

        // Numbers must not contradict.
        match (wanted.focal, own.focal) {
            (Some(a), Some(b)) => {
                if !(close(a.0, b.0, 0.0075) && close(a.1, b.1, 0.0075)) {
                    return NameMatch::No;
                }
                common += FOCAL_WEIGHT;
            }
            (None, None) => {}
            _ => unmatched += FOCAL_WEIGHT,
        }
        match (wanted.aperture, own.aperture) {
            (Some(a), Some(b)) => {
                // "f/4" against "f/4-5.6" is a different lens; "f/2.8-2.8" equals "f/2.8".
                if !(close(a.0, b.0, 0.02) && close(a.1, b.1, 0.02)) {
                    return NameMatch::No;
                }
                common += APERTURE_WEIGHT;
            }
            (None, None) => {}
            _ => unmatched += APERTURE_WEIGHT,
        }
        if let (Some(a), Some(b)) = (&wanted.aperture_suffix, &own.aperture_suffix)
            && a != b
        {
            return NameMatch::No;
        }
        // A lens with a converter is another lens: other focal lengths, other errors.
        if wanted.converter != own.converter {
            return NameMatch::No;
        }

        // Words, leaving out the maker of this lens on both sides.
        // Where one name covers several versions, version numerals are left out as well.
        let any_version = wanted.any_version || own.any_version;
        let skip =
            |w: &String| self.maker_words.contains(w) || (any_version && is_version_numeral(w));
        let wanted_words: Vec<&String> = wanted.words.iter().filter(|w| !skip(w)).collect();
        let own_words: Vec<&String> = own.words.iter().filter(|w| !skip(w)).collect();
        let versions = |words: &[&String]| -> Vec<String> {
            words
                .iter()
                .filter(|w| is_version_numeral(w))
                .map(|w| w.to_string())
                .collect()
        };
        if versions(&wanted_words) != versions(&own_words) {
            return NameMatch::No;
        }
        // "Tamron ..." is not a lens of another maker, however well the rest fits.
        if wanted_words
            .iter()
            .any(|w| makers.contains(*w) && !own.words.contains(w))
        {
            return NameMatch::No;
        }
        let shared = wanted_words
            .iter()
            .filter(|w| own_words.contains(w))
            .count() as u32;
        let extra_wanted = wanted_words.len() as u32 - shared;
        let extra_own = own_words.len() as u32 - shared;
        let numbers_agree = common;
        common += shared;
        unmatched += extra_wanted + extra_own;
        if common == 0 {
            return NameMatch::No;
        }
        let score = 2.0 * common as f32 / (2 * common + unmatched) as f32;

        // A name without any word ("24.0-70.0 mm f/2.8") identifies no lens by itself, even
        // where a lens of the database is called just that.
        if unmatched == 0 && !wanted.words.is_empty() {
            NameMatch::Exact
        } else if wanted_words.is_empty() {
            // Numbers only: needs at least the focal length, and nothing the lens lacks.
            let lens_has_all = (wanted.focal.is_none() || own.focal.is_some())
                && (wanted.aperture.is_none() || own.aperture.is_some());
            if numbers_agree >= FOCAL_WEIGHT && lens_has_all {
                NameMatch::Numbers(score)
            } else {
                NameMatch::No
            }
        } else if shared >= 1 && (extra_wanted == 0 || extra_own == 0) && score >= PARTIAL_THRESHOLD
        {
            NameMatch::Partial(score)
        } else {
            NameMatch::No
        }
    }

    /// Fixed-lens cameras have a mount of their own, written with a lower-case first letter.
    fn is_fixed(&self) -> bool {
        !self.mounts.is_empty() && self.mounts.iter().all(|m| is_fixed_mount(m))
    }
}

/// A fixed lens with something in front of it, or in a special mode: "X & compatibles, with
/// WC-E63", "... + GW-4", "..., macro at 1 inch lens-to-subject".
fn is_accessory_variant(model: &str) -> bool {
    let model = model.to_lowercase();
    // "with CHDK's DNG" is the bare lens, as seen in raw files written by the CHDK firmware.
    !model.contains("chdk")
        && [" with ", " + ", "converter", "adapter", "macro"]
            .iter()
            .any(|hint| model.contains(hint))
}

fn is_fixed_mount(mount: &str) -> bool {
    mount.chars().next().is_some_and(|c| c.is_lowercase())
}

struct Candidate {
    index: usize,
    quality: NameMatch,
    fits_mount: bool,
    /// Smaller is better: how much larger the calibration's sensor is than the camera's.
    crop_distance: f32,
}

impl Database {
    /// Whether a lens with these mounts can be used on a camera with `camera_mount`, directly or
    /// through the mount's `<compat>` list.
    fn mount_fits(&self, camera_mount: &str, lens_mounts: &[String]) -> bool {
        let camera_mount = camera_mount.to_lowercase();
        let compat = self.mounts.get(&camera_mount);
        lens_mounts.iter().any(|m| {
            let m = m.to_lowercase();
            m == camera_mount || compat.is_some_and(|list| list.contains(&m))
        })
    }

    /// Lenses of a fixed-lens camera, the plain one first: entries marked "(Standard)", then
    /// those that are not the lens with a converter or in macro mode, then the rest.
    fn fixed_lenses(&self, camera: &Camera) -> Vec<usize> {
        let mut found: Vec<usize> = (0..self.lenses.len())
            .filter(|&i| self.lenses[i].mounts.contains(&camera.mount))
            .collect();
        let is_standard = |i: usize| self.lenses[i].model.to_lowercase().contains("standard");
        found.sort_by_key(|&i| {
            (
                !is_standard(i),
                is_accessory_variant(&self.lenses[i].model),
                i,
            )
        });
        found
    }

    fn candidates(&self, camera: Option<&Camera>, wanted: &NameKey) -> Vec<Candidate> {
        let fixed_camera = camera.is_some_and(|c| is_fixed_mount(&c.mount));
        let mut found = Vec::new();
        for (index, lens) in self.lenses.iter().enumerate() {
            let mut fits_mount = true;
            let mut crop_distance = lens.crop_factor;
            if let Some(camera) = camera {
                // Calibrated on a smaller sensor than the camera's: of no use.
                if !lens.covers(camera.crop_factor) {
                    continue;
                }
                crop_distance = camera.crop_factor / lens.crop_factor;
                fits_mount =
                    camera.mount.is_empty() || self.mount_fits(&camera.mount, &lens.mounts);
                // A fixed lens belongs to its camera and to no other.
                if !fits_mount && (fixed_camera || lens.is_fixed()) {
                    continue;
                }
            }
            let quality = lens.match_name(wanted, &self.maker_vocabulary);
            if quality == NameMatch::No {
                continue;
            }
            if !fits_mount && quality != NameMatch::Exact && quality.score() < OFF_MOUNT_THRESHOLD {
                continue;
            }
            found.push(Candidate {
                index,
                quality,
                fits_mount,
                crop_distance,
            });
        }
        found.sort_by(|a, b| {
            (b.quality.tier().cmp(&a.quality.tier()))
                .then(b.fits_mount.cmp(&a.fits_mount))
                .then(b.quality.score().total_cmp(&a.quality.score()))
                .then(a.crop_distance.total_cmp(&b.crop_distance))
                .then(a.index.cmp(&b.index))
        });
        found
    }

    /// Every lens the name could mean, best first: for a picker when [`Database::find_lens`]
    /// finds the name ambiguous (typically a name of numbers only, "24.0-70.0 mm f/2.8").
    pub fn find_lenses(&self, camera: Option<&Camera>, lens_name: &str) -> Vec<&Lens> {
        let wanted = NameKey::parse(lens_name);
        let mut found: Vec<&Lens> = self
            .candidates(camera, &wanted)
            .iter()
            .map(|c| &self.lenses[c.index])
            .collect();
        if let Some(camera) = camera.filter(|c| is_fixed_mount(&c.mount)) {
            for i in self.fixed_lenses(camera) {
                if !found.iter().any(|l| l.id == self.lenses[i].id) {
                    found.push(&self.lenses[i]);
                }
            }
        }
        found
    }

    /// The lens EXIF names, preferring ones that fit the camera's mount (and its crop factor).
    /// Fixed-lens cameras have an empty or useless lens name: find their lens through the camera.
    pub fn find_lens(&self, camera: Option<&Camera>, lens_name: &str) -> Option<&Lens> {
        let wanted = NameKey::parse(lens_name);
        let candidates = if wanted.is_empty() {
            Vec::new()
        } else {
            self.candidates(camera, &wanted)
        };

        if let Some(best) = candidates.first() {
            match best.quality {
                NameMatch::Exact | NameMatch::Partial(_) => return Some(&self.lenses[best.index]),
                NameMatch::Numbers(_) => {
                    // Numbers alone: only when they single out one lens (of those that fit the
                    // mount, if any does). Several calibrations of one lens count as one.
                    let pool: Vec<&Candidate> = candidates
                        .iter()
                        .filter(|c| c.fits_mount == best.fits_mount)
                        .collect();
                    let lens = &self.lenses[best.index];
                    let same_lens = |list: &[&Candidate]| {
                        let first = &self.lenses[list[0].index];
                        list.iter().all(|c| {
                            let other = &self.lenses[c.index];
                            other.maker == first.maker && other.model == first.model
                        })
                    };
                    if same_lens(&pool) && (best.fits_mount || camera.is_none()) {
                        return Some(lens);
                    }
                    // Or one lens whose database name is nothing but these numbers, made for
                    // exactly the camera's mount: such entries exist because the camera reports
                    // the lens that way (Voigtlaender's "35mm f/2" for Nikon Z).
                    if let Some(camera) = camera {
                        let literal: Vec<&Candidate> = pool
                            .iter()
                            .copied()
                            .filter(|c| {
                                let other = &self.lenses[c.index];
                                other.name.words.is_empty()
                                    && other
                                        .mounts
                                        .iter()
                                        .any(|m| m.eq_ignore_ascii_case(&camera.mount))
                            })
                            .collect();
                        if !literal.is_empty() && same_lens(&literal) {
                            return Some(&self.lenses[literal[0].index]);
                        }
                    }
                }
                NameMatch::No => {}
            }
        }

        // A fixed-lens camera: whatever the lens is called, it is the camera's own. An entry
        // for the lens with a converter attached is not assumed.
        let camera = camera.filter(|c| is_fixed_mount(&c.mount))?;
        let first = &self.lenses[*self.fixed_lenses(camera).first()?];
        (!is_accessory_variant(&first.model)).then_some(first)
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    /// Diagonal of the 36 x 24 mm frame, the reference of the crop factor.
    const FULL_FRAME_DIAGONAL: f64 = 43.266_615_305_567_875;

    const DEFAULT_DB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/lensfun");

    /// The real database, from `LENSFUN_DB` or the default checkout.
    fn real_db() -> &'static Database {
        static DB: OnceLock<Database> = OnceLock::new();
        DB.get_or_init(|| {
            let dir = std::env::var("LENSFUN_DB").unwrap_or_else(|_| DEFAULT_DB.to_string());
            Database::load_dir(Path::new(&dir)).expect("the Lensfun database loads")
        })
    }

    fn db_with(lens_body: &str) -> Database {
        let xml = format!(
            r#"<!DOCTYPE lensdatabase SYSTEM "lensfun-database.dtd">
            <lensdatabase version="2">
              <lens>
                <maker>Test</maker>
                <model>Test 20-40mm f/4</model>
                <mount>Test Mount</mount>
                {lens_body}
              </lens>
            </lensdatabase>"#
        );
        let mut db = Database::new();
        db.add_xml(&xml).expect("test XML parses");
        db
    }

    fn shot(focal: f32, crop_factor: f32) -> Shot {
        Shot {
            focal,
            aperture: None,
            distance: None,
            crop_factor,
            aspect: 1.5,
        }
    }

    fn assert_close(a: impl Into<f64>, b: f64, tolerance: f64) {
        let a = a.into();
        assert!(
            (a - b).abs() <= tolerance,
            "{a} is not within {tolerance} of {b}"
        );
    }

    // ----- parsing ---------------------------------------------------------------------------

    #[test]
    fn parses_the_whole_database() {
        let db = real_db();
        assert!(
            db.lenses().len() > 1000,
            "only {} lenses",
            db.lenses().len()
        );
        assert!(
            db.cameras().len() > 900,
            "only {} cameras",
            db.cameras().len()
        );

        let mut ids = HashSet::new();
        for lens in db.lenses() {
            assert_ne!(lens.id(), 0, "{} has a zero id", lens.model);
            assert!(
                ids.insert(lens.id()),
                "{} / {} shares its id",
                lens.maker,
                lens.model
            );
            // No collision had to be resolved: every id is the plain hash of its key.
            let plain = fnv1a(lens_hash_key(&lens.maker, &lens.model, lens.crop_factor).bytes());
            assert_eq!(
                lens.id(),
                plain,
                "{} / {} got a collision id",
                lens.maker,
                lens.model
            );
            assert_eq!(
                db.lens_by_id(lens.id()).map(|l| &l.model),
                Some(&lens.model)
            );
            assert!(lens.crop_factor > 0.0 && lens.aspect_ratio >= 1.0);
            assert!(
                !lens.model.contains("&amp;"),
                "entity left in {}",
                lens.model
            );
        }
        assert!(db.lens_by_id(0).is_none());

        let with = |f: fn(&Lens) -> bool| db.lenses().iter().filter(|l| f(l)).count();
        assert!(with(Lens::has_distortion) > 1000);
        assert!(with(Lens::has_tca) > 700);
        assert!(with(Lens::has_vignetting) > 400);
        assert!(db.lenses().iter().any(|l| l.aspect_ratio == 4.0 / 3.0));
        assert!(db.lenses().iter().any(|l| l.projection() != "rectilinear"));
        assert!(db.lenses().iter().any(|l| l.model.contains('&')));
        assert!(
            db.cameras()
                .iter()
                .all(|c| c.crop_factor > 0.0 && !c.mount.is_empty())
        );
    }

    #[test]
    fn element_counts_match_a_plain_text_count() {
        // Count "<lens>" and "<camera>" in the files, ignoring comments, and compare.
        let dir = std::env::var("LENSFUN_DB").unwrap_or_else(|_| DEFAULT_DB.to_string());
        let (mut lenses, mut cameras) = (0, 0);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "xml") {
                continue;
            }
            let mut text = std::fs::read_to_string(&path).unwrap();
            while let Some(start) = text.find("<!--") {
                let end = text[start..]
                    .find("-->")
                    .map_or(text.len(), |e| start + e + 3);
                text.replace_range(start..end, "");
            }
            lenses += text.matches("<lens>").count();
            cameras += text.matches("<camera>").count();
        }
        let db = real_db();
        assert_eq!(db.lenses().len(), lenses);
        assert_eq!(db.cameras().len(), cameras);
    }

    #[test]
    fn reading_the_xml_details() {
        let xml = r#"<?xml version="1.0"?>
            <!DOCTYPE lensdatabase SYSTEM "lensfun-database.dtd">
            <lensdatabase version="2">
              <mount><name>Alpha</name><compat>Beta</compat></mount>
              <camera>
                <maker>Acme &amp; Sons</maker>
                <maker lang="de">Acme &amp; S&#246;hne</maker>
                <model>X-1</model>
                <model lang="en">X One</model>
                <mount>Alpha</mount>
                <cropfactor>1.534</cropfactor>
              </camera>
              <lens>
                <maker>Acme</maker>
                <model lang="en">fixed lens</model>
                <model>Acme 10-20mm f/4 &lt;A&gt; &amp; compatibles</model>
                <mount>Alpha</mount>
                <mount>Beta</mount>
                <cropfactor>1.5</cropfactor>
                <aspect-ratio>4:3</aspect-ratio>
                <type>Fisheye</type>
                <calibration>
                  <!--distortion model="ptlens" focal="5" a="9" b="9" c="9" /-->
                  <distortion model='poly3' focal="10" k1="-0.01"/>
                  <distortion focal="20" real-focal="20.5" model="poly3" k1="0.002" />
                  <distortion model="acm" focal="15" k1="0.1" k2="0.2" k3="0.3"/>
                  <tca model="acm" focal="10" alpha0="1.0" beta0="1.0"/>
                  <tca model="linear" focal="10" kr="1.0002" kb="0.9998"/>
                  <vignetting model="acm" focal="10" aperture="4" distance="10" alpha1="0.1"/>
                  <vignetting model="pa" focal="10" aperture="4" distance="10" k1="-0.5" k2="0.1" k3="-0.01"/>
                </calibration>
              </lens>
            </lensdatabase>"#;
        let mut db = Database::new();
        db.add_xml(xml).unwrap();

        assert_eq!(
            db.cameras(),
            [Camera {
                maker: "Acme & Sons".into(),
                model: "X-1".into(),
                mount: "Alpha".into(),
                crop_factor: 1.534
            }]
        );
        let lens = &db.lenses()[0];
        assert_eq!(lens.model, "Acme 10-20mm f/4 <A> & compatibles");
        assert_eq!(lens.mounts, ["Alpha", "Beta"]);
        assert_eq!(lens.crop_factor, 1.5);
        assert_eq!(lens.aspect_ratio, 4.0 / 3.0);
        assert_eq!(lens.projection(), "fisheye");
        // The commented-out entry and the acm entries are not there.
        assert_eq!(lens.distortion.len(), 2);
        assert_eq!(lens.distortion_model, DistortionModel::Poly3);
        assert_eq!(lens.distortion_focal_range(), Some((10.0, 20.0)));
        assert_eq!(lens.tca.len(), 1);
        assert_eq!(lens.tca_model, TcaModel::Linear);
        assert_eq!(lens.vignetting.len(), 1);
        assert_eq!(db.mounts["alpha"], ["beta"]);

        // Adding the same file again replaces, it does not duplicate.
        let id = lens.id();
        db.add_xml(xml).unwrap();
        assert_eq!((db.lenses().len(), db.cameras().len()), (1, 1));
        assert_eq!(db.lenses()[0].id(), id);

        // Defaults.
        let plain = db_with("<cropfactor>1</cropfactor>");
        assert_eq!(plain.lenses()[0].aspect_ratio, 1.5);
        assert_eq!(plain.lenses()[0].projection(), "rectilinear");
        assert!(plain.lenses()[0].correction(&shot(30.0, 1.0)).is_empty());
        assert_eq!(parse_aspect_ratio("16:9"), Some(16.0 / 9.0));
        assert_eq!(parse_aspect_ratio("1.3333"), Some(1.3333));
        assert_eq!(parse_aspect_ratio("2:3"), Some(1.5));
        assert_eq!(
            decode_entities("a &amp; b &#x41;&#66; &unknown; &"),
            "a & b AB &unknown; &"
        );
    }

    #[test]
    fn rejects_what_is_not_a_database() {
        let mut db = Database::new();
        assert!(db.add_xml("").is_err());
        assert!(db.add_xml("<html></html>").is_err());
        assert!(
            db.add_xml("<lensdatabase version=\"3\"></lensdatabase>")
                .is_err()
        );
        assert!(
            db.add_xml("<lensdatabase><lens><model>x</model></lensdatabase>")
                .is_err()
        );
        assert!(
            db.add_xml("<lensdatabase><!-- never closed </lensdatabase>")
                .is_err()
        );
        assert!(
            db.add_xml("<lensdatabase version=\"2\"><lens><maker>M</maker>")
                .is_err()
        );
        assert!(db.lenses().is_empty() && db.cameras().is_empty());
        assert!(db.add_xml("<lensdatabase version=\"1\"/>").is_ok());
        assert!(Database::load_dir(Path::new("/nonexistent/lensfun")).is_err());
    }

    // ----- conventions -----------------------------------------------------------------------

    const PTLENS: &str = r#"<cropfactor>1</cropfactor>
        <calibration><distortion model="ptlens" focal="30" a="0.01" b="-0.02" c="0.03"/></calibration>"#;

    #[test]
    fn ptlens_in_photo_units() {
        // 3:2 calibration, same-format photo: half the shorter side is 1/sqrt(1 + 1.5^2) of the
        // half-diagonal, s = 0.554700196.
        let db = db_with(PTLENS);
        let c = db.lenses()[0]
            .correction(&shot(30.0, 1.0))
            .distortion
            .unwrap();
        let s = 0.554_700_196_f64;
        assert_close(c[0], 0.98, 1e-6); // d = 1 - 0.01 + 0.02 - 0.03
        assert_close(c[1], 0.03 / s, 1e-6); // 0.0540833
        assert_close(c[2], -0.02 * 3.25, 1e-6); // 1/s^2 = 3.25
        assert_close(c[3], 0.01 * 5.859_020_4, 1e-6); // 1/s^3 = 3.25^1.5
        assert_eq!(c[4], 0.0);
        assert_close(c[1], 0.054_083_27, 1e-6);
        assert_close(c[3], 0.058_590_2, 1e-6);

        // Hugin's convention: the point at half the shorter side maps to itself.
        assert_close(Correction::poly(&c, s as f32), 1.0, 1e-6);
        // And a point elsewhere, by hand in Hugin units: ru = 0.9015 (r_h = 1.6252), the corner
        // region. rd_h = r_h (a r_h^3 + b r_h^2 + c r_h + d).
        let r_h = 0.9_f64 / s;
        let expected = 0.9 * (0.01 * r_h.powi(3) - 0.02 * r_h.powi(2) + 0.03 * r_h + 0.98);
        assert_close(0.9 * Correction::poly(&c, 0.9), expected, 1e-6);
    }

    #[test]
    fn poly3_and_poly5_in_photo_units() {
        // poly3 on a 4:3 calibration: s = 1/sqrt(1 + (4/3)^2) = 0.6 exactly.
        let db = db_with(
            r#"<cropfactor>2</cropfactor><aspect-ratio>4:3</aspect-ratio>
            <calibration><distortion model="poly3" focal="30" k1="-0.05"/></calibration>"#,
        );
        let c = db.lenses()[0]
            .correction(&shot(30.0, 2.0))
            .distortion
            .unwrap();
        assert_close(c[0], 1.05, 1e-6);
        assert_close(c[2], -0.05 / 0.36, 1e-6);
        assert_eq!([c[1], c[3], c[4]], [0.0; 3]);
        assert_close(Correction::poly(&c, 0.6), 1.0, 1e-6); // half the shorter side stays put
        assert_close(Correction::poly(&c, 1.0), 1.05 - 0.05 / 0.36, 1e-6); // the corner: 0.91111

        // poly5 has no d: the centre is untouched, and at half the shorter side P = 1 + k1 + k2.
        let db = db_with(
            r#"<cropfactor>2</cropfactor><aspect-ratio>4:3</aspect-ratio>
            <calibration><distortion model="poly5" focal="30" k1="0.02" k2="-0.003"/></calibration>"#,
        );
        let c = db.lenses()[0]
            .correction(&shot(30.0, 2.0))
            .distortion
            .unwrap();
        assert_close(c[0], 1.0, 0.0);
        assert_close(c[2], 0.02 / 0.36, 1e-6);
        assert_close(c[4], -0.003 / 0.1296, 1e-6);
        assert_close(Correction::poly(&c, 0.6), 1.017, 1e-6);
    }

    #[test]
    fn a_smaller_sensor_rescales_the_radius() {
        // Calibrated on full frame, used on a crop 1.5 body: the photo's half-diagonal is 1.5
        // times shorter, so the Hugin unit is 1.5 times longer in photo units.
        let db = db_with(PTLENS);
        let lens = &db.lenses()[0];
        let full = lens.correction(&shot(30.0, 1.0)).distortion.unwrap();
        let crop = lens.correction(&shot(30.0, 1.5)).distortion.unwrap();
        for i in 0..5 {
            assert_close(crop[i], full[i] as f64 / 1.5f64.powi(i as i32), 1e-6);
        }
        // The same physical point: radius r on the cropped photo is r / 1.5 on the full frame.
        for r in [0.2f32, 0.5, 1.0] {
            assert_close(
                Correction::poly(&crop, r),
                Correction::poly(&full, r / 1.5) as f64,
                1e-6,
            );
        }
        // By hand: s = 1.5 * 0.5547002 = 0.8320503; half the shorter side of the calibration
        // frame is outside nothing here, it lies at 0.832 of the cropped photo's half-diagonal.
        assert_close(crop[1], 0.03 / 0.832_050_3, 1e-6);
        assert_close(Correction::poly(&crop, 0.832_050_3), 1.0, 1e-6);

        // The photo's aspect ratio plays no role.
        let wide = lens.correction(&Shot {
            aspect: 16.0 / 9.0,
            ..shot(30.0, 1.5)
        });
        assert_eq!(wide.distortion, Some(crop));

        // A larger sensor than the calibration's is not covered (Lensfun's 0.96 rule).
        assert!(lens.covers(0.97) && !lens.covers(0.95));
        assert!(!lens.correction(&shot(30.0, 0.97)).is_empty());
        assert!(lens.correction(&shot(30.0, 0.95)).is_empty());
        assert!(lens.correction(&shot(f32::NAN, 1.0)).is_empty());
        assert!(lens.correction(&shot(0.0, 1.0)).is_empty());
    }

    #[test]
    fn agrees_with_lensfun_masters_focal_length_units() {
        // Lensfun master works in units of the real focal length F and scales the corrected image
        // by d. Rebuild its numbers from its documented formulas and compare with
        // `distortion_unit_centre`: a' = a hs^3 / d^4, b' = b hs^2 / d^3, c' = c hs / d^2 with
        // hs = F / (Hugin unit in mm); rd = ru (a' ru^3 + b' ru^2 + c' ru + 1).
        let (a, b, c) = (0.01f64, -0.02f64, 0.03f64);
        let d = 1.0 - a - b - c;
        let (crop_calib, crop_photo, aspect) = (1.0f64, 1.3f64, 1.5f64);
        let db = db_with(PTLENS);
        let correction = db.lenses()[0].correction(&shot(30.0, crop_photo as f32));
        let unit = correction.distortion_unit_centre().unwrap();
        assert_eq!(unit[0], 1.0);

        let hugin_mm = FULL_FRAME_DIAGONAL / crop_calib / aspect.hypot(1.0) / 2.0;
        let half_diagonal_mm = FULL_FRAME_DIAGONAL / crop_photo / 2.0;
        for real_focal in [17.0f64, 29.4, 300.0] {
            let hs = real_focal / hugin_mm;
            let (a_, b_, c_) = (
                a * hs.powi(3) / d.powi(4),
                b * hs.powi(2) / d.powi(3),
                c * hs / d.powi(2),
            );
            for r in [0.1f64, 0.45, 0.8, 1.0] {
                let ru = r * half_diagonal_mm / real_focal; // focal-length units
                let rd = ru * (a_ * ru.powi(3) + b_ * ru.powi(2) + c_ * ru + 1.0);
                let rd_photo = rd * real_focal / half_diagonal_mm;
                assert_close(r as f32 * Correction::poly(&unit, r as f32), rd_photo, 2e-6);
            }
        }

        // The two scalings describe the same mapping: a point at ru in the Hugin-scaled result
        // is the point at d * ru in the centre-preserving one.
        let hugin = correction.distortion.unwrap();
        let d = hugin[0];
        for ru in [0.2f32, 0.6, 0.95] {
            let rd_hugin = ru * Correction::poly(&hugin, ru);
            let rd_unit = d * ru * Correction::poly(&unit, d * ru);
            assert_close(rd_hugin, rd_unit as f64, 1e-6);
        }
        assert_eq!(correction.distortion_scaled(1.0), correction.distortion);
        assert_eq!(correction.distortion_scaled(0.0), None);
    }

    #[test]
    fn tca_in_photo_units() {
        let db = db_with(
            r#"<cropfactor>1</cropfactor>
            <calibration>
              <tca model="poly3" focal="30" vr="1.0003" vb="0.9996" cr="0.0002" cb="-0.0001" br="-0.0004" bb="0.0005"/>
            </calibration>"#,
        );
        let lens = &db.lenses()[0];
        let [red, blue] = lens.correction(&shot(30.0, 1.0)).tca.unwrap();
        let s = 0.554_700_196_f64;
        assert_close(red[0], 1.0003, 1e-7);
        assert_close(red[1], 0.0002 / s, 1e-8);
        assert_close(red[2], -0.0004 * 3.25, 1e-8);
        assert_close(blue[0], 0.9996, 1e-7);
        assert_close(blue[1], -0.0001 / s, 1e-8);
        assert_close(blue[2], 0.0005 * 3.25, 1e-8);
        assert_eq!([red[3], red[4], blue[3], blue[4]], [0.0; 4]);
        // At half the shorter side the red channel is displaced by v + c + b.
        assert_close(
            Correction::poly(&red, s as f32),
            1.0003 + 0.0002 - 0.0004,
            1e-6,
        );
        // On a crop 2 body the same point of the sensor is at twice the radius.
        let [red2, _] = lens.correction(&shot(30.0, 2.0)).tca.unwrap();
        assert_close(
            Correction::poly(&red2, 1.0),
            Correction::poly(&red, 0.5) as f64,
            1e-7,
        );

        let db = db_with(
            r#"<cropfactor>1</cropfactor>
            <calibration><tca model="linear" focal="30" kr="1.0005" kb="0.9995"/></calibration>"#,
        );
        let tca = db.lenses()[0].correction(&shot(30.0, 1.7)).tca.unwrap();
        assert_eq!(
            tca,
            [[1.0005, 0.0, 0.0, 0.0, 0.0], [0.9995, 0.0, 0.0, 0.0, 0.0]]
        );
    }

    const VIGNETTING: &str = r#"<cropfactor>1</cropfactor>
        <calibration>
          <vignetting model="pa" focal="20" aperture="4" distance="10" k1="-0.8" k2="0.3" k3="-0.1"/>
          <vignetting model="pa" focal="20" aperture="4" distance="1000" k1="-0.8" k2="0.3" k3="-0.1"/>
          <vignetting model="pa" focal="20" aperture="8" distance="10" k1="-0.2" k2="0.1" k3="-0.02"/>
          <vignetting model="pa" focal="20" aperture="8" distance="1000" k1="-0.2" k2="0.1" k3="-0.02"/>
          <vignetting model="pa" focal="40" aperture="4" distance="10" k1="-0.4" k2="0.1" k3="-0.05"/>
          <vignetting model="pa" focal="40" aperture="4" distance="1000" k1="-0.4" k2="0.1" k3="-0.05"/>
          <vignetting model="pa" focal="40" aperture="8" distance="10" k1="-0.1" k2="0.0" k3="0.0"/>
          <vignetting model="pa" focal="40" aperture="8" distance="1000" k1="-0.1" k2="0.0" k3="0.0"/>
        </calibration>"#;

    fn vignetting_shot(focal: f32, aperture: f32, distance: Option<f32>, crop_factor: f32) -> Shot {
        Shot {
            focal,
            aperture: Some(aperture),
            distance,
            crop_factor,
            aspect: 1.5,
        }
    }

    #[test]
    fn vignetting_in_photo_units() {
        let db = db_with(VIGNETTING);
        let lens = &db.lenses()[0];

        // Same format: the coefficients as calibrated; the corner is darker by 1 + k1 + k2 + k3.
        let k = lens
            .correction(&vignetting_shot(20.0, 4.0, Some(10.0), 1.0))
            .vignetting
            .unwrap();
        assert_eq!(k, [-0.8, 0.3, -0.1]);
        assert_close(
            Correction::vignetting_factor(&k, 1.0),
            1.0 - 0.8 + 0.3 - 0.1,
            1e-6,
        );
        assert_close(Correction::vignetting_factor(&k, 0.0), 1.0, 0.0);

        // Crop 2: the photo's corner is at half the calibration radius.
        let k2 = lens
            .correction(&vignetting_shot(20.0, 4.0, Some(10.0), 2.0))
            .vignetting
            .unwrap();
        assert_close(k2[0], -0.8 / 4.0, 1e-7);
        assert_close(k2[1], 0.3 / 16.0, 1e-7);
        assert_close(k2[2], -0.1 / 64.0, 1e-7);
        assert_close(
            Correction::vignetting_factor(&k2, 1.0),
            1.0 - 0.2 + 0.01875 - 0.0015625,
            1e-6,
        );
        assert_close(
            Correction::vignetting_factor(&k2, 1.0),
            Correction::vignetting_factor(&k, 0.5) as f64,
            1e-6,
        );

        // No aperture, no vignetting; no distance means infinity.
        assert_eq!(lens.correction(&shot(20.0, 1.0)).vignetting, None);
        let far = lens
            .correction(&vignetting_shot(20.0, 8.0, None, 1.0))
            .vignetting
            .unwrap();
        assert_eq!(far, [-0.2, 0.1, -0.02]);
    }

    #[test]
    fn vignetting_interpolates_and_clamps() {
        let db = db_with(VIGNETTING);
        let lens = &db.lenses()[0];
        let k1 = |focal: f32, aperture: f32| {
            lens.correction(&vignetting_shot(focal, aperture, Some(10.0), 1.0))
                .vignetting
                .unwrap()[0]
        };
        // Between apertures at one focal length: between the two, nearer to the nearer one
        // (in 1/aperture: f/5.6 is 0.286 from f/4 and 0.214 from f/8).
        let mid = k1(20.0, 5.6);
        assert!(mid > -0.8 && mid < -0.2, "{mid}");
        assert!((mid - -0.2).abs() < (mid - -0.8).abs(), "{mid}");
        // Between focal lengths.
        let mid = k1(30.0, 4.0);
        assert!(mid > -0.8 && mid < -0.4, "{mid}");
        // In the middle of everything all eight entries are equally far away in pairs.
        let centre = k1(30.0, 16.0 / 3.0); // 4/a = 0.75, halfway between 1 and 0.5
        assert_close(centre, (-0.8 - 0.2 - 0.4 - 0.1) / 4.0, 1e-4);
        // Outside the calibrated range: the nearest entry.
        assert_eq!(k1(10.0, 2.0), -0.8);
        assert_eq!(k1(100.0, 22.0), -0.1);
        assert_eq!(k1(20.0, 1.4), -0.8);
        let close_up = lens
            .correction(&vignetting_shot(40.0, 8.0, Some(0.3), 1.0))
            .vignetting
            .unwrap();
        assert_eq!(close_up, [-0.1, 0.0, 0.0]);
    }

    // ----- interpolation ---------------------------------------------------------------------

    #[test]
    fn distortion_interpolates_between_focal_lengths_and_clamps() {
        let db = db_with(
            r#"<cropfactor>1</cropfactor>
            <calibration>
              <distortion model="ptlens" focal="40" a="0.002" b="-0.004" c="0.001"/>
              <distortion model="ptlens" focal="20" a="0.02" b="-0.05" c="0.01"/>
              <tca model="poly3" focal="20" vr="1.0004" vb="0.9998" br="-0.0006" bb="0.0004"/>
              <tca model="poly3" focal="40" vr="1.0001" vb="1.0000" br="-0.0001" bb="0.0001"/>
            </calibration>"#,
        );
        let lens = &db.lenses()[0];
        let at = |focal: f32| lens.correction(&shot(focal, 1.0));
        let (wide, long) = (at(20.0).distortion.unwrap(), at(40.0).distortion.unwrap());
        let s = 0.554_700_196_f64;
        assert_close(wide[3], 0.02 / s.powi(3), 1e-6);
        assert_close(long[3], 0.002 / s.powi(3), 1e-6);

        // Halfway: a * f is linear, a(30) = (0.02 * 20 + 0.002 * 40) / 2 / 30 = 0.008.
        let mid = at(30.0).distortion.unwrap();
        assert_close(mid[3], 0.008 / s.powi(3), 1e-6);
        assert_close(
            mid[2],
            ((-0.05 * 20.0 - 0.004 * 40.0) / 2.0 / 30.0) / s.powi(2),
            1e-6,
        );
        assert_close(
            mid[1],
            ((0.01 * 20.0 + 0.001 * 40.0) / 2.0 / 30.0) / s,
            1e-6,
        );
        for focal in [21.0f32, 25.0, 30.0, 35.0, 39.0] {
            let c = at(focal).distortion.unwrap();
            for i in 0..4 {
                let (lo, hi) = (wide[i].min(long[i]), wide[i].max(long[i]));
                assert!(
                    c[i] > lo && c[i] < hi,
                    "c[{i}] = {} at {focal} mm is outside {lo}..{hi}",
                    c[i]
                );
            }
            // d stays 1 - a - b - c of the interpolated coefficients.
            assert_close(Correction::poly(&c, s as f32), 1.0, 1e-6);
        }
        // Out of range: the nearest calibration.
        assert_eq!(at(12.0).distortion, Some(wide));
        assert_eq!(at(200.0).distortion, Some(long));

        // TCA: the constant term is interpolated plainly, the others as k * f.
        let [red, blue] = at(30.0).tca.unwrap();
        assert_close(red[0], (1.0004 + 1.0001) / 2.0, 1e-7);
        assert_close(blue[0], (0.9998 + 1.0) / 2.0, 1e-7);
        assert_close(
            red[2],
            ((-0.0006 * 20.0 - 0.0001 * 40.0) / 2.0 / 30.0) * 3.25,
            1e-8,
        );
        assert_eq!(at(10.0).tca, at(20.0).tca);
        assert_eq!(at(50.0).tca, at(40.0).tca);
    }

    #[test]
    fn hermite_spline_with_four_entries() {
        // Uniformly spaced values on a straight line stay on the line ...
        assert_close(hermite(Some(1.0), 2.0, 3.0, Some(4.0), 0.25), 2.25, 1e-12);
        assert_close(hermite(None, 2.0, 3.0, None, 0.7), 2.7, 1e-12);
        // ... and the segment passes through its end points whatever the neighbours are.
        assert_eq!(hermite(Some(-5.0), 2.0, 3.0, Some(9.0), 0.0), 2.0);
        assert_eq!(hermite(Some(-5.0), 2.0, 3.0, Some(9.0), 1.0), 3.0);

        let table: Vec<FocalEntry<1>> = [(10.0, 0.4), (20.0, 0.2), (30.0, 0.1), (50.0, 0.05)]
            .map(|(focal, k)| FocalEntry { focal, terms: [k] })
            .into();
        let at = |f: f64| interpolate_by_focal(&table, f, [true]).unwrap()[0];
        assert_close(at(20.0), 0.2f32 as f64, 1e-9);
        assert_close(at(5.0), 0.4f32 as f64, 1e-9);
        assert_close(at(80.0), 0.05f32 as f64, 1e-9);
        // By hand at 25 mm: k*f = 4, 4, 3, 2.5 at 10, 20, 30, 50; tangents (3-4)/2 and (2.5-4)/2;
        // t = 0.5: 0.5*4 + 0.125*(-0.5) + 0.5*3 - 0.125*(-0.75) = 3.53125; / 25 = 0.14125.
        assert_close(at(25.0), 0.14125, 1e-7);
        assert!(interpolate_by_focal::<1>(&[], 20.0, [true]).is_none());
    }

    #[test]
    fn real_lens_interpolates_between_its_calibrations() {
        let db = real_db();
        let camera = db.find_camera("SONY ILCE-7M4").unwrap();
        let lens = db.find_lens(Some(camera), "FE 24-70mm F2.8 GM").unwrap();
        let (lo, hi) = lens.distortion_focal_range().unwrap();
        assert_eq!((lo, hi), (24.0, 70.0));
        let full = |focal: f32| {
            lens.correction(&Shot {
                focal,
                aperture: Some(4.0),
                distance: Some(5.0),
                crop_factor: 1.0,
                aspect: 1.5,
            })
        };
        let wide = full(24.0);
        let (d, tca, v) = (
            wide.distortion.unwrap(),
            wide.tca.unwrap(),
            wide.vignetting.unwrap(),
        );
        // Barrel distortion at 24 mm: the corner of the corrected image comes from further in.
        assert!(Correction::poly(&d, 1.0) < Correction::poly(&d, 0.3));
        assert!((tca[0][0] - 1.0).abs() < 0.01 && (tca[1][0] - 1.0).abs() < 0.01);
        let corner = Correction::vignetting_factor(&v, 1.0);
        assert!(corner > 0.2 && corner < 1.0, "corner brightness {corner}");
        assert_eq!(full(10.0).distortion, wide.distortion);
        assert_eq!(full(500.0).distortion, full(70.0).distortion);
        // APS-C crop of the same lens: weaker at its own corner.
        let cropped = lens
            .correction(&Shot {
                crop_factor: 1.5,
                ..shot(24.0, 1.5)
            })
            .distortion
            .unwrap();
        assert_close(
            Correction::poly(&cropped, 1.0),
            Correction::poly(&d, 1.0 / 1.5) as f64,
            1e-6,
        );
    }

    // ----- the whole database ----------------------------------------------------------------

    /// Lenses whose distortion polynomial leaves 0.7..1.3 somewhere on the calibration frame, each
    /// for a reason that lies in the lens and its calibration, not in the conversion (the same
    /// numbers follow from the database coefficients by hand, see the comments).
    const STRONGLY_DISTORTING: [(&str, f32, &str); 6] = [
        // Action cameras entered as rectilinear, with a large negative c: Hugin's
        // d = 1 - a - b - c is P at the centre, 1.38 / 1.30 / 1.41.
        ("GoPro Hero3+ black & compatibles", 5.42, "c = -0.409"),
        ("HERO10 Black & compatibles", 5.5, "c = -0.218"),
        ("HERO11 Black & compatibles", 5.54, "c = -0.322"),
        // The DX fisheye calibrated on a full-frame body against the equidistant projection.
        (
            "Nikon AF DX Fisheye-Nikkor 10.5mm f/2.8G ED",
            1.0,
            "c = -0.393, d = 1.40",
        ),
        // Circular fisheyes: the image circle ends at about half the shorter side, the corners of
        // the frame are black and the polynomial means nothing there (P = 1 at r = 0.555).
        ("Sigma 8mm f/3.5 EX DG Circular", 1.0, "circular image"),
        (
            "Sigma 4.5mm f/2.8 EX DC HSM circular fisheye",
            1.534,
            "circular image, d = 2.13",
        ),
    ];

    #[test]
    fn distortion_is_sane_for_every_lens() {
        // At a mid focal length, on the format the lens was calibrated for, P(r) stays within
        // 0.7..1.3 over the whole frame. Every lens outside the bound is listed, and the list
        // must be exactly the known one above: a new offender fails the test, and so does a
        // listed lens that no longer offends.
        let (lower, upper) = (0.7f32, 1.3f32);
        let db = real_db();
        let mut checked = 0;
        let mut offenders = Vec::new();
        let mut report = Vec::new();
        for lens in db.lenses().iter().filter(|l| l.has_distortion()) {
            let (lo, hi) = lens.distortion_focal_range().unwrap();
            let shot = Shot {
                focal: 0.5 * (lo + hi),
                aperture: None,
                distance: None,
                crop_factor: lens.crop_factor,
                aspect: lens.aspect_ratio,
            };
            let c = lens
                .correction(&shot)
                .distortion
                .expect("a lens with distortion data yields a polynomial");
            assert!(c.iter().all(|x| x.is_finite()));
            checked += 1;
            let range = |limit: f32| {
                (0..=100)
                    .map(|i| Correction::poly(&c, limit * i as f32 / 100.0))
                    .fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)))
            };
            let (min, max) = range(1.0);
            if min < lower || max > upper {
                offenders.push((lens.model.as_str(), lens.crop_factor));
                report.push(format!(
                    "{} / {} (crop {}, {}, {} mm): P in {min:.3}..{max:.3}",
                    lens.maker,
                    lens.model,
                    lens.crop_factor,
                    lens.projection(),
                    shot.focal
                ));
                // Even these are monotonic images inside the circle of half the shorter side:
                // P stays positive there and runs from d at the centre to 1 at the circle.
                let s = 1.0 / (1.0 + lens.aspect_ratio.powi(2)).sqrt();
                let (min, max) = range(s);
                assert!(
                    min > 0.85 && max < 2.2,
                    "{}: P in {min}..{max} within the short side",
                    lens.model
                );
                assert_close(Correction::poly(&c, s), 1.0, 1e-5);
            }
        }
        assert!(checked > 1000, "only {checked} lenses checked");
        let expected: Vec<(&str, f32)> = STRONGLY_DISTORTING.iter().map(|e| (e.0, e.1)).collect();
        let unexpected: Vec<_> = offenders.iter().filter(|o| !expected.contains(o)).collect();
        let missing: Vec<_> = expected.iter().filter(|e| !offenders.contains(e)).collect();
        assert!(
            unexpected.is_empty() && missing.is_empty(),
            "of {checked} lenses these leave {lower}..{upper}:\n{}\nnot expected: {unexpected:?}\nexpected but fine: {missing:?}",
            report.join("\n")
        );
    }

    #[test]
    fn every_calibration_yields_finite_coefficients() {
        let db = real_db();
        for lens in db.lenses() {
            let (lo, hi) = lens.focal_range;
            for focal in [lo, 0.5 * (lo + hi), hi, 0.5 * lo, 2.0 * hi] {
                if !is_positive(focal) {
                    continue;
                }
                let shot = Shot {
                    focal,
                    aperture: Some(5.6),
                    distance: Some(3.0),
                    crop_factor: lens.crop_factor * 1.2,
                    aspect: 1.5,
                };
                let c = lens.correction(&shot);
                assert_eq!(
                    c.distortion.is_some(),
                    lens.has_distortion(),
                    "{}",
                    lens.model
                );
                assert_eq!(c.tca.is_some(), lens.has_tca(), "{}", lens.model);
                assert_eq!(
                    c.vignetting.is_some(),
                    lens.has_vignetting(),
                    "{}",
                    lens.model
                );
                let finite = c.distortion.is_none_or(|d| d.iter().all(|x| x.is_finite()))
                    && c.tca
                        .is_none_or(|t| t.iter().flatten().all(|x| x.is_finite()))
                    && c.vignetting.is_none_or(|k| k.iter().all(|x| x.is_finite()));
                assert!(finite, "{} at {focal} mm", lens.model);
                if let Some(tca) = c.tca {
                    for channel in tca {
                        let p = Correction::poly(&channel, 1.0);
                        assert!(
                            (p - 1.0).abs() < 0.05,
                            "{}: TCA {p} at the corner",
                            lens.model
                        );
                    }
                }
            }
        }
    }

    // ----- matching --------------------------------------------------------------------------

    #[test]
    fn lens_names_are_taken_apart() {
        let key = |name: &str| NameKey::parse(name);
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();

        let k = key("Nikon AF-S Zoom-Nikkor 24-70mm f/2.8G ED");
        assert_eq!(k.focal, Some((24.0, 70.0)));
        assert_eq!(k.aperture, Some((2.8, 2.8)));
        assert_eq!(k.aperture_suffix.as_deref(), Some("g"));
        assert_eq!(
            k.words,
            words(&["af", "ed", "g", "nikkor", "nikon", "s", "zoom"])
        );

        assert_eq!(key("FE 24-70mm F2.8 GM"), key("FE 24-70mm f/2.8 GM"));
        assert_eq!(key("EF24-105mm f/4L IS USM"), key("EF 24-105mm F4L IS USM"));
        assert_eq!(
            key("XF18-55mmF2.8-4 R LM OIS"),
            key("XF 18-55mm f/2.8-4 R LM OIS")
        );
        assert_eq!(
            key("24.0-70.0 mm f/2.8"),
            NameKey {
                focal: Some((24.0, 70.0)),
                aperture: Some((2.8, 2.8)),
                ..Default::default()
            }
        );
        assert_eq!(key("18-55mm f/3.5-5.6").aperture, Some((3.5, 5.6)));
        assert_eq!(
            key("LUMIX S 24-105/F4"),
            NameKey {
                focal: Some((24.0, 105.0)),
                aperture: Some((4.0, 4.0)),
                aperture_suffix: None,
                words: words(&["lumix", "s"]),
                any_version: false,
                converter: false,
            }
        );
        let k = key("Vario-Elmarit-SL 1:2.8/24-70 Asph.");
        assert_eq!(
            (k.focal, k.aperture),
            (Some((24.0, 70.0)), Some((2.8, 2.8)))
        );
        let k = key("Zeiss Batis 2/25");
        assert_eq!(
            (k.focal, k.aperture),
            (Some((25.0, 25.0)), Some((2.0, 2.0)))
        );
        assert_eq!(k.words, words(&["batis", "zeiss"]));
        let k = key("Distagon T* 2,8/21 ZE");
        assert_eq!(
            (k.focal, k.aperture),
            (Some((21.0, 21.0)), Some((2.8, 2.8)))
        );
        let k = key("Sigma 150-600 Sports");
        assert_eq!((k.focal, k.aperture), (Some((150.0, 600.0)), None));
        let k = key("50 f2");
        assert_eq!(
            (k.focal, k.aperture),
            (Some((50.0, 50.0)), Some((2.0, 2.0)))
        );
        // Sigma's line letters, and numbers that are not optics.
        assert_eq!(
            key("Sigma 50mm f/1.4 DG HSM [A]").words,
            words(&["art", "dg", "hsm", "sigma"])
        );
        assert_eq!(
            key("24-70mm F2.8 DG OS HSM | Art 017").words,
            words(&["17", "art", "dg", "hsm", "os"])
        );
        assert_eq!(
            key("Sigma 56mm F1.4 DC DN | C 018").words,
            words(&["18", "contemporary", "dc", "dn", "sigma"])
        );
        let k = key("DSC-RX100 III & compatibles");
        assert_eq!((k.focal, k.aperture), (None, None));
        assert_eq!(k.words, words(&["100", "compatibles", "dsc", "iii", "rx"]));
        assert_eq!(
            key("Voigtländer Nokton 40mm f/1.2").words,
            words(&["nokton", "voigtlander"])
        );
        assert!(key("").is_empty() && key(" - ").is_empty() && key("----").is_empty());

        // Less common spellings found in the database.
        let numbers = |name: &str| (key(name).focal, key(name).aperture);
        assert_eq!(
            numbers("Pentacon electric 2.8/29mm"),
            (Some((29.0, 29.0)), Some((2.8, 2.8)))
        );
        assert_eq!(
            numbers("Minolta MD 35mm 1/2.8"),
            (Some((35.0, 35.0)), Some((2.8, 2.8)))
        );
        assert_eq!(
            numbers("AF 56/1.4 XF"),
            (Some((56.0, 56.0)), Some((1.4, 1.4)))
        );
        assert_eq!(
            numbers("Mitakon wide MC f=24mm 1:2.8"),
            (Some((24.0, 24.0)), Some((2.8, 2.8)))
        );
        assert_eq!(
            numbers("smc Pentax-F 28mm f/2.8"),
            (Some((28.0, 28.0)), Some((2.8, 2.8)))
        );
        assert_eq!(
            key("smc Pentax-F 28mm f/2.8").words,
            words(&["f", "pentax", "smc"])
        );
        assert_eq!(
            numbers("Vario-Elmarit-SL 1:2.8-4/24-90 ASPH."),
            (Some((24.0, 90.0)), Some((2.8, 4.0)))
        );
        assert_eq!(
            numbers("LUMIX G VARIO 100-300/F4.0-5.6II"),
            (Some((100.0, 300.0)), Some((4.0, 5.6)))
        );
        assert_eq!(
            numbers("Mamiya 35mm f/22.0-3.5"),
            (Some((35.0, 35.0)), Some((3.5, 22.0)))
        );
        assert_eq!(numbers("Micro 4/3 body cap"), (None, None));
        assert_eq!(
            numbers("Samyang 35mm T1.5 Cine Lens"),
            (Some((35.0, 35.0)), None)
        );
        let k = key("E PZ 16-50mm f/3.5-5.6 OSS I/II");
        assert!(k.any_version && !k.converter);
        assert_eq!(k.words, words(&["e", "oss", "pz"]));
        assert!(key("Canon EF 70-200mm f/2.8L IS USM + EF 1.4x extender").converter);
        assert!(key("EF70-200mm f/2.8L IS USM +2x").converter);
        assert!(key("E995 & compatibles, with WC-E63 converter").converter);
        assert!(!key("Lumix G X Vario 12-35mm f/2.8 Asph. Power OIS").converter);
        assert!(!key("XF18-55mmF2.8-4 R LM OIS").converter);
    }

    #[test]
    fn finds_cameras() {
        let db = real_db();
        let find = |name: &str| {
            db.find_camera(name)
                .map(|c| (c.maker.as_str(), c.model.as_str()))
        };

        assert_eq!(find("SONY ILCE-7M4"), Some(("Sony", "ILCE-7M4")));
        assert_eq!(find("ILCE-7M4"), Some(("Sony", "ILCE-7M4")));
        assert_eq!(find("sony ilce 7m4"), Some(("Sony", "ILCE-7M4")));
        assert_eq!(
            find("NIKON CORPORATION NIKON D800"),
            Some(("Nikon Corporation", "Nikon D800"))
        );
        assert_eq!(
            find("NIKON D800"),
            Some(("Nikon Corporation", "Nikon D800"))
        );
        assert_eq!(find("D800"), Some(("Nikon Corporation", "Nikon D800")));
        assert_eq!(
            find("Nikon D800E"),
            Some(("Nikon Corporation", "Nikon D800E"))
        );
        assert_eq!(
            find("Canon Canon EOS 5D Mark III"),
            Some(("Canon", "Canon EOS 5D Mark III"))
        );
        assert_eq!(
            find("Canon EOS 5D Mark III"),
            Some(("Canon", "Canon EOS 5D Mark III"))
        );
        assert_eq!(
            find("EOS 5D Mark III"),
            Some(("Canon", "Canon EOS 5D Mark III"))
        );
        assert_eq!(
            find("Canon EOS 5D Mark II"),
            Some(("Canon", "Canon EOS 5D Mark II"))
        );
        assert_eq!(find("canon eos 5d"), Some(("Canon", "Canon EOS 5D")));
        assert_eq!(find("SONY DSC-RX100M3"), Some(("Sony", "DSC-RX100M3")));
        // Extra words are tolerated, different numbers are not.
        assert_eq!(
            find("Canon EOS 5D Mark III (rental body)"),
            Some(("Canon", "Canon EOS 5D Mark III"))
        );
        assert_eq!(find("Canon EOS 5D Mark XIV"), None);
        assert_eq!(find("Nikon D8000"), None);
        assert_eq!(find("SONY ILCE-7M9"), None);
        assert_eq!(find("Frobnicator 3000"), None);
        assert_eq!(find("Canon"), None);
        assert_eq!(find(""), None);

        let d800 = db.find_camera("NIKON CORPORATION NIKON D800").unwrap();
        assert_eq!((d800.mount.as_str(), d800.crop_factor), ("Nikon F AF", 1.0));
        let a7 = db.find_camera("SONY ILCE-7M4").unwrap();
        assert_eq!((a7.mount.as_str(), a7.crop_factor), ("Sony E", 1.0));

        // Every camera is found by its own make and model, and by its model alone.
        for camera in db.cameras() {
            let full = format!("{} {}", camera.maker, camera.model);
            for name in [full.as_str(), camera.model.as_str()] {
                let found = db
                    .find_camera(name)
                    .unwrap_or_else(|| panic!("{name} is not found"));
                assert!(
                    found.model.eq_ignore_ascii_case(&camera.model)
                        || alnum_tokens(&found.model).concat()
                            == alnum_tokens(&camera.model).concat(),
                    "{name} found {} {}",
                    found.maker,
                    found.model
                );
            }
        }
    }

    fn lens_name<'a>(db: &'a Database, camera: &str, lens: &str) -> Option<&'a str> {
        let camera = db
            .find_camera(camera)
            .unwrap_or_else(|| panic!("camera {camera} is not found"));
        db.find_lens(Some(camera), lens).map(|l| l.model.as_str())
    }

    #[test]
    fn finds_lenses_from_exif_names() {
        let db = real_db();

        // Sony: EXIF LensModel as the body writes it.
        let sony = "SONY ILCE-7M4";
        assert_eq!(
            lens_name(db, sony, "FE 24-70mm F2.8 GM"),
            Some("FE 24-70mm f/2.8 GM")
        );
        assert_eq!(
            lens_name(db, sony, "FE 24-70mm F2.8 GM II"),
            Some("FE 24-70mm f/2.8 GM II")
        );
        assert_eq!(
            lens_name(db, sony, "Sony FE 24-70mm f/2.8 GM"),
            Some("FE 24-70mm f/2.8 GM")
        );
        assert_eq!(
            lens_name(db, sony, "fe 24-70mm f2.8 gm"),
            Some("FE 24-70mm f/2.8 GM")
        );
        assert_eq!(
            lens_name(db, sony, "24-70mm F2.8 DG DN | Art 019"),
            Some("24-70mm F2.8 DG DN | Art 019")
        );
        let gm = db
            .find_lens(db.find_camera(sony), "FE 24-70mm F2.8 GM")
            .unwrap();
        assert_eq!((gm.maker.as_str(), gm.crop_factor), ("Sony", 1.0));
        assert!(gm.has_distortion() && gm.has_tca() && gm.has_vignetting());
        assert_eq!(db.lens_by_id(gm.id()).unwrap().model, gm.model);

        // Nikon: the D800 itself writes no lens name; raw converters derive one from the lens id
        // (exiftool: "AF-S Zoom-Nikkor 24-70mm f/2.8G ED"), Nikon's later naming drops "Zoom-".
        let nikon = "NIKON CORPORATION NIKON D800";
        let g = Some("Nikon AF-S Zoom-Nikkor 24-70mm f/2.8G ED");
        assert_eq!(lens_name(db, nikon, "AF-S Nikkor 24-70mm f/2.8G ED"), g);
        assert_eq!(
            lens_name(db, nikon, "AF-S Zoom-Nikkor 24-70mm f/2.8G ED"),
            g
        );
        assert_eq!(lens_name(db, nikon, "AF-S NIKKOR 24-70mm f/2.8G ED"), g);
        assert_eq!(
            lens_name(db, nikon, "Nikon AF-S Zoom-Nikkor 24-70mm f/2.8G ED"),
            g
        );
        assert_eq!(lens_name(db, nikon, "AF-S Nikkor 24-70mm F2.8G ED"), g);
        assert_eq!(
            lens_name(db, nikon, "AF-S NIKKOR 24-70mm f/2.8E ED VR"),
            Some("Nikon AF-S Nikkor 24-70mm f/2.8E ED VR 170")
        );
        // Nikon's numbers-only form fits several 24-70 f/2.8 lenses on this mount: no guess, but
        // the list for a picker has the Nikkors in it.
        assert_eq!(lens_name(db, nikon, "24.0-70.0 mm f/2.8"), None);
        let options = db.find_lenses(db.find_camera(nikon), "24.0-70.0 mm f/2.8");
        assert!(options.len() >= 2 && options.iter().any(|l| Some(l.model.as_str()) == g));
        assert!(
            options
                .iter()
                .all(|l| l.name.focal == Some((24.0, 70.0)) && l.name.aperture == Some((2.8, 2.8)))
        );

        // Canon: the body writes "EF24-105mm f/4L IS USM"; exiftool's lens id adds "Canon".
        let canon = "Canon Canon EOS 5D Mark III";
        let l = Some("Canon EF 24-105mm f/4L IS USM");
        assert_eq!(lens_name(db, canon, "EF24-105mm f/4L IS USM"), l);
        assert_eq!(lens_name(db, canon, "Canon EF 24-105mm f/4L IS USM"), l);
        assert_eq!(
            lens_name(db, canon, "EF24-105mm f/4L IS II USM"),
            Some("Canon EF 24-105mm f/4L IS II USM")
        );
        // Two calibrations exist; the full-frame body gets the full-frame one, an APS-C body the
        // nearest that covers it.
        let on_5d = db
            .find_lens(db.find_camera(canon), "EF24-105mm f/4L IS USM")
            .unwrap();
        assert_eq!(on_5d.crop_factor, 1.0);
        let on_7d = db
            .find_lens(db.find_camera("Canon EOS 7D"), "EF24-105mm f/4L IS USM")
            .unwrap();
        assert_eq!(on_7d.model, on_5d.model);
        assert!(on_7d.crop_factor > 1.5, "crop {}", on_7d.crop_factor);
        assert_ne!(on_7d.id(), on_5d.id());

        // What bodies of other makers write.
        for (camera, exif, expected) in [
            (
                "OLYMPUS IMAGING CORP. E-M5",
                "OLYMPUS M.12-40mm F2.8",
                "Olympus M.Zuiko Digital ED 12-40mm f/2.8 Pro",
            ),
            (
                "Panasonic DMC-GX7",
                "LUMIX G VARIO 12-35/F2.8",
                "Lumix G X Vario 12-35mm f/2.8 Asph. Power OIS",
            ),
            (
                "Panasonic DC-GH5",
                "LEICA DG SUMMILUX 25/F1.4",
                "Leica DG Summilux 25mm f/1.4 Asph.",
            ),
            (
                "FUJIFILM X-T3",
                "XF18-55mmF2.8-4 R LM OIS",
                "XF18-55mmF2.8-4 R LM OIS",
            ),
            (
                "PENTAX K-5",
                "smc PENTAX-DA 18-55mm F3.5-5.6 AL",
                "smc Pentax-DA 18-55mm f/3.5-5.6 AL",
            ),
            (
                "RICOH IMAGING COMPANY, LTD. PENTAX K-1",
                "HD PENTAX-D FA 24-70mm F2.8ED SDM WR",
                "HD Pentax-D FA 24-70mm f/2.8 ED SDM WR",
            ),
            (
                "NIKON CORPORATION NIKON Z 6",
                "NIKKOR Z 24-70mm f/4 S",
                "Nikkor Z 24-70mm f/4 S",
            ),
            (
                "NIKON CORPORATION NIKON D750",
                "AF-S Nikkor 50mm f/1.8G",
                "Nikon AF-S Nikkor 50mm f/1.8G",
            ),
            (
                "SONY ILCE-6000",
                "E PZ 16-50mm F3.5-5.6 OSS",
                "E PZ 16-50mm f/3.5-5.6 OSS I/II",
            ),
            (
                "SONY ILCE-6000",
                "E PZ 16-50mm F3.5-5.6 OSS II",
                "E PZ 16-50mm f/3.5-5.6 OSS I/II",
            ),
            ("SONY ILCE-7M3", "E 28-75mm F2.8-2.8", "E 28-75mm F2.8-2.8"),
            ("SONY ILCE-7M3", "Zeiss Batis 2/25", "ZEISS Batis 2/25"),
            // Third-party lenses as the lens or exiftool names them.
            (
                "Canon EOS 5D Mark III",
                "24-70mm F2.8 DG OS HSM | Art 017",
                "Sigma 24-70mm F2.8 DG OS HSM | Art 017",
            ),
            (
                "Canon EOS 5D Mark III",
                "TAMRON SP 24-70mm F/2.8 Di VC USD A007",
                "Tamron SP 24-70mm f/2.8 Di VC USD",
            ),
            (
                "Canon EOS 5D Mark III",
                "Sigma 50mm f/1.4 DG HSM | A",
                "Sigma 50mm f/1.4 DG HSM [A]",
            ),
            (
                "Canon EOS 5D Mark III",
                "50mm F1.4 DG HSM | Art 014",
                "Sigma 50mm f/1.4 DG HSM [A]",
            ),
            // Adapted: an EF lens on RF (in the mount's compat list) and on Sony E (not in it).
            (
                "Canon EOS R5",
                "RF24-105mm F4 L IS USM",
                "Canon RF 24-105mm F4L IS USM",
            ),
            (
                "Canon EOS R5",
                "EF24-105mm f/4L IS USM",
                "Canon EF 24-105mm f/4L IS USM",
            ),
            (
                "SONY ILCE-7M3",
                "EF24-105mm f/4L IS USM",
                "Canon EF 24-105mm f/4L IS USM",
            ),
            // With and without a converter.
            (
                "Canon EOS 5D Mark III",
                "EF70-200mm f/2.8L IS USM",
                "Canon EF 70-200mm f/2.8L IS USM",
            ),
            (
                "Canon EOS 5D Mark III",
                "EF70-200mm f/2.8L IS USM +1.4x",
                "Canon EF 70-200mm f/2.8L IS USM + EF 1.4x extender",
            ),
            // Numbers only, where a single lens on the mount has them.
            (
                "NIKON CORPORATION NIKON D7100",
                "18.0-105.0 mm f/3.5-5.6",
                "Nikon AF-S DX Zoom-Nikkor 18-105mm f/3.5-5.6G ED VR",
            ),
            // The maker and numbers, where the maker has one such lens on the mount.
            (
                "SONY ILCE-7M4",
                "Sigma 24-70mm F2.8",
                "24-70mm F2.8 DG DN | Art 019",
            ),
        ] {
            assert_eq!(
                lens_name(db, camera, exif),
                Some(expected),
                "{camera} with {exif}"
            );
        }

        // Without a camera the name alone decides.
        assert_eq!(
            db.find_lens(None, "FE 24-70mm F2.8 GM")
                .map(|l| l.model.as_str()),
            Some("FE 24-70mm f/2.8 GM")
        );
        assert_eq!(
            db.find_lens(None, "EF24-105mm f/4L IS USM")
                .map(|l| l.crop_factor),
            Some(1.0)
        );
    }

    #[test]
    fn finds_the_lens_of_a_fixed_lens_camera() {
        let db = real_db();
        let rx100 = "SONY DSC-RX100M3";
        let fixed = Some("DSC-RX100 III & compatibles");
        // The lens name of a compact is empty, a focal range, or anything at all.
        assert_eq!(lens_name(db, rx100, ""), fixed);
        assert_eq!(lens_name(db, rx100, "24-70mm F1.8-2.8"), fixed);
        assert_eq!(lens_name(db, rx100, "----"), fixed);
        assert_eq!(lens_name(db, "SONY DSC-RX100M5", ""), fixed);
        let lens = db.find_lens(db.find_camera(rx100), "").unwrap();
        assert!(lens.has_distortion() && lens.is_fixed());
        assert!(lens.covers(db.find_camera(rx100).unwrap().crop_factor));

        // Several entries share a compact's mount (converters, macro modes): the standard one.
        let f707 = db.cameras().iter().find(|c| c.mount == "sony707").unwrap();
        let standard = db.find_lens(Some(f707), "").unwrap();
        assert!(standard.model.contains("(Standard)"), "{}", standard.model);
        assert!(db.find_lenses(Some(f707), "").len() > 5);

        // Whatever the camera writes as the lens name.
        assert_eq!(
            lens_name(db, "Canon PowerShot G7 X Mark II", "8.8-36.8mm"),
            Some("Canon G7 X & compatibles")
        );
        assert_eq!(
            lens_name(db, "FUJIFILM X100V", ""),
            Some("X100V & compatibles")
        );
        assert_eq!(
            lens_name(db, "LEICA CAMERA AG LEICA Q (Typ 116)", "28mm"),
            Some("LEICA Q (Typ 116) & compatibles")
        );
        // The only entry for the GR III is the lens with the GW-4 wide converter: not assumed.
        let gr = db
            .find_camera("RICOH IMAGING COMPANY, LTD. RICOH GR III")
            .unwrap();
        assert_eq!(
            db.find_lens(Some(gr), "GR LENS 18.3mm F2.8")
                .map(|l| &l.model),
            None
        );
        assert_eq!(db.find_lenses(Some(gr), "").len(), 1);
        // An entry for raw files of the CHDK firmware is the bare lens.
        let sx30 = lens_name(db, "Canon PowerShot SX30 IS", "").unwrap();
        assert!(sx30.contains("CHDK"), "{sx30}");

        // A compact's lens is never offered to another camera, and an interchangeable-lens
        // camera without a lens name gets nothing.
        assert_eq!(
            lens_name(db, "SONY ILCE-7M4", "DSC-RX100 III & compatibles"),
            None
        );
        assert_eq!(lens_name(db, "SONY ILCE-7M4", ""), None);
        assert_eq!(db.find_lens(None, "").map(|l| &l.model), None);
    }

    #[test]
    fn does_not_find_a_different_lens() {
        let db = real_db();
        let sony = "SONY ILCE-7M4";
        let nikon = "NIKON CORPORATION NIKON D800";
        let canon = "Canon Canon EOS 5D Mark III";

        // Nonsense, with and without plausible numbers.
        assert_eq!(lens_name(db, sony, "Frobnicator 9000 Turbo"), None);
        assert_eq!(
            lens_name(db, sony, "Acme Wonder 24-70mm f/2.8 Deluxe"),
            None
        );
        assert_eq!(lens_name(db, sony, "xyzzy"), None);
        assert_eq!(
            db.find_lens(None, "Frobnicator 9000 Turbo")
                .map(|l| &l.model),
            None
        );
        // The right family, the wrong numbers.
        assert_eq!(lens_name(db, sony, "FE 24-72mm F2.8 GM"), None);
        assert_eq!(lens_name(db, sony, "FE 28-70mm F2.8 GM"), None);
        assert_eq!(lens_name(db, sony, "FE 24-70mm F3.2 GM"), None);
        assert_eq!(lens_name(db, sony, "FE 24-70mm F2.8-4 GM"), None);
        // A version that is not in the database is not the version that is.
        assert_eq!(lens_name(db, sony, "FE 24-70mm F2.8 GM IV"), None);
        // A substituted word: another lens line, another series letter.
        assert_eq!(lens_name(db, sony, "FE 24-70mm F2.8 ZA"), None);
        assert_eq!(lens_name(db, nikon, "AF-S Nikkor 24-70mm f/2.8D ED"), None);
        assert_eq!(lens_name(db, canon, "EF24-105mm f/4 DO IS USM"), None);
        // Another maker's lens of the same numbers.
        assert_eq!(lens_name(db, canon, "Tamron EF 24-105mm f/4L IS USM"), None);
        assert_eq!(
            lens_name(db, canon, "Tamron SP 24-70mm F/2.8 Di VC USD"),
            Some("Tamron SP 24-70mm f/2.8 Di VC USD")
        );
        // Numbers that fit several lenses of the mount.
        assert_eq!(
            lens_name(db, "NIKON CORPORATION NIKON D750", "50.0 mm f/1.8"),
            None
        );
        assert_eq!(lens_name(db, sony, "24-70mm F2.8"), None);
        assert_eq!(lens_name(db, sony, "50mm"), None);
        assert_eq!(lens_name(db, sony, "FE"), None);
        assert_eq!(db.find_lens(None, "35mm f/2").map(|l| &l.model), None);
        // A lens calibrated only on APS-C is not used on full frame.
        let apsc = db.find_lens(
            db.find_camera("SONY ILCE-6000"),
            "E 16-50mm F3.5-5.6 OSS PZ",
        );
        assert!(apsc.is_some_and(|l| l.crop_factor > 1.4));
        assert_eq!(lens_name(db, sony, "E 16-50mm F3.5-5.6 OSS PZ"), None);
    }

    #[test]
    fn matching_rules_on_a_small_database() {
        let lens = |maker: &str, model: &str, mount: &str, crop: &str| {
            format!(
                "<lens><maker>{maker}</maker><model>{model}</model><mount>{mount}</mount><cropfactor>{crop}</cropfactor></lens>"
            )
        };
        let xml = [
            "<lensdatabase version=\"2\">".to_string(),
            "<mount><name>New</name><compat>Old</compat></mount><mount><name>Old</name></mount>".to_string(),
            "<camera><maker>Acme</maker><model>N1</model><mount>New</mount><cropfactor>1</cropfactor></camera>".to_string(),
            "<camera><maker>Acme</maker><model>O1</model><mount>Old</mount><cropfactor>1</cropfactor></camera>".to_string(),
            "<camera><maker>Acme</maker><model>O1</model><variant>crop mode</variant><mount>Old</mount><cropfactor>1.5</cropfactor></camera>".to_string(),
            "<camera><maker>Other Co.</maker><model>Z9</model><mount>Else</mount><cropfactor>1</cropfactor></camera>".to_string(),
            lens("Acme", "Acme N 50mm f/1.8 S", "New", "1"),
            lens("Acme", "Acme O 50mm f/1.8", "Old", "1"),
            lens("Acme", "Acme O 50mm f/1.8", "Old", "1.5"),
            lens("Acme", "Acme O 100mm f/2 + 2x converter", "Old", "1"),
            lens("Acme", "Acme O 28mm f/2.8 II", "Old", "1"),
            lens("Bolt", "85mm f/1.4", "New", "1"),
            lens("Bolt", "Bolt 85mm f/1.4 Pro", "Old", "1"),
            lens("Bolt", "Bolt 20mm f/4 Wide", "Old", "1.5"),
            "</lensdatabase>".to_string(),
        ]
        .concat();
        let mut db = Database::new();
        db.add_xml(&xml).unwrap();
        let find = |camera: &str, name: &str| {
            let camera = db.find_camera(camera).unwrap();
            db.find_lens(Some(camera), name)
                .map(|l| (l.model.as_str(), l.crop_factor))
        };

        // A camera with variants: the plain entry.
        assert_eq!(db.find_camera("Acme O1").unwrap().crop_factor, 1.0);
        // Case, punctuation, "f/" and the maker do not matter.
        assert_eq!(
            find("N1", "n 50MM F1.8 s"),
            Some(("Acme N 50mm f/1.8 S", 1.0))
        );
        assert_eq!(
            find("N1", "ACME N50mm f/1.8S"),
            Some(("Acme N 50mm f/1.8 S", 1.0))
        );
        // An extra word on one side is tolerated, a substituted one is not.
        assert_eq!(
            find("N1", "N 50mm f/1.8 S VR"),
            Some(("Acme N 50mm f/1.8 S", 1.0))
        );
        assert_eq!(
            find("N1", "N 50mm f/1.8"),
            Some(("Acme N 50mm f/1.8 S", 1.0))
        );
        assert_eq!(find("N1", "N 50mm f/1.8 G"), None);
        // The mount decides between lenses that fit equally well, compat mounts count as fitting
        // ("50mm f/1.8" plus one word each: O fits the Old body only, both fit the New one).
        assert_eq!(find("O1", "O 50mm f/1.8"), Some(("Acme O 50mm f/1.8", 1.0)));
        assert_eq!(find("N1", "O 50mm f/1.8"), Some(("Acme O 50mm f/1.8", 1.0)));
        // The full-frame body cannot use the APS-C calibration; an APS-C body takes the nearest.
        let crop_body = Camera {
            maker: "Acme".into(),
            model: "C".into(),
            mount: "Old".into(),
            crop_factor: 1.5,
        };
        assert_eq!(
            db.find_lens(Some(&crop_body), "O 50mm f/1.8")
                .map(|l| l.crop_factor),
            Some(1.5)
        );
        assert_eq!(find("O1", "Bolt 20mm f/4 Wide"), None);
        assert_eq!(
            db.find_lens(Some(&crop_body), "Bolt 20mm f/4 Wide")
                .map(|l| l.crop_factor),
            Some(1.5)
        );
        // A lens for another mount needs a (nearly) exact name.
        assert_eq!(
            find("Z9", "Acme O 50mm f/1.8"),
            Some(("Acme O 50mm f/1.8", 1.0))
        );
        assert_eq!(find("Z9", "O 50mm f/1.8 Something Else Entirely"), None);
        assert_eq!(
            find("O1", "O 50mm f/1.8 Something Else Entirely"),
            Some(("Acme O 50mm f/1.8", 1.0))
        );
        // Converter and version must agree.
        assert_eq!(find("O1", "O 100mm f/2"), None);
        assert_eq!(
            find("O1", "O 100mm f/2 +2x"),
            Some(("Acme O 100mm f/2 + 2x converter", 1.0))
        );
        assert_eq!(find("O1", "O 28mm f/2.8"), None);
        assert_eq!(find("O1", "O 28mm f/2.8 III"), None);
        assert_eq!(
            find("O1", "O 28mm f/2.8 II"),
            Some(("Acme O 28mm f/2.8 II", 1.0))
        );
        // Numbers only: several 50 mm f/1.8 fit the New mount, one the Old mount.
        assert_eq!(find("N1", "50.0 mm f/1.8"), None);
        assert_eq!(
            find("O1", "50.0 mm f/1.8"),
            Some(("Acme O 50mm f/1.8", 1.0))
        );
        assert_eq!(
            db.find_lenses(db.find_camera("N1"), "50.0 mm f/1.8").len(),
            2
        );
        // A database name of numbers only is taken literally on its own mount, not on another.
        assert_eq!(find("N1", "85mm f/1.4"), Some(("85mm f/1.4", 1.0)));
        assert_eq!(find("O1", "85mm f/1.4"), Some(("Bolt 85mm f/1.4 Pro", 1.0)));
        assert_eq!(find("Z9", "85mm f/1.4"), None);
        assert_eq!(db.find_lens(None, "85mm f/1.4").map(|l| &l.model), None);
        assert_eq!(find("N1", "Bolt 85mm f/1.4"), Some(("85mm f/1.4", 1.0)));
        // Another maker's name is not an extra word.
        assert_eq!(find("N1", "Bolt N 50mm f/1.8 S"), None);
    }

    #[test]
    fn odd_input_does_not_panic() {
        let db = real_db();
        let camera = db.find_camera("SONY ILCE-7M4");
        let mut names: Vec<String> = [
            "-",
            "1-",
            "-1",
            "f/",
            "f",
            "1:",
            "1/",
            "mm",
            "/2",
            "2/",
            "1-2-3mm",
            "f/f/f/2",
            "1:1:1",
            "mm mm",
            "2x",
            "x",
            "I/II",
            "/I/",
            "24-",
            "-70mm",
            "0mm f/0",
            "99999999999999999999mm",
            "1.2.3.4",
            "2,8/21,5",
            "µ-mini",
            "Voigtländer",
            "ＦＥ ２４－７０ｍｍ",
            "[",
            "]",
            "[A",
            "| A |",
            "f=",
            "1:/",
            "f/-",
        ]
        .map(str::to_string)
        .into();
        // Pseudo-random strings over the characters the parser cares about.
        let alphabet: Vec<char> = "0123456789.,-/:|[] fmx+AIiLGe".chars().collect();
        let mut state = 0x2545_f491u32;
        for length in 1..40 {
            for _ in 0..40 {
                let mut name = String::new();
                for _ in 0..length {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    name.push(alphabet[(state >> 16) as usize % alphabet.len()]);
                }
                names.push(name);
            }
        }
        for (n, name) in names.iter().enumerate() {
            let key = NameKey::parse(name);
            if let Some((lo, hi)) = key.focal {
                assert!(lo <= hi && lo >= 1.0, "{name:?}: focal {lo}-{hi}");
            }
            if let Some((lo, hi)) = key.aperture {
                assert!(lo <= hi && lo >= 0.5, "{name:?}: aperture {lo}-{hi}");
            }
            // The lookups are slow in a debug build: every eighth random name is enough.
            if n < 40 || n % 8 == 0 {
                let _ = db.find_camera(name);
                let _ = db.find_lens(camera, name);
                let _ = db.find_lens(None, name);
            }
        }

        // Truncated and damaged XML is refused or read, never a panic.
        let xml = r#"<?xml version="1.0"?><!DOCTYPE lensdatabase SYSTEM "x.dtd"><!-- c --><lensdatabase version="2">
            <lens><maker>A &amp; B</maker><model lang='en'>x</model><model>A 50mm f/2</model><mount>M</mount>
            <cropfactor>1.5</cropfactor><aspect-ratio>4:3</aspect-ratio><calibration>
            <distortion model="ptlens" focal="50" a="0.01" b="-0.02" c="0"/></calibration></lens></lensdatabase>"#;
        let boundaries: Vec<usize> = xml.char_indices().map(|(i, _)| i).collect();
        for &end in &boundaries {
            let _ = Database::new().add_xml(&xml[..end]);
        }
        for &at in boundaries.iter().step_by(3) {
            let mut damaged = xml.to_string();
            damaged.replace_range(at..at + 1, "<");
            let _ = Database::new().add_xml(&damaged);
            damaged.replace_range(at..at + 1, "&");
            let _ = Database::new().add_xml(&damaged);
        }
        let mut db = Database::new();
        db.add_xml(xml).unwrap();
        assert_eq!(db.lenses()[0].maker, "A & B");
    }

    #[test]
    fn every_lens_is_found_by_its_own_name() {
        // With its own maker and model, and a camera of its calibration's crop factor and mount,
        // each lens finds an entry of exactly its name.
        let db = real_db();
        let mut wrong = Vec::new();
        for lens in db.lenses() {
            let camera = Camera {
                maker: String::new(),
                model: String::new(),
                mount: lens.mounts.first().cloned().unwrap_or_default(),
                crop_factor: lens.crop_factor,
            };
            for name in [lens.model.clone(), format!("{} {}", lens.maker, lens.model)] {
                match db.find_lens(Some(&camera), &name) {
                    Some(found) if found.model == lens.model => {}
                    // A twin: the same lens entered under two names, with the same calibration.
                    Some(found)
                        if found.name.focal == lens.name.focal
                            && found.distortion == lens.distortion => {}
                    other => wrong.push(format!("{name:?} found {:?}", other.map(|l| &l.model))),
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} lenses are not found by their own name:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
