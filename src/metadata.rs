//! Metadata in files: the catalog fields Laika shares with other apps through XMP, where a
//! photo's XMP lives, and reading and writing it.
//!
//! The fields are the ones Lightroom Classic writes, under the same names, so Lightroom, Bridge
//! and Camera Raw read Laika's changes and the reverse:
//! - rating (`xmp:Rating`), keywords (`dc:subject`, kept consistent with `lr:hierarchicalSubject`),
//!   title (`dc:title`) and caption (`dc:description`);
//! - develop settings as Camera Raw settings (`crs:Exposure2012`, `crs:Temperature`, ...).
//!
//! Like Lightroom, Laika writes into JPEG, PNG, TIFF and DNG files and uses `name.xmp`
//! sidecars for everything else (camera RAW, HEIC). Every other property in a packet is kept as it
//! was. Files inside an Apple Photos library are never written.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::catalog::{Origin, Photo, WHITE_BALANCE, white_balance_id};
use crate::imaging::color::{target_kelvin, temp_offset};
use crate::imaging::curve::{Channel, PointCurve, SPLIT_PATHS};
use crate::imaging::{DEFAULT_WHITE, Param, Settings};

/// The catalog fields that travel in XMP.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Managed {
    pub rating: u8,
    /// The colour label's name (`xmp:Label`); empty for none.
    pub label: String,
    pub keywords: Vec<String>,
    pub title: String,
    pub caption: String,
    pub settings: Settings,
    /// The original's width over height, to turn a crop into Lightroom's terms.
    pub aspect: f32,
}

impl Managed {
    pub fn of(photo: &Photo) -> Self {
        Managed {
            rating: photo.rating,
            label: photo.label.clone(),
            keywords: photo.keywords.clone(),
            title: photo.title.clone(),
            caption: photo.caption.clone(),
            settings: photo.settings,
            aspect: photo.photo_aspect(),
        }
    }

    /// Identifies these values, to tell whether the catalog has changed since the last sync.
    pub fn digest(&self) -> String {
        // Masks are not written to XMP, so they are no part of what is compared with the
        // file. (And leaving them out keeps the digests stored before there were masks.)
        let mut plain = self.clone();
        plain.settings.masks = Default::default();
        let text = format!("{plain:?}").replace(", masks: MaskSet(0)", "");
        Sha256::digest(text.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect()
    }

    /// Equal as far as XMP can carry them (XMP rounds Kelvin, tint and slider values).
    pub fn same_as(&self, other: &Managed) -> bool {
        let (a, b) = (self.settings.crop, other.settings.crop);
        let close = Param::ALL.iter().all(|&p| {
            let tolerance = [0.51, 0.051, 0.006][p.decimals()];
            (self.settings.get(p) - other.settings.get(p)).abs() <= tolerance
        }) && [(a.left, b.left), (a.top, b.top), (a.right, b.right), (a.bottom, b.bottom)]
            .iter()
            .all(|(x, y)| (x - y).abs() <= 0.002)
            && (a.angle - b.angle).abs() <= 0.02;
        // Keywords are an unordered bag: Lightroom sorts them when it writes.
        let sorted = |k: &[String]| {
            let mut k = k.to_vec();
            k.sort();
            k
        };
        close
            && self.settings.bw == other.settings.bw
            && self.settings.curve.same_curve(&other.settings.curve)
            && sorted(&self.keywords) == sorted(&other.keywords)
            && self.label.eq_ignore_ascii_case(&other.label)
            && (self.rating, &self.title, &self.caption) == (other.rating, &other.title, &other.caption)
    }

    pub fn apply_to(&self, photo: &mut Photo) {
        photo.rating = self.rating;
        photo.label = self.label.clone();
        photo.keywords = self.keywords.clone();
        photo.title = self.title.clone();
        photo.caption = self.caption.clone();
        // A file doesn't say whether the Tone curve, Color mixer, Color grading and Detail
        // panels are switched on; that stays as it is.
        let before = photo.settings;
        photo.settings = self.settings;
        photo.settings.curve.enabled = before.curve.enabled;
        photo.settings.mixer_on = before.mixer_on;
        photo.settings.grade_on = before.grade_on;
        photo.settings.detail_on = before.detail_on;
        photo.settings.lens.on = before.lens.on;
        photo.settings.transform.on = before.transform.on;
        photo.settings.effects.on = before.effects.on;
        photo.settings.calibration_on = before.calibration_on;
        // Nor does it hold masks: reading a file's settings leaves the photo's where they are.
        photo.settings.masks = before.masks;
    }
}

/// How a photo's metadata relates to its file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sync {
    /// [`Managed::digest`] of the catalog's fields when they last matched the file.
    pub digest: Option<String>,
    /// [`stamp`] of the file holding the XMP at that point.
    pub stamp: Option<String>,
    /// The file changed since, and says something different. Found by [`changed_on_disk`].
    pub file_changed: bool,
    /// Why the last write failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not a file Laika writes to (a sample, or an Apple Photos original).
    CatalogOnly,
    InSync,
    /// The catalog has changes the file doesn't.
    CatalogNewer,
    /// Another app changed the file.
    FileNewer,
    /// Both changed.
    Conflict,
    Failed,
}

/// Where a photo's file is, if Laika may write metadata for it.
pub fn writable_path(photo: &Photo) -> Option<&Path> {
    // The file's XMP belongs to the master; a virtual copy lives in the catalog only.
    if photo.is_virtual_copy() {
        return None;
    }
    match &photo.origin {
        Origin::File { path } => Some(path),
        Origin::Sample(_) | Origin::ApplePhotos { .. } => None,
    }
}

pub fn status(photo: &Photo) -> Status {
    if writable_path(photo).is_none() {
        return Status::CatalogOnly;
    }
    if photo.xmp.error.is_some() {
        return Status::Failed;
    }
    let catalog_newer = photo.xmp.digest.as_deref() != Some(Managed::of(photo).digest().as_str());
    match (catalog_newer, photo.xmp.file_changed) {
        (false, false) => Status::InSync,
        (true, false) => Status::CatalogNewer,
        (false, true) => Status::FileNewer,
        (true, true) => Status::Conflict,
    }
}

/// Where a file's XMP lives.
#[derive(Clone, Debug, PartialEq)]
pub enum Store {
    /// `name.xmp` beside the file.
    Sidecar(PathBuf),
    /// In a JPEG, through ImageIO.
    Jpeg,
    /// In a PNG, through ImageIO (which can't delete, so cleared fields are written empty).
    Png,
    /// In a TIFF or DNG's XMP tag.
    Tiff,
}

pub fn store_for(path: &Path) -> Store {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => Store::Jpeg,
        "png" => Store::Png,
        "tif" | "tiff" | "dng" => Store::Tiff,
        _ => Store::Sidecar(path.with_extension("xmp")),
    }
}

/// Size and modification time of the file holding `path`'s XMP ("none" for a missing sidecar),
/// to notice changes cheaply.
pub fn stamp(path: &Path) -> String {
    let holder = match store_for(path) {
        Store::Sidecar(sidecar) => sidecar,
        _ => path.to_path_buf(),
    };
    match std::fs::metadata(&holder) {
        Ok(m) => {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{modified}:{}", m.len())
        }
        Err(_) => "none".into(),
    }
}

/// Camera RAW files: their white balance is absolute (Kelvin), as Camera Raw writes it.
fn is_raw(as_shot: Option<(f32, f32)>) -> bool {
    as_shot.is_some()
}

fn adobe_white_balance(id: &str) -> &str {
    match id {
        "as-shot" => "As Shot",
        "custom" => "Custom",
        other => WHITE_BALANCE.iter().find(|wb| wb.0 == other).map_or("Custom", |wb| wb.1),
    }
}

/// The Camera Raw names of Laika's sliders (white balance is handled separately).
pub(crate) const CRS_PARAMS: [(Param, &str); 16] = [
    (Param::Exposure, "crs:Exposure2012"),
    (Param::Contrast, "crs:Contrast2012"),
    (Param::Highlights, "crs:Highlights2012"),
    (Param::Shadows, "crs:Shadows2012"),
    (Param::Whites, "crs:Whites2012"),
    (Param::Blacks, "crs:Blacks2012"),
    (Param::CurveHighlights, "crs:ParametricHighlights"),
    (Param::CurveLights, "crs:ParametricLights"),
    (Param::CurveDarks, "crs:ParametricDarks"),
    (Param::CurveShadows, "crs:ParametricShadows"),
    (Param::Texture, "crs:Texture"),
    (Param::Clarity, "crs:Clarity2012"),
    (Param::Dehaze, "crs:Dehaze"),
    (Param::Vibrance, "crs:Vibrance"),
    (Param::Saturation, "crs:Saturation"),
    (Param::Vignette, "crs:PostCropVignetteAmount"),
];

/// Every slider Camera Raw has a name for: the ones above, then the colour mixer and the black
/// & white mix.
pub(crate) fn crs_params() -> impl Iterator<Item = (Param, &'static str)> {
    let mixer = Param::COLOUR_MIX.into_iter().chain(Param::GREY_MIX).filter_map(|param| match param {
        Param::Mix(mix, band) => Some((param, crate::imaging::mixer::crs_path(mix, band))),
        _ => None,
    });
    let grade = Param::GRADE.into_iter().map(|param| match param {
        Param::Grade(zone, part) => (param, crate::imaging::grading::crs_path(zone, part)),
        Param::GradeBlending => (param, crate::imaging::grading::CRS_BLENDING),
        _ => (param, crate::imaging::grading::CRS_BALANCE),
    });
    CRS_PARAMS.into_iter().chain(mixer).chain(grade).chain(CRS_DETAIL).chain(CRS_LENS).chain(CRS_LOOK)
}

/// Camera Raw's names for the vignette's shape, grain and calibration.
const CRS_LOOK: [(Param, &str); 14] = [
    (Param::VignetteMidpoint, "crs:PostCropVignetteMidpoint"),
    (Param::VignetteRoundness, "crs:PostCropVignetteRoundness"),
    (Param::VignetteFeather, "crs:PostCropVignetteFeather"),
    (Param::VignetteHighlights, "crs:PostCropVignetteHighlightContrast"),
    (Param::GrainAmount, "crs:GrainAmount"),
    (Param::GrainSize, "crs:GrainSize"),
    (Param::GrainRoughness, "crs:GrainFrequency"),
    (Param::CalShadowTint, "crs:ShadowTint"),
    (Param::CalRedHue, "crs:RedHue"),
    (Param::CalRedSaturation, "crs:RedSaturation"),
    (Param::CalGreenHue, "crs:GreenHue"),
    (Param::CalGreenSaturation, "crs:GreenSaturation"),
    (Param::CalBlueHue, "crs:BlueHue"),
    (Param::CalBlueSaturation, "crs:BlueSaturation"),
];
pub(crate) const CRS_VIGNETTE_STYLE: &str = "crs:PostCropVignetteStyle";

/// Camera Raw's names for the Lens corrections and Transform sliders.
const CRS_LENS: [(Param, &str); 14] = [
    (Param::LensProfileDistortion, "crs:LensProfileDistortionScale"),
    (Param::LensProfileVignetting, "crs:LensProfileVignettingScale"),
    (Param::LensDistortion, "crs:LensManualDistortionAmount"),
    (Param::LensVignetting, "crs:VignetteAmount"),
    (Param::LensVignettingMidpoint, "crs:VignetteMidpoint"),
    (Param::DefringePurple, "crs:DefringePurpleAmount"),
    (Param::DefringeGreen, "crs:DefringeGreenAmount"),
    (Param::PerspVertical, "crs:PerspectiveVertical"),
    (Param::PerspHorizontal, "crs:PerspectiveHorizontal"),
    (Param::PerspRotate, "crs:PerspectiveRotate"),
    (Param::PerspAspect, "crs:PerspectiveAspect"),
    (Param::PerspScale, "crs:PerspectiveScale"),
    (Param::PerspX, "crs:PerspectiveX"),
    (Param::PerspY, "crs:PerspectiveY"),
];

/// Camera Raw's names for the defringe hue ranges: purple's two ends, then green's.
pub(crate) const CRS_DEFRINGE_HUES: [&str; 4] =
    ["crs:DefringePurpleHueLo", "crs:DefringePurpleHueHi", "crs:DefringeGreenHueLo", "crs:DefringeGreenHueHi"];
pub(crate) const CRS_PROFILE: &str = "crs:LensProfileEnable";
pub(crate) const CRS_REMOVE_CA: &str = "crs:AutoLateralCA";
pub(crate) const CRS_UPRIGHT: &str = "crs:PerspectiveUpright";
pub(crate) const CRS_CONSTRAIN: &str = "crs:CropConstrainToWarp";

/// Camera Raw's names for the Detail panel's sliders.
const CRS_DETAIL: [(Param, &str); 10] = [
    (Param::SharpenAmount, "crs:Sharpness"),
    (Param::SharpenRadius, "crs:SharpenRadius"),
    (Param::SharpenDetail, "crs:SharpenDetail"),
    (Param::SharpenMasking, "crs:SharpenEdgeMasking"),
    (Param::NoiseLuminance, "crs:LuminanceSmoothing"),
    (Param::NoiseLuminanceDetail, "crs:LuminanceNoiseReductionDetail"),
    (Param::NoiseLuminanceContrast, "crs:LuminanceNoiseReductionContrast"),
    (Param::NoiseColor, "crs:ColorNoiseReduction"),
    (Param::NoiseColorDetail, "crs:ColorNoiseReductionDetail"),
    (Param::NoiseColorSmoothness, "crs:ColorNoiseReductionSmoothness"),
];

fn signed(v: f32) -> String {
    let v = v.round() as i32;
    if v > 0 { format!("+{v}") } else { v.to_string() }
}

fn number(text: Option<String>) -> Option<f32> {
    text?.trim().trim_start_matches('+').parse::<f32>().ok().filter(|v| v.is_finite())
}

#[cfg(target_os = "macos")]
pub use io::*;

#[cfg(target_os = "macos")]
mod io {
    use super::*;
    use crate::imaging::tiff_xmp;
    use crate::imaging::xmp::{self, Xmp};

    /// Set `m` on `target`. `current` is the packet as it is now (the same tree as `target` for
    /// sidecars and DNG; the file's metadata when `target` is a JPEG delta).
    pub(super) fn apply(current: &Xmp, target: &mut Xmp, m: &Managed, as_shot: Option<(f32, f32)>) {
        target.set("xmp:Rating", &m.rating.to_string());
        if !m.label.is_empty() {
            target.set("xmp:Label", &m.label);
        } else if current.contains("xmp:Label") {
            target.clear_value("xmp:Label");
        }
        if m.keywords.is_empty() {
            if current.contains("dc:subject") {
                target.clear_bag("dc:subject");
            }
        } else {
            target.set_bag("dc:subject", &m.keywords);
        }
        // Lightroom reads keywords from lr:hierarchicalSubject when it's there, so keep it in
        // step: drop entries whose keyword is gone, add new keywords at the top level.
        if let Some(hierarchy) = current.list("lr:hierarchicalSubject") {
            let leaf = |entry: &String| entry.rsplit('|').next().unwrap_or(entry).to_string();
            let mut kept: Vec<String> = hierarchy.iter().filter(|e| m.keywords.contains(&leaf(e))).cloned().collect();
            for keyword in &m.keywords {
                if !kept.iter().any(|e| leaf(e) == *keyword) {
                    kept.push(keyword.clone());
                }
            }
            if kept.is_empty() {
                target.clear_bag("lr:hierarchicalSubject");
            } else if kept != hierarchy {
                target.set_bag("lr:hierarchicalSubject", &kept);
            }
        }
        for (path, value) in [("dc:title", &m.title), ("dc:description", &m.caption)] {
            if value.is_empty() {
                if current.contains(path) {
                    target.clear_text(path);
                }
            } else {
                target.set_text(path, value);
            }
        }
        // Develop settings. An unedited photo only gets them if the file already had some, so
        // a rating change doesn't stamp Camera Raw settings on every JPEG.
        let has_settings = current.contains("crs:HasSettings") || current.contains("crs:Exposure2012");
        if m.settings.is_default() && !has_settings {
            return;
        }
        let s = &m.settings;
        // Keep whatever process version the file has (Lightroom writes its newest); a packet
        // without one gets Process Version 5, which the 2012 slider names belong to.
        if !current.contains("crs:ProcessVersion") {
            target.set("crs:ProcessVersion", "11.0");
        }
        target.set("crs:HasSettings", "True");
        // "Not yet applied to the pixels": without it Lightroom takes the settings in a JPEG or
        // TIFF as already baked in and ignores them. (A file Lightroom exported says True.)
        target.set("crs:AlreadyApplied", "False");
        let mut photo_wb = white_balance_id(as_shot, s);
        if is_raw(as_shot) {
            let (kelvin, tint) = as_shot.unwrap_or(DEFAULT_WHITE);
            target.set("crs:WhiteBalance", adobe_white_balance(photo_wb));
            // As Shot leaves the numbers to each app's own reading of the camera's white; Apple's
            // estimate isn't Camera Raw's.
            if photo_wb != "as-shot" {
                target.set("crs:Temperature", &format!("{:.0}", target_kelvin(kelvin, s.get(Param::Temp))));
                target.set("crs:Tint", &signed(tint + s.get(Param::Tint)));
            }
        } else {
            if photo_wb != "as-shot" {
                photo_wb = "custom";
            }
            target.set("crs:WhiteBalance", adobe_white_balance(photo_wb));
            target.set("crs:IncrementalTemperature", &signed(s.get(Param::Temp)));
            target.set("crs:IncrementalTint", &signed(s.get(Param::Tint)));
        }
        for (param, path) in crs_params() {
            let v = s.get(param);
            let text = if param == Param::Exposure {
                if v.abs() < 0.005 { "0.00".to_string() } else { format!("{v:+.2}") }
            } else if param == Param::SharpenRadius {
                // Camera Raw writes the radius signed, to a tenth of a pixel.
                format!("{v:+.1}")
            } else if param == Param::PerspRotate {
                if v.abs() < 0.05 { "0.0".to_string() } else { format!("{v:+.1}") }
            } else if param.bipolar() {
                signed(v)
            } else {
                // A hue, a saturation or Blending: Camera Raw writes these without a sign.
                (v.round() as i32).to_string()
            };
            target.set(path, &text);
        }
        target.set("crs:ConvertToGrayscale", if s.bw { "True" } else { "False" });
        // The tone curve, as Camera Raw's process version 2012 names it.
        for (path, split) in SPLIT_PATHS.iter().zip(s.curve.splits()) {
            target.set(path, &format!("{split:.0}"));
        }
        target.set("crs:ToneCurveName2012", s.curve.point_curve_name());
        for channel in Channel::ALL {
            target.set_seq(channel.crs_path(), &s.curve.point(channel).to_xmp());
        }
        // The vignette's style, as Camera Raw numbers it. The profile is Laika's own:
        // Camera Raw's profiles are Adobe's, and neither app has the other's.
        target.set(CRS_VIGNETTE_STYLE, &s.effects.style.crs().to_string());
        if s.profile == crate::imaging::profile::DEFAULT {
            for path in [xmp::laika::PROFILE, xmp::laika::PROFILE_AMOUNT] {
                if current.contains(path) {
                    target.clear_value(path);
                }
            }
        } else {
            target.set(xmp::laika::PROFILE, s.profile);
            target.set(xmp::laika::PROFILE_AMOUNT, &format!("{:.0}", s.get(Param::ProfileAmount)));
        }
        // Lens corrections and the transform: Camera Raw's switches, then what it has no field
        // for (a lens chosen by hand, what Upright worked out and its guides).
        let flag = |on: bool| if on { "1" } else { "0" };
        target.set(CRS_PROFILE, flag(s.lens.profile));
        target.set(CRS_REMOVE_CA, flag(s.lens.remove_ca));
        let hues = [s.lens.purple_hue.0, s.lens.purple_hue.1, s.lens.green_hue.0, s.lens.green_hue.1];
        for (path, hue) in CRS_DEFRINGE_HUES.iter().zip(hues) {
            target.set(path, &format!("{hue:.0}"));
        }
        target.set(CRS_UPRIGHT, &s.transform.upright.crs().to_string());
        target.set(CRS_CONSTRAIN, flag(s.transform.constrain));
        let chosen = crate::imaging::lens::database().and_then(|db| db.lens_by_id(s.lens.lens)).filter(|_| s.lens.lens != 0);
        match chosen {
            Some(lens) => {
                target.set(xmp::laika::LENS_MAKER, &lens.maker);
                target.set(xmp::laika::LENS_MODEL, &lens.model);
            }
            None => {
                for path in [xmp::laika::LENS_MAKER, xmp::laika::LENS_MODEL] {
                    if current.contains(path) {
                        target.clear_value(path);
                    }
                }
            }
        }
        let r = s.transform.rectify;
        if r.is_none() {
            if current.contains(xmp::laika::UPRIGHT) {
                target.clear_value(xmp::laika::UPRIGHT);
            }
        } else {
            target.set(xmp::laika::UPRIGHT, &format!("{:.4} {:.4} {:.4} {:.5}", r.pitch, r.yaw, r.roll, r.focal));
        }
        if s.transform.guides().is_empty() {
            if current.contains(xmp::laika::UPRIGHT_GUIDES) {
                target.clear_value(xmp::laika::UPRIGHT_GUIDES);
            }
        } else {
            let lines: Vec<String> =
                s.transform.guides().iter().map(|g| g.iter().map(|v| format!("{v:.5}")).collect::<Vec<_>>().join(" ")).collect();
            target.set(xmp::laika::UPRIGHT_GUIDES, &lines.join("; "));
        }
        let crop = s.crop;
        if crop.is_full() {
            target.set("crs:HasCrop", "False");
        } else {
            let (l, t, r, b) = to_lightroom_crop(&crop, m.aspect);
            for (path, v) in [("crs:CropLeft", l), ("crs:CropTop", t), ("crs:CropRight", r), ("crs:CropBottom", b)] {
                target.set(path, &format!("{v:.6}"));
            }
            target.set("crs:CropAngle", &format!("{:.4}", crop.angle));
            target.set("crs:HasCrop", "True");
        }
    }

    /// Lightroom keeps a crop as a rectangle on the original, before straightening, turned by
    /// `CropAngle` about its own centre. Ours is upright on the straightened photo; the two meet
    /// at the rectangle's centre and size.
    fn to_lightroom_crop(crop: &crate::imaging::Crop, aspect: f32) -> (f32, f32, f32, f32) {
        let (w, h) = (aspect, 1.0);
        let centre = ((crop.left + crop.right) / 2.0 * w, (crop.top + crop.bottom) / 2.0 * h);
        let (qx, qy) = crate::imaging::geometry::Warp::plain(w, h).to_photo_at(centre.0, centre.1, crop.angle);
        let (hw, hh) = (crop.width() * w / 2.0, crop.height() * h / 2.0);
        ((qx - hw) / w, (qy - hh) / h, (qx + hw) / w, (qy + hh) / h)
    }

    fn from_lightroom_crop(l: f32, t: f32, r: f32, b: f32, angle: f32, aspect: f32) -> crate::imaging::Crop {
        let (w, h) = (aspect, 1.0);
        let (qx, qy) = ((l + r) / 2.0 * w, (t + b) / 2.0 * h);
        let (px, py) = crate::imaging::geometry::Warp::plain(w, h).to_canvas(qx, qy, angle);
        let (hw, hh) = ((r - l) / 2.0, (b - t) / 2.0);
        crate::imaging::Crop { left: px / w - hw, top: py / h - hh, right: px / w + hw, bottom: py / h + hh, angle }
    }

    /// The managed fields a packet holds. Missing ones read as empty or default, as Lightroom's
    /// Read Metadata from File treats them.
    pub fn extract(doc: &Xmp, as_shot: Option<(f32, f32)>, aspect: f32) -> Managed {
        let rating = number(doc.get("xmp:Rating")).map_or(0, |r| r.round().clamp(0.0, 5.0) as u8);
        let mut keywords = doc.list("dc:subject").unwrap_or_default();
        if keywords.is_empty() {
            keywords = doc
                .list("lr:hierarchicalSubject")
                .unwrap_or_default()
                .iter()
                .map(|e| e.rsplit('|').next().unwrap_or(e).to_string())
                .collect();
        }
        let mut seen = std::collections::HashSet::new();
        keywords.retain(|k| !k.trim().is_empty() && seen.insert(k.clone()));
        let mut settings = Settings::default();
        // Settings marked as already applied describe how the pixels were made (an export from
        // Lightroom, say): applying them again would develop the photo twice.
        if doc.get("crs:AlreadyApplied").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
            return Managed {
                rating,
                label: doc.get("xmp:Label").map(|l| l.trim().to_string()).unwrap_or_default(),
                keywords,
                title: doc.get("dc:title").unwrap_or_default(),
                caption: doc.get("dc:description").unwrap_or_default(),
                settings,
                aspect,
            };
        }
        for (param, path) in crs_params() {
            if let Some(v) = number(doc.get(path)) {
                let step = 10f32.powi(param.decimals() as i32);
                settings.set(param, (v * step).round() / step);
            }
        }
        settings.bw = doc.get("crs:ConvertToGrayscale").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let splits = SPLIT_PATHS.map(|path| number(doc.get(path)));
        if let [Some(a), Some(b), Some(c)] = splits {
            settings.curve.set_splits([a, b, c]);
        }
        for channel in Channel::ALL {
            if let Some(curve) = doc.list(channel.crs_path()).and_then(|items| PointCurve::from_xmp(&items)) {
                *settings.curve.point_mut(channel) = curve;
            }
        }
        if let Some(style) = number(doc.get(CRS_VIGNETTE_STYLE)).and_then(|n| crate::imaging::effects::VignetteStyle::from_crs(n as u8)) {
            settings.effects.style = style;
        }
        if let Some(id) = doc.get(xmp::laika::PROFILE) {
            settings.profile = crate::imaging::profile::known(id.trim());
            if let Some(amount) = number(doc.get(xmp::laika::PROFILE_AMOUNT)) {
                settings.set(Param::ProfileAmount, amount.round());
            }
        }
        let flag = |path: &str| doc.get(path).is_some_and(|v| v.trim() == "1" || v.eq_ignore_ascii_case("true"));
        settings.lens.profile = flag(CRS_PROFILE);
        settings.lens.remove_ca = flag(CRS_REMOVE_CA);
        let hue = |i: usize, rest: f32| number(doc.get(CRS_DEFRINGE_HUES[i])).map_or(rest, |v| v.clamp(0.0, 100.0));
        settings.lens.purple_hue = (hue(0, settings.lens.purple_hue.0), hue(1, settings.lens.purple_hue.1));
        settings.lens.green_hue = (hue(2, settings.lens.green_hue.0), hue(3, settings.lens.green_hue.1));
        settings.transform.constrain = flag(CRS_CONSTRAIN);
        if let (Some(maker), Some(model)) = (doc.get(xmp::laika::LENS_MAKER), doc.get(xmp::laika::LENS_MODEL))
            && let Some(lens) = crate::imaging::lens::database().and_then(|db| db.lenses().iter().find(|l| l.maker == maker && l.model == model))
        {
            settings.lens.lens = lens.id();
        }
        // Upright only as Laika worked it out: Camera Raw's own transform is in terms
        // this pipeline can't use, and working it out again needs the pixels.
        let numbers = |text: &str| text.split_whitespace().filter_map(|n| n.parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Vec<_>>();
        if let Some(found) = doc.get(xmp::laika::UPRIGHT).map(|text| numbers(&text))
            && let [pitch, yaw, roll, focal] = found[..]
            && focal > 0.0
            && let Some(mode) = number(doc.get(CRS_UPRIGHT)).and_then(|n| crate::imaging::lens::UprightMode::from_crs(n as u8))
        {
            settings.transform.upright = mode;
            settings.transform.rectify = crate::imaging::lens::Rectify { pitch, yaw, roll, focal };
            if let Some(text) = doc.get(xmp::laika::UPRIGHT_GUIDES) {
                let guides: Vec<[f32; 4]> = text.split(';').filter_map(|line| <[f32; 4]>::try_from(numbers(line)).ok()).collect();
                settings.transform.set_guides(&guides);
            }
        }
        if doc.get("crs:HasCrop").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
            let value = |path: &str, default: f32| number(doc.get(path)).unwrap_or(default);
            let (l, t, r, b) = (value("crs:CropLeft", 0.0), value("crs:CropTop", 0.0), value("crs:CropRight", 1.0), value("crs:CropBottom", 1.0));
            if r > l && b > t {
                settings.crop = from_lightroom_crop(l, t, r, b, value("crs:CropAngle", 0.0), aspect);
            }
        }
        let wb = doc.get("crs:WhiteBalance").unwrap_or_default();
        if is_raw(as_shot) && wb != "As Shot" {
            let (kelvin, as_tint) = as_shot.unwrap_or(DEFAULT_WHITE);
            // A named preset means the preset's exact white; otherwise the numbers, rounded to
            // whole slider steps.
            if let Some(p) = WHITE_BALANCE.iter().find(|p| p.1 == wb) {
                settings.set(Param::Temp, temp_offset(kelvin, p.2));
                settings.set(Param::Tint, p.3 - as_tint);
            } else if let Some(k) = number(doc.get("crs:Temperature")) {
                let tint = number(doc.get("crs:Tint")).unwrap_or(as_tint);
                settings.set(Param::Temp, temp_offset(kelvin, k).round());
                settings.set(Param::Tint, (tint - as_tint).round());
            }
        } else if !is_raw(as_shot) && wb != "As Shot" {
            settings.set(Param::Temp, number(doc.get("crs:IncrementalTemperature")).unwrap_or(0.0).round());
            settings.set(Param::Tint, number(doc.get("crs:IncrementalTint")).unwrap_or(0.0).round());
        }
        Managed {
            rating,
            label: doc.get("xmp:Label").map(|l| l.trim().to_string()).unwrap_or_default(),
            keywords,
            title: doc.get("dc:title").unwrap_or_default(),
            caption: doc.get("dc:description").unwrap_or_default(),
            settings,
            aspect,
        }
    }

    fn read_sidecar(sidecar: &Path) -> Result<Option<Xmp>, String> {
        match std::fs::read(sidecar) {
            Ok(bytes) => Xmp::parse(&bytes).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The XMP Laika reads for a file: its sidecar if it has one, otherwise what's in the
    /// file (its XMP packet plus IPTC and EXIF, which ImageIO maps into XMP).
    pub fn read_packet(path: &Path) -> Result<Xmp, String> {
        if let Store::Sidecar(sidecar) = store_for(path)
            && let Some(doc) = read_sidecar(&sidecar)?
        {
            return Ok(doc);
        }
        if !path.exists() {
            return Err("the file is missing".into());
        }
        Ok(xmp::read_embedded(path).unwrap_or_default())
    }

    /// Read the managed fields from a photo's file, with the stamp to record.
    pub fn read(path: &Path, as_shot: Option<(f32, f32)>) -> Result<(Managed, String), String> {
        let doc = read_packet(path)?;
        // The original's shape, to read a crop in Lightroom's terms.
        let aspect = crate::imaging::macos::dimensions(path).map_or(1.5, |(w, h)| w as f32 / h.max(1) as f32);
        Ok((extract(&doc, as_shot, aspect), stamp(path)))
    }

    /// Write `m` into a photo's XMP, keeping everything else in the packet, then read it back
    /// to check it landed. Returns the new stamp.
    pub fn write(path: &Path, m: &Managed, as_shot: Option<(f32, f32)>) -> Result<String, String> {
        if !path.exists() {
            return Err("the file is missing".into());
        }
        // Convert the crop with the file's own shape, as reading it back will.
        let file_aspect = crate::imaging::macos::dimensions(path).map(|(w, h)| w as f32 / h.max(1) as f32);
        let with_aspect = Managed { aspect: file_aspect.unwrap_or(m.aspect), ..m.clone() };
        let m = &with_aspect;
        match store_for(path) {
            Store::Sidecar(sidecar) => {
                let current = read_sidecar(&sidecar)?.unwrap_or_default();
                let mut target = current.clone();
                apply(&current, &mut target, m, as_shot);
                write_atomically(&sidecar, &target.serialize())?;
            }
            store @ (Store::Jpeg | Store::Png) => {
                let current = xmp::read_embedded(path).unwrap_or_default();
                let mut target = if store == Store::Png { Xmp::delta_blank() } else { Xmp::delta() };
                apply(&current, &mut target, m, as_shot);
                xmp::embed(path, &target)?;
            }
            Store::Tiff => {
                let current = match tiff_xmp::read(path)? {
                    Some(packet) => Xmp::parse(&packet)?,
                    None => Xmp::new(),
                };
                let mut target = current.clone();
                apply(&current, &mut target, m, as_shot);
                tiff_xmp::write(path, &target.serialize())?;
            }
        }
        let (back, stamp) = read(path, as_shot)?;
        if !back.same_as(m) {
            return Err("the file didn't keep the new metadata".into());
        }
        Ok(stamp)
    }

    fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let name = path.file_name().ok_or("bad path")?.to_string_lossy();
        let temp = path.with_file_name(format!(".{name}.laika-partial"));
        let result = (|| {
            let mut file = std::fs::File::create(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            std::fs::rename(&temp, path)
        })();
        result.map_err(|e| {
            std::fs::remove_file(&temp).ok();
            e.to_string()
        })
    }
}

#[cfg(not(target_os = "macos"))]
pub fn read(_: &Path, _: Option<(f32, f32)>) -> Result<(Managed, String), String> {
    Err("reading XMP needs macOS".into())
}

#[cfg(not(target_os = "macos"))]
pub fn write(_: &Path, _: &Managed, _: Option<(f32, f32)>) -> Result<String, String> {
    Err("writing XMP needs macOS".into())
}

/// A photo's XMP as it is now, if its file changed since the last sync (`None` when the stamp is
/// the same). The caller compares it with the catalog.
pub fn changed_on_disk(path: &Path, sync: &Sync, as_shot: Option<(f32, f32)>) -> Result<Option<(Managed, String)>, String> {
    if sync.stamp.as_deref() == Some(stamp(path).as_str()) {
        return Ok(None);
    }
    read(path, as_shot).map(Some)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::imaging::grading::{Part, Zone};
    use crate::imaging::mixer::{Band, Mix};
    use crate::imaging::xmp::Xmp;

    /// Masks are the catalog's alone: they don't make a photo differ from its file, they
    /// survive a read of the file's settings, and the digests stored before there were masks
    /// still match.
    #[test]
    fn masks_are_no_part_of_what_is_compared_with_the_file() {
        use crate::imaging::masks::{Blend, Component, Mask, MaskSet, Masks, Shape};
        let plain = Managed { aspect: 1.5, ..Default::default() };
        // What a catalog made before masks stored for a photo as imported.
        assert_eq!(plain.digest(), "e09f7b429955c7aba1d3c027");
        let component = Component { shape: Shape::Linear { from: [0.5, 0.1], to: [0.5, 0.5] }, blend: Blend::Add, invert: false };
        let masks = MaskSet::of(Masks { masks: vec![Mask { name: "Sky".into(), on: true, invert: false, components: vec![component], adjust: Default::default() }] });
        let mut masked = plain.clone();
        masked.settings.masks = masks;
        assert_eq!(masked.digest(), plain.digest());

        let mut photo = crate::catalog::Catalog::sample().photo(0).clone();
        photo.settings.masks = masks;
        let mut read = Managed::of(&photo);
        read.settings.masks = MaskSet::NONE;
        read.settings.set(Param::Exposure, 1.25);
        read.apply_to(&mut photo);
        assert_eq!((photo.settings.get(Param::Exposure), photo.settings.masks), (1.25, masks), "the file's settings, the photo's masks");
    }

    fn sample(as_shot: Option<(f32, f32)>) -> Managed {
        let mut settings = Settings::default().with(&[
            (Param::Exposure, 0.65),
            (Param::Contrast, 12.0),
            (Param::Shadows, -30.0),
            (Param::Temp, 10.0),
            (Param::Tint, -4.0),
            (Param::Vignette, -20.0),
            (Param::CurveLights, 24.0),
            (Param::CurveShadows, -15.0),
            (Param::Mix(Mix::Hue, Band::Orange), -8.0),
            (Param::Mix(Mix::Saturation, Band::Green), 22.0),
            (Param::Mix(Mix::Luminance, Band::Blue), -31.0),
            (Param::Mix(Mix::Grey, Band::Red), 17.0),
            (Param::Grade(Zone::Shadows, Part::Hue), 224.0),
            (Param::Grade(Zone::Shadows, Part::Saturation), 28.0),
            (Param::Grade(Zone::Midtones, Part::Luminance), -12.0),
            (Param::Grade(Zone::Highlights, Part::Hue), 41.0),
            (Param::Grade(Zone::Highlights, Part::Saturation), 19.0),
            (Param::Grade(Zone::Global, Part::Saturation), 6.0),
            (Param::GradeBlending, 65.0),
            (Param::GradeBalance, 15.0),
            (Param::SharpenAmount, 55.0),
            (Param::SharpenRadius, 1.4),
            (Param::SharpenMasking, 30.0),
            (Param::NoiseLuminance, 20.0),
            (Param::NoiseColor, 25.0),
            (Param::LensProfileDistortion, 120.0),
            (Param::LensDistortion, -14.0),
            (Param::LensVignetting, 22.0),
            (Param::LensVignettingMidpoint, 35.0),
            (Param::DefringePurple, 7.0),
            (Param::PerspVertical, -18.0),
            (Param::PerspRotate, 1.3),
            (Param::PerspScale, 94.0),
            (Param::PerspX, -6.0),
            (Param::ProfileAmount, 130.0),
            (Param::VignetteMidpoint, 30.0),
            (Param::VignetteRoundness, -40.0),
            (Param::VignetteHighlights, 25.0),
            (Param::GrainAmount, 28.0),
            (Param::GrainSize, 40.0),
            (Param::CalShadowTint, -12.0),
            (Param::CalGreenSaturation, 22.0),
        ]);
        settings.profile = "faded-film";
        settings.effects.style = crate::imaging::effects::VignetteStyle::ColorPriority;
        settings.lens.profile = true;
        settings.lens.remove_ca = true;
        settings.lens.purple_hue = (25.0, 75.0);
        settings.transform.upright = crate::imaging::lens::UprightMode::Vertical;
        settings.transform.rectify = crate::imaging::lens::Rectify { pitch: 6.25, yaw: 0.0, roll: -0.5, focal: 1.25 };
        settings.transform.set_guides(&[[-0.4, -0.5, -0.35, 0.5], [0.4, -0.5, 0.33, 0.5]]);
        settings.transform.constrain = true;
        settings.bw = true;
        settings.curve.set_split(2, 82.0);
        *settings.curve.point_mut(Channel::Rgb) = PointCurve::from_points(&[(0, 12), (90, 80), (255, 240)]);
        *settings.curve.point_mut(Channel::Blue) = PointCurve::MEDIUM_CONTRAST;
        settings.crop = crate::imaging::Crop { left: 0.12, top: 0.08, right: 0.9, bottom: 0.85, angle: 2.5 }.fit(&crate::imaging::geometry::Warp::plain(1.5, 1.0));
        let _ = as_shot;
        Managed {
            rating: 4,
            label: "Green".into(),
            keywords: vec!["harbour".into(), "night".into()],
            title: "Harbour at dusk".into(),
            caption: "Long exposure from the pier".into(),
            settings,
            aspect: 1.5,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-meta-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fields_round_trip_through_camera_raw_names() {
        for as_shot in [None, Some((4880.0, 12.0))] {
            let m = sample(as_shot);
            let current = Xmp::new();
            let mut doc = Xmp::new();
            apply(&current, &mut doc, &m, as_shot);
            let text = String::from_utf8(doc.serialize()).unwrap();
            for needle in ["crs:Exposure2012>+0.65", "crs:Shadows2012>-30", "crs:ConvertToGrayscale>True", "xmp:Rating>4"] {
                assert!(text.contains(needle), "{needle} in\n{text}");
            }
            if as_shot.is_some() {
                assert!(text.contains("crs:WhiteBalance>Custom") && text.contains("crs:Tint>+8"), "{text}");
            } else {
                assert!(text.contains("crs:IncrementalTemperature>+10"), "{text}");
            }
            assert!(extract(&doc, as_shot, m.aspect).same_as(&m));
        }
    }

    #[test]
    fn presets_and_as_shot_use_lightroom_names() {
        let as_shot = Some((4880.0, 12.0));
        let mut photo = Managed::default();
        photo.settings.set(Param::Temp, temp_offset(4880.0, 2850.0));
        photo.settings.set(Param::Tint, -12.0);
        let mut doc = Xmp::new();
        apply(&Xmp::new(), &mut doc, &photo, as_shot);
        assert_eq!(doc.get("crs:WhiteBalance").as_deref(), Some("Tungsten"));
        assert_eq!(doc.get("crs:Temperature").as_deref(), Some("2850"));
        // A Lightroom sidecar that says As Shot reads as no white balance change.
        let mut lr = Xmp::new();
        lr.set("crs:WhiteBalance", "As Shot");
        lr.set("crs:Temperature", "4900");
        let m = extract(&lr, as_shot, 1.5);
        assert_eq!((m.settings.get(Param::Temp), m.settings.get(Param::Tint)), (0.0, 0.0));
    }

    /// A tone curve as Lightroom writes it reads into the photo's curve; the panel switch,
    /// which no file carries, is left as the photo has it.
    #[test]
    fn a_lightroom_tone_curve_reads_and_the_switch_stays() {
        let mut doc = Xmp::parse(crate::imaging::xmp::tests::LIGHTROOM_SIDECAR.as_bytes()).unwrap();
        for (path, value) in [
            ("crs:ParametricDarks", "-12"),
            ("crs:ParametricHighlights", "+30"),
            ("crs:ParametricShadowSplit", "20"),
            ("crs:ParametricMidtoneSplit", "45"),
            ("crs:ParametricHighlightSplit", "80"),
        ] {
            doc.set(path, value);
        }
        doc.set_seq("crs:ToneCurvePV2012Green", &["0, 10".into(), "255, 245".into()]);
        let m = extract(&doc, None, 1.5);
        let curve = m.settings.curve;
        assert_eq!(curve.point(Channel::Rgb).points(), [(0, 0), (128, 140), (255, 255)]);
        assert_eq!(curve.point(Channel::Green).points(), [(0, 10), (255, 245)]);
        assert!(curve.point(Channel::Red).is_linear());
        assert_eq!(curve.splits(), [20.0, 45.0, 80.0]);
        assert_eq!((m.settings.get(Param::CurveDarks), m.settings.get(Param::CurveHighlights)), (-12.0, 30.0));
        // Written back, it is what was read.
        let mut out = Xmp::new();
        apply(&Xmp::new(), &mut out, &m, None);
        assert!(extract(&out, None, 1.5).same_as(&m));
        assert_eq!(out.list("crs:ToneCurvePV2012").unwrap(), ["0, 0", "128, 140", "255, 255"]);
        // A photo with the panel off keeps it off through a read, and still counts as in step.
        let mut catalog = crate::catalog::Catalog::sample();
        let photo = catalog.photo_mut(0);
        photo.settings.curve.enabled = false;
        m.apply_to(photo);
        assert!(!photo.settings.curve.enabled);
        assert_eq!(photo.settings.curve.point(Channel::Rgb).points().len(), 3);
        assert!(Managed::of(photo).same_as(&m));
    }

    /// Lightroom only applies settings embedded in a JPEG or TIFF when they are marked as not
    /// yet applied, so Laika writes that; and settings marked as already applied (a
    /// Lightroom export) are how the pixels were made, not edits to make again.
    #[test]
    fn settings_are_marked_not_applied_and_baked_ones_are_left_alone() {
        let mut out = Xmp::new();
        apply(&Xmp::new(), &mut out, &sample(None), None);
        assert_eq!(out.get("crs:AlreadyApplied").as_deref(), Some("False"));
        assert!(extract(&out, None, 1.5).same_as(&sample(None)));
        // The same packet as Lightroom writes it into an export: metadata reads, settings don't.
        out.set("crs:AlreadyApplied", "True");
        let baked = extract(&out, None, 1.5);
        assert!(baked.settings.is_default(), "{:?}", baked.settings);
        assert_eq!((baked.rating, baked.title.as_str(), baked.keywords.len()), (4, "Harbour at dusk", 2));
    }

    #[test]
    fn keyword_changes_keep_lightroom_hierarchy_in_step() {
        let mut current = Xmp::new();
        current.set_bag("dc:subject", &["harbour".into(), "dusk".into(), "Places".into()]);
        current.set_bag("lr:hierarchicalSubject", &["Places|harbour".into(), "dusk".into()]);
        let mut target = current.clone();
        let m = Managed { keywords: vec!["harbour".into(), "boats".into()], ..Managed::default() };
        apply(&current, &mut target, &m, None);
        assert_eq!(target.list("dc:subject").unwrap(), ["harbour", "boats"]);
        assert_eq!(target.list("lr:hierarchicalSubject").unwrap(), ["Places|harbour", "boats"]);
    }

    #[test]
    fn unedited_photos_get_no_develop_settings() {
        let mut doc = Xmp::new();
        apply(&Xmp::new(), &mut doc, &Managed { rating: 2, ..Managed::default() }, None);
        assert!(!doc.contains("crs:HasSettings"));
        assert_eq!(doc.get("xmp:Rating").as_deref(), Some("2"));
    }

    /// Each store: a JPEG, a PNG and a TIFF are written in place, a HEIC gets a sidecar, and an
    /// existing sidecar keeps the properties Laika doesn't manage.
    #[test]
    fn writes_each_store_and_keeps_foreign_fields() {
        let dir = temp_dir("stores");
        let img = image::RgbImage::from_fn(32, 24, |x, y| image::Rgb([(x * 7) as u8, (y * 9) as u8, 60]));
        let jpeg = dir.join("a.jpg");
        img.save(&jpeg).unwrap();
        let png = dir.join("b.png");
        img.save(&png).unwrap();
        let sips = |format: &str, out: &Path| {
            let status = std::process::Command::new("sips").args(["-s", "format", format]).arg(&jpeg).arg("--out").arg(out).output();
            assert!(status.unwrap().status.success());
        };
        let tiff = dir.join("c.tif");
        sips("tiff", &tiff);
        let heic = dir.join("d.heic");
        sips("heic", &heic);
        std::fs::write(dir.join("d.xmp"), crate::imaging::xmp::tests::LIGHTROOM_SIDECAR).unwrap();
        let m = sample(None);
        for path in [&jpeg, &png, &tiff, &heic] {
            let before = crate::imaging::macos::decode(path, None).unwrap().rgb;
            let stamp = write(path, &m, None).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(stamp, super::stamp(path));
            let (back, _) = read(path, None).unwrap();
            assert!(back.same_as(&m), "{}: {back:?}", path.display());
            assert_eq!(crate::imaging::macos::decode(path, None).unwrap().rgb, before, "{}", path.display());
            // A second write with fewer fields removes what was cleared.
            let cleared = Managed { title: String::new(), keywords: vec![], label: String::new(), ..m.clone() };
            write(path, &cleared, None).unwrap();
            assert!(read(path, None).unwrap().0.same_as(&cleared), "{}", path.display());
        }
        assert!(!dir.join("b.xmp").exists(), "PNG is written in place");
        let sidecar = std::fs::read_to_string(dir.join("d.xmp")).unwrap();
        for needle in ["foo:Unknown", "Adobe Color"] {
            assert!(sidecar.contains(needle), "sidecar lost {needle}");
        }
        // The tone curve is Laika's now: the sidecar's own (0,0 128,140 255,255) is replaced
        // by the photo's, in Camera Raw's terms.
        assert!(!sidecar.contains("128, 140") && sidecar.contains("90, 80"), "{sidecar}");
        let doc = Xmp::parse(sidecar.as_bytes()).unwrap();
        assert_eq!(doc.list("crs:ToneCurvePV2012").unwrap(), ["0, 12", "90, 80", "255, 240"]);
        assert_eq!(doc.list("crs:ToneCurvePV2012Red").unwrap(), ["0, 0", "255, 255"]);
        assert_eq!(doc.list("crs:ToneCurvePV2012Blue").unwrap().len(), 6);
        assert_eq!(doc.get("crs:ToneCurveName2012").as_deref(), Some("Custom"));
        assert_eq!(doc.get("crs:ParametricLights").as_deref(), Some("+24"));
        assert_eq!(doc.get("crs:ParametricHighlightSplit").as_deref(), Some("82"));
        // The colour mixer and the black & white mix, under Camera Raw's names.
        assert_eq!(doc.get("crs:LuminanceAdjustmentBlue").as_deref(), Some("-31"));
        assert_eq!(doc.get("crs:HueAdjustmentOrange").as_deref(), Some("-8"));
        assert_eq!(doc.get("crs:SaturationAdjustmentGreen").as_deref(), Some("+22"));
        assert_eq!(doc.get("crs:GrayMixerRed").as_deref(), Some("+17"));
        assert_eq!(doc.get("crs:GrayMixerBlue").as_deref(), Some("0"));
        // The Detail panel: the sidecar's own Sharpness of 40 gives way to the photo's 55, the
        // radius keeps its tenth, and the sliders left alone go out at their resting values.
        for (path, value) in [
            ("crs:Sharpness", "55"),
            ("crs:SharpenRadius", "+1.4"),
            ("crs:SharpenDetail", "25"),
            ("crs:SharpenEdgeMasking", "30"),
            ("crs:LuminanceSmoothing", "20"),
            ("crs:LuminanceNoiseReductionDetail", "50"),
            ("crs:ColorNoiseReduction", "25"),
            ("crs:ColorNoiseReductionSmoothness", "50"),
        ] {
            assert_eq!(doc.get(path).as_deref(), Some(value), "{path}");
        }
        // Colour grading: the shadows' and highlights' colour and Balance under Split Toning's
        // names, the rest under Color Grading's; hues and saturations carry no sign.
        for (path, value) in [
            ("crs:SplitToningShadowHue", "224"),
            ("crs:SplitToningShadowSaturation", "28"),
            ("crs:SplitToningHighlightHue", "41"),
            ("crs:SplitToningHighlightSaturation", "19"),
            ("crs:SplitToningBalance", "+15"),
            ("crs:ColorGradeMidtoneHue", "0"),
            ("crs:ColorGradeMidtoneSat", "0"),
            ("crs:ColorGradeMidtoneLum", "-12"),
            ("crs:ColorGradeShadowLum", "0"),
            ("crs:ColorGradeGlobalSat", "6"),
            ("crs:ColorGradeBlending", "65"),
        ] {
            assert_eq!(doc.get(path).as_deref(), Some(value), "{path}");
        }
        assert!(!sidecar.contains("Places|harbour"), "hierarchy follows keyword removal");
        assert!(!sidecar.contains("xmp:Label"), "a cleared label is removed");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A camera DNG from `$RAW_SAMPLES`: the XMP goes into the DNG, which still decodes, and the
    /// camera's EXIF is untouched.
    #[test]
    #[ignore]
    fn writes_into_a_camera_dng() {
        let samples = PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let dir = temp_dir("dng");
        let path = dir.join("pentax.dng");
        std::fs::copy(samples.join("pentax.dng"), &path).unwrap();
        let exif = crate::imaging::macos::camera_info(&path);
        let as_shot = crate::imaging::raw::as_shot(&path);
        let m = sample(as_shot);
        write(&path, &m, as_shot).unwrap();
        assert!(read(&path, as_shot).unwrap().0.same_as(&m));
        assert_eq!(crate::imaging::macos::camera_info(&path), exif);
        assert!(crate::imaging::raw::decode(&path, Some(600)).is_ok());
        assert!(!dir.join("pentax.xmp").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod iptc_tests {
    /// A JPEG with only IPTC-IIM (no XMP), as agencies and older tools write: its title, caption
    /// and keywords read as the catalog fields. Needs exiftool to make the file.
    #[test]
    #[ignore]
    fn reads_iptc_only_files() {
        let dir = std::env::temp_dir().join(format!("laika-iptc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("iptc.jpg");
        image::RgbImage::from_pixel(16, 16, image::Rgb([90, 90, 90])).save(&path).unwrap();
        let out = std::process::Command::new("exiftool")
            .args(["-overwrite_original", "-IPTC:ObjectName=Glacier lagoon", "-IPTC:Caption-Abstract=Ice at dawn", "-IPTC:Keywords=ice", "-IPTC:Keywords=Iceland"])
            .arg(&path)
            .output()
            .expect("exiftool");
        assert!(out.status.success());
        let (m, _) = super::read(&path, None).unwrap();
        assert_eq!((m.title.as_str(), m.caption.as_str()), ("Glacier lagoon", "Ice at dawn"));
        assert_eq!(m.keywords, ["ice", "Iceland"]);
        std::fs::remove_dir_all(dir).ok();
    }
}
