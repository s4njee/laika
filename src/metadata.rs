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
use crate::capture_time::CaptureTime;
use crate::geo::Location;
use crate::metadata_policy::WritePolicy;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::metadata_policy::Placement;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SidecarEdit {
    pub date: Option<Option<CaptureTime>>,
    pub location: Option<Option<Location>>,
}

impl SidecarEdit {
    pub fn of(photo: &Photo) -> Self {
        Self {
            date: photo.xmp.capture_pending.then_some(photo.capture_time),
            location: photo.xmp.location_pending.then_some(photo.location_edit),
        }
    }
}
use crate::imaging::color::{target_kelvin, temp_offset};
use crate::imaging::curve::{Channel, PointCurve, SPLIT_PATHS};
use crate::imaging::{DEFAULT_WHITE, Param, Settings};

/// The catalog fields that travel in XMP.
#[derive(Clone, Default, PartialEq)]
pub struct Managed {
    pub rating: u8,
    /// The colour label's name (`xmp:Label`); empty for none.
    pub label: String,
    pub keywords: Vec<String>,
    pub title: String,
    pub caption: String,
    pub(crate) details: crate::photo_metadata::Values,
    /// A capture date explicitly present in the sidecar. Camera dates use their own sync path.
    pub(crate) capture_time: Option<CaptureTime>,
    pub(crate) location: Option<crate::geo::Location>,
    pub settings: Settings,
    /// The original's width over height, to turn a crop into Lightroom's terms.
    pub aspect: f32,
}

impl std::fmt::Debug for Managed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("Managed");
        debug.field("rating", &self.rating)
            .field("label", &self.label)
            .field("keywords", &self.keywords)
            .field("title", &self.title)
            .field("caption", &self.caption)
            .field("settings", &self.settings)
            .field("aspect", &self.aspect);
        // Empty descriptive metadata yields the same digest as it did in older catalogs.
        if !self.details.is_empty() {
            debug.field("details", &self.details);
        }
        debug.finish()
    }
}

impl Managed {
    pub fn of(photo: &Photo) -> Self {
        Managed {
            rating: photo.rating,
            label: photo.label.clone(),
            keywords: photo.keywords.clone(),
            title: photo.title.clone(),
            caption: photo.caption.clone(),
            details: photo.details.clone(),
            capture_time: None,
            location: None,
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
        plain.settings.retouches = Default::default();
        plain.settings.annotations = Default::default();
        plain.settings.cutout_background = Default::default();
        plain.settings.negative = None;
        let text = format!("{plain:?}")
            .replace(", masks: MaskSet(0)", "")
            .replace(", retouches: Retouches(0)", "")
            .replace(", annotations: AnnotationSet(0)", "")
            .replace(", cutout_background: Transparent", "")
            .replace(", orientation: Normal", "")
            .replace(", point_colours: []", "")
            .replace(", negative: None", "");
        Sha256::digest(text.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect()
    }

    pub(crate) fn for_policy(&self, policy: WritePolicy) -> Self {
        let mut values = self.clone();
        if !policy.ratings {
            values.rating = 0;
            values.label.clear();
        }
        if !policy.keywords { values.keywords.clear(); }
        if !policy.develop { values.settings = Settings::default(); }
        if !policy.location {
            values.location = None;
            values.details.retain(|field| field.category() != crate::photo_metadata::Category::Location);
        }
        values
    }

    pub(crate) fn preserve_catalog_only(&mut self, photo: &Photo, policy: WritePolicy) {
        if !policy.ratings { self.rating = photo.rating; self.label = photo.label.clone(); }
        if !policy.develop { self.settings = photo.settings; }
        if !policy.keywords { self.keywords = photo.keywords.clone(); }
        if !policy.location {
            self.location = None;
            self.details.retain(|field| field.category() != crate::photo_metadata::Category::Location);
            for (field, value) in photo.details.iter() {
                if field.category() == crate::photo_metadata::Category::Location {
                    self.details.insert(field, value.to_owned());
                }
            }
        }
    }

    pub(crate) fn file_digest(&self) -> String {
        let mut file = self.clone();
        file.keywords.sort_unstable();
        format!("{}:{:?}:{:?}", file.digest(), file.capture_time, file.location)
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
            && self.settings.point_colours == other.settings.point_colours
            && self.settings.curve.same_curve(&other.settings.curve)
            && self.settings.orientation == other.settings.orientation
            && self.settings.profile == other.settings.profile
            && self.settings.lens.lens == other.settings.lens.lens
            && self.settings.lens.profile == other.settings.lens.profile
            && self.settings.lens.remove_ca == other.settings.lens.remove_ca
            && sorted(&self.keywords) == sorted(&other.keywords)
            && self.label.eq_ignore_ascii_case(&other.label)
            && self.details.same_values(&other.details)
            && (self.rating, &self.title, &self.caption) == (other.rating, &other.title, &other.caption)
    }

    pub fn apply_to(&self, photo: &mut Photo) {
        photo.rating = self.rating;
        photo.label = self.label.clone();
        photo.keywords = self.keywords.clone();
        photo.title = self.title.clone();
        photo.caption = self.caption.clone();
        photo.details = self.details.clone();
        if let Some(time) = self.capture_time {
            photo.set_capture_time(Some(time));
        }
        if let Some(location) = self.location && photo.location_edit != Some(location) {
            photo.location_edit = Some(location);
            photo.place_suggestion = None;
        }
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
        photo.settings.retouches = before.retouches;
        photo.settings.annotations = before.annotations;
        photo.settings.cutout_background = before.cutout_background;
        photo.settings.negative = before.negative;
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
    /// The current catalog capture time still needs to be written to the sidecar.
    pub capture_pending: bool,
    pub location_pending: bool,
    /// A sidecar-only write must not cause unchanged catalog metadata to be embedded.
    pub(crate) capture_only_digest: Option<String>,
}

impl Sync {
    pub(crate) fn sidecar_pending(&self) -> bool {
        self.capture_pending || self.location_pending
    }

    pub(crate) fn pending(&self, policy: WritePolicy) -> bool {
        self.capture_pending || (self.location_pending && policy.location)
    }

    // Legacy catalogs stored just the catalog digest. The second value records the file's
    // metadata independently, including keywords expanded for output.
    pub(crate) fn catalog_digest(&self) -> Option<&str> {
        self.digest.as_deref().map(|digest| digest.split_once('|').map_or(digest, |(catalog, _)| catalog))
    }

    pub(crate) fn file_digest(&self) -> Option<&str> {
        self.digest.as_deref()?.split_once('|').map(|(_, file)| file)
    }

    pub(crate) fn set_digests(&mut self, catalog: &str, file: &str) {
        self.digest = Some(format!("{catalog}|{file}"));
    }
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
    status_with(photo, WritePolicy::default())
}

pub(crate) fn status_with(photo: &Photo, policy: WritePolicy) -> Status {
    if writable_path(photo).is_none() {
        return Status::CatalogOnly;
    }
    if photo.xmp.error.is_some() {
        return Status::Failed;
    }
    let catalog_newer = photo.xmp.pending(policy)
        || photo.xmp.catalog_digest() != Some(Managed::of(photo).for_policy(policy).digest().as_str());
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
    /// In a PNG international text chunk.
    Png,
    /// In a TIFF or DNG's XMP tag.
    Tiff,
}

pub fn store_for(path: &Path) -> Store {
    if crate::video::is_clip(path) {
        // A card can have a photo and a video with the same stem.
        let mut name = path.as_os_str().to_os_string();
        name.push(".xmp");
        return Store::Sidecar(PathBuf::from(name));
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "jpe" => Store::Jpeg,
        "png" => Store::Png,
        "tif" | "tiff" | "dng" => Store::Tiff,
        _ => {
            let sidecar = path.with_extension("xmp");
            if !sidecar.exists() {
                let upper = path.with_extension("XMP");
                if upper.exists() {
                    return Store::Sidecar(upper);
                }
            }
            Store::Sidecar(sidecar)
        }
    }
}

/// Use the existing RAW sidecar. Formats with embedded metadata use the complete filename
/// so a JPEG's date correction cannot overwrite the sidecar of its RAW partner.
pub(crate) fn sidecar_path(path: &Path) -> PathBuf {
    match store_for(path) {
        Store::Sidecar(sidecar) => sidecar,
        _ => {
            let mut name = path.as_os_str().to_os_string();
            name.push(".xmp");
            PathBuf::from(name)
        }
    }
}

/// Size and modification time of the file holding `path`'s XMP ("none" for a missing sidecar),
/// to notice changes cheaply.
pub fn stamp(path: &Path) -> String {
    let stamp_for = |holder: &Path| match std::fs::metadata(holder) {
        Ok(m) => {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{modified}:{}", m.len())
        }
        Err(_) => "none".into(),
    };
    match store_for(path) {
        Store::Sidecar(sidecar) => stamp_for(&sidecar),
        _ => {
            let embedded = stamp_for(path);
            let sidecar = stamp_for(&sidecar_path(path));
            if sidecar == "none" { embedded } else { format!("{embedded}/{sidecar}") }
        }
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use io::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn from_lightroom_crop(l: f32, t: f32, r: f32, b: f32, angle: f32, aspect: f32) -> crate::imaging::Crop {
    let (w, h) = (aspect, 1.0);
    let (qx, qy) = ((l + r) / 2.0 * w, (t + b) / 2.0 * h);
    let (px, py) = crate::imaging::geometry::Warp::plain(w, h).to_canvas(qx, qy, angle);
    let (hw, hh) = ((r - l) / 2.0, (b - t) / 2.0);
    crate::imaging::Crop { left: px / w - hw, top: py / h - hh, right: px / w + hw, bottom: py / h + hh, angle }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod io {
    use super::*;
    use crate::imaging::point_colour::{PointColours, XMP_COLOURS, XMP_VARIANCE};
    use crate::imaging::sidecar_xmp::Xmp as SidecarXmp;
    #[cfg(target_os = "macos")]
    use crate::imaging::tiff_xmp;
    use crate::imaging::xmp::{self, Xmp};

    const CAPTURE_DATE: &str = "exif:DateTimeOriginal";

    /// Old catalogs held only the leaf of a file's keyword. Retain the file's path for
    /// those flat keywords and write any explicitly cataloged path in full.
    fn preserve_keyword_paths(previous: &[String], keywords: &[String]) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        keywords.iter().flat_map(|word| {
            let paths: Vec<_> = previous.iter().filter(|path| {
                !word.contains('|') && crate::keywords::leaf(path) == word
            }).collect();
            if paths.is_empty() { vec![word] } else { paths }
        }).filter(|word| seen.insert(*word)).cloned().collect()
    }

    /// Set `m` on `target`. `current` is the packet as it is now (the same tree as `target` for
    /// sidecars and DNG; the file's metadata when `target` is a JPEG delta).
    #[cfg(test)]
    pub(super) fn apply(current: &Xmp, target: &mut Xmp, m: &Managed, as_shot: Option<(f32, f32)>) {
        apply_with(current, target, m, as_shot, WritePolicy::default());
    }

    fn apply_with(current: &Xmp, target: &mut Xmp, m: &Managed, as_shot: Option<(f32, f32)>, policy: WritePolicy) {
        if policy.ratings {
        target.set("xmp:Rating", &m.rating.to_string());
        if !m.label.is_empty() {
            target.set("xmp:Label", &m.label);
        } else if current.contains("xmp:Label") {
            target.clear_value("xmp:Label");
        }
        }
        if policy.keywords {
        let flat = crate::keywords::unique(m.keywords.iter().map(|word| policy.keyword_style.term(word)));
        if flat.is_empty() {
            if current.contains("dc:subject") {
                target.clear_bag("dc:subject");
            }
        } else {
            target.set_bag("dc:subject", &flat);
        }
        let hierarchy = current.list("lr:hierarchicalSubject");
        if hierarchy.is_some() || m.keywords.iter().any(|word| word.contains('|')) {
            let previous = hierarchy.unwrap_or_default();
            let paths = preserve_keyword_paths(&previous, &m.keywords);
            if paths.is_empty() {
                target.clear_bag("lr:hierarchicalSubject");
            } else if paths != previous {
                target.set_bag("lr:hierarchicalSubject", &paths);
            }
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
        if policy.location {
            m.details.write_details(current, target);
        } else {
            let mut details = m.details.clone();
            details.retain(|field| field.category() != crate::photo_metadata::Category::Location);
            details.write_details(current, target);
        }
        if !policy.develop { return; }
        // Develop settings. An unedited photo only gets them if the file already had some, so
        // a rating change doesn't stamp Camera Raw settings on every JPEG.
        let has_settings = current.contains("crs:HasSettings") || current.contains("crs:Exposure2012") || current.contains(XMP_COLOURS);
        let mut file_settings = m.settings;
        file_settings.negative = None;
        file_settings.annotations = Default::default();
        file_settings.cutout_background = Default::default();
        if file_settings.is_default() && !has_settings {
            return;
        }
        let s = &m.settings;
        // Keep whatever process version the file has (Lightroom writes its newest); a packet
        // without one gets Process Version 5, which the 2012 slider names belong to.
        if !current.contains("crs:ProcessVersion") {
            target.set("crs:ProcessVersion", if s.point_colours.is_empty() { "11.0" } else { "15.4" });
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
        if !s.point_colours.is_empty() || current.contains(XMP_COLOURS) {
            let (records, variance) = s.point_colours.to_xmp();
            target.set_seq(XMP_COLOURS, &records);
            target.set_seq(XMP_VARIANCE, &variance);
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
        let orientation = s.orientation;
        if orientation != Default::default() {
            target.set(xmp::laika::ORIENTATION, &(orientation as u8).to_string());
        } else if current.contains(xmp::laika::ORIENTATION) {
            target.clear_value(xmp::laika::ORIENTATION);
        }
        let crop = orientation.inverse().crop(s.crop);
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

    /// The managed fields a packet holds. Missing ones read as empty or default, as Lightroom's
    /// Read Metadata from File treats them.
    pub fn extract(doc: &Xmp, as_shot: Option<(f32, f32)>, aspect: f32) -> Managed {
        let rating = number(doc.get("xmp:Rating")).map_or(0, |r| r.round().clamp(0.0, 5.0) as u8);
        let keywords = crate::keywords::read_metadata_words(
            doc.list("dc:subject").unwrap_or_default(),
            doc.list("lr:hierarchicalSubject").unwrap_or_default(),
        );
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
                details: crate::photo_metadata::Values::read_details(doc),
                capture_time: None,
                location: None,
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
        let list = |path| doc.list(path).or_else(|| doc.get(path).map(|text| vec![text]));
        if let Some(records) = list(XMP_COLOURS) {
            settings.point_colours = PointColours::from_xmp(&records, &list(XMP_VARIANCE).unwrap_or_default()).unwrap_or_default();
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
        settings.orientation = crate::imaging::orientation::Orientation::from_code(
            doc.get(xmp::laika::ORIENTATION).and_then(|code| code.parse().ok()).unwrap_or(1),
        );
        settings.crop = settings.orientation.crop(settings.crop);
        Managed {
            rating,
            label: doc.get("xmp:Label").map(|l| l.trim().to_string()).unwrap_or_default(),
            keywords,
            title: doc.get("dc:title").unwrap_or_default(),
            caption: doc.get("dc:description").unwrap_or_default(),
            details: crate::photo_metadata::Values::read_details(doc),
            capture_time: None,
            location: None,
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

    #[cfg(target_os = "macos")]
    fn read_png_packet(path: &Path) -> Result<Xmp, String> {
        match crate::imaging::metadata_file::read(path)?.xmp {
            Some(packet) => Xmp::parse(&packet),
            None => Ok(xmp::read_embedded(path).unwrap_or_default()),
        }
    }

    const FULL_SIDECAR: &str = "silverprint:ManagedSidecar";

    fn sidecar_is_current(path: &Path, sidecar: &Path) -> bool {
        let modified = |file: &Path| std::fs::metadata(file).and_then(|metadata| metadata.modified()).ok();
        modified(sidecar) >= modified(path)
    }

    fn full_sidecar(doc: &Xmp) -> bool {
        [FULL_SIDECAR, "xmp:Rating", "xmp:Label", "dc:subject", "lr:hierarchicalSubject",
            "dc:creator", "dc:rights", "dc:title", "dc:description", "crs:HasSettings", "crs:Exposure2012"
        ].into_iter().any(|property| doc.contains(property))
    }

    pub fn read_packet(path: &Path) -> Result<Xmp, String> {
        let (mut doc, _) = read_document(path, Placement::Automatic)?;
        let (date, location) = corrections(path)?;
        if let Some(date) = date { doc.set(CAPTURE_DATE, &date.xmp_date()); }
        if let Some(location) = location {
            for field in GPS_FIELDS { doc.clear_value(field); }
            for (field, value) in gps_properties(location) { doc.set(field, &value); }
        }
        Ok(doc)
    }

    /// Write a portable packet without changing the original or its sidecar.
    pub(crate) fn portable_packet(photo: &Photo) -> (Vec<u8>, Option<String>) {
        let (current, warning) = match photo.origin.path().filter(|path| path.is_file()) {
            Some(path) => match read_packet(path) {
                Ok(packet) => (packet, None),
                Err(error) => (Xmp::new(), Some(error)),
            },
            None => (Xmp::new(), None),
        };
        let mut output = current.clone();
        apply_with(&current, &mut output, &Managed::of(photo), photo.as_shot, WritePolicy::default());
        if let Some(date) = photo.capture_time {
            output.set(CAPTURE_DATE, &date.xmp_date());
        }
        let location = photo.location_edit.or_else(|| photo.gps().map(|gps| Location {
            gps: Some(gps),
            source: crate::geo::Provenance::File,
        }));
        if let Some(location) = location {
            for field in GPS_FIELDS { output.clear_value(field); }
            for (field, value) in gps_properties(location) { output.set(field, &value); }
        }
        (output.serialize(), warning)
    }

    fn read_document(path: &Path, placement: Placement) -> Result<(Xmp, bool), String> {
        let sidecar = sidecar_path(path);
        if let Some(doc) = read_sidecar(&sidecar)?
            && (matches!(store_for(path), Store::Sidecar(_)) || full_sidecar(&doc)
                && (placement == Placement::Sidecar
                    || placement == Placement::Automatic && sidecar_is_current(path, &sidecar)))
        {
            return Ok((doc, true));
        }
        Ok((read_original_packet(path)?, false))
    }

    fn read_original_packet(path: &Path) -> Result<Xmp, String> {
        if !path.exists() {
            return Err("the file is missing".into());
        }
        #[cfg(target_os = "macos")]
        return match store_for(path) {
            Store::Png => read_png_packet(path),
            Store::Tiff => match xmp::read_embedded(path) {
                Some(packet) => Ok(packet),
                None => tiff_xmp::read(path)?.map_or_else(|| Ok(Xmp::new()), |packet| Xmp::parse(&packet)),
            },
            _ => Ok(xmp::read_embedded(path).unwrap_or_default()),
        };
        #[cfg(target_os = "linux")]
        xmp::read_embedded(path)
    }

    fn aspect(path: &Path) -> Option<f32> {
        let ratio = |(w, h): (u32, u32)| w as f32 / h.max(1) as f32;
        #[cfg(target_os = "macos")]
        return crate::imaging::macos::dimensions(path).map(ratio);
        #[cfg(target_os = "linux")]
        {
            use image::{ImageDecoder, metadata::Orientation};
            if crate::imaging::raw::is_raw(path)
                && let Some(size) = crate::imaging::raw::dimensions(path)
            {
                return Some(ratio(size));
            }
            let mut decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
            let (w, h) = decoder.dimensions();
            let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
            let swapped = matches!(orientation, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
            Some(ratio(if swapped { (h, w) } else { (w, h) }))
        }
    }

    /// Read the managed fields from a photo's file and sidecar.
    pub fn read(path: &Path, as_shot: Option<(f32, f32)>) -> Result<(Managed, String), String> {
        read_with(path, as_shot, WritePolicy::default())
    }

    pub(crate) fn read_with(path: &Path, as_shot: Option<(f32, f32)>, policy: WritePolicy) -> Result<(Managed, String), String> {
        let (doc, _) = read_document(path, policy.placement(path))?;
        let (capture_time, location) = corrections(path)?;
        let aspect = aspect(path).unwrap_or(1.5);
        Ok((Managed { capture_time, location, ..extract(&doc, as_shot, aspect) }, stamp(path)))
    }

    fn embedded_corrections(path: &Path) -> Result<Option<SidecarXmp>, String> {
        if matches!(store_for(path), Store::Sidecar(_)) { return Ok(None); }
        crate::imaging::metadata_file::read(path)?.xmp
            .map(|packet| SidecarXmp::parse(&packet)).transpose()
    }

    fn corrections(path: &Path) -> Result<(Option<CaptureTime>, Option<Location>), String> {
        let sidecar = sidecar_path(path);
        let sidecar_doc = capture_packet(&sidecar)?;
        let embedded = embedded_corrections(path)?;
        let (first, second) = if sidecar_is_current(path, &sidecar) {
            (sidecar_doc.as_ref(), embedded.as_ref())
        } else {
            (embedded.as_ref(), sidecar_doc.as_ref())
        };
        let mut docs = [first, second].into_iter().flatten();
        let date = docs.clone().find_map(sidecar_capture_time);
        let location = docs.find_map(sidecar_location);
        Ok((date, location))
    }

    fn capture_packet(path: &Path) -> Result<Option<SidecarXmp>, String> {
        match std::fs::read(path) {
            Ok(bytes) => SidecarXmp::parse(&bytes).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn sidecar_capture_time(doc: &SidecarXmp) -> Option<CaptureTime> {
        CaptureTime::parse_metadata(&doc.get(CAPTURE_DATE)?)
    }

    const GPS_ORIGIN: &str = "silverprint:GPSOrigin";
    const GPS_LAT: &str = "exif:GPSLatitude";
    const GPS_LON: &str = "exif:GPSLongitude";
    const GPS_ALT: &str = "exif:GPSAltitude";
    const GPS_ALT_REF: &str = "exif:GPSAltitudeRef";
    const GPS_DIRECTION: &str = "exif:GPSImgDirection";
    const GPS_DIRECTION_REF: &str = "exif:GPSImgDirectionRef";

    fn xmp_number(value: &str) -> Option<f64> {
        let value = value.trim();
        if let Some((num, den)) = value.split_once('/') {
            let denominator = den.parse::<f64>().ok()?;
            return (denominator != 0.0).then_some(num.parse::<f64>().ok()? / denominator);
        }
        value.parse().ok()
    }

    fn xmp_coordinate(value: &str) -> Option<f64> {
        let value = value.trim();
        let hemisphere = value.chars().last()?.to_ascii_uppercase();
        if !matches!(hemisphere, 'N' | 'S' | 'E' | 'W') {
            return xmp_number(value);
        }
        let mut parts = value[..value.len() - 1].split(',');
        let deg = xmp_number(parts.next()?)?;
        let min = parts.next().map(xmp_number).unwrap_or(Some(0.0))?;
        let sec = parts.next().map(xmp_number).unwrap_or(Some(0.0))?;
        let coordinate = deg.abs() + min / 60.0 + sec / 3600.0;
        Some(if matches!(hemisphere, 'S' | 'W') { -coordinate } else { coordinate })
    }

    fn sidecar_location(doc: &SidecarXmp) -> Option<Location> {
        use crate::geo::{Gps, Provenance};
        let source = doc.get(GPS_ORIGIN).as_deref().and_then(Provenance::parse);
        let gps = doc.get(GPS_LAT).as_deref().and_then(xmp_coordinate)
            .zip(doc.get(GPS_LON).as_deref().and_then(xmp_coordinate))
            .and_then(|(lat, lon)| Gps::new(lat, lon))
            .map(|gps| gps.with_details(
                doc.get(GPS_ALT).as_deref().and_then(xmp_number).map(|v| {
                    if doc.get(GPS_ALT_REF).as_deref() == Some("1") { -v } else { v }
                }),
                doc.get(GPS_DIRECTION).as_deref().and_then(xmp_number),
            ));
        (source.is_some() || gps.is_some()).then_some(Location { gps, source: source.unwrap_or(Provenance::File) })
    }

    fn gps_properties(location: Location) -> Vec<(&'static str, String)> {
        let mut fields = vec![(GPS_ORIGIN, location.source.id().into())];
        let Some(gps) = location.gps else { return fields };
        let coordinate = |at: f64, positive, negative| {
            let degree = at.abs().floor();
            let minutes = (at.abs() - degree) * 60.0;
            let side = if at < 0.0 { negative } else { positive };
            format!("{degree},{minutes:.12}{side}")
        };
        fields.push((GPS_LAT, coordinate(gps.lat, 'N', 'S')));
        fields.push((GPS_LON, coordinate(gps.lon, 'E', 'W')));
        if let Some(at) = gps.altitude {
            fields.push((GPS_ALT, format!("{}/1000", (at.abs() * 1000.0).round())));
            fields.push((GPS_ALT_REF, if at < 0.0 { "1" } else { "0" }.into()));
        }
        if let Some(at) = gps.direction {
            fields.push((GPS_DIRECTION, format!("{}/1000", (at * 1000.0).round().min(359_999.0))));
            fields.push((GPS_DIRECTION_REF, "T".into()));
        }
        fields
    }

    const GPS_FIELDS: [&str; 7] = [GPS_ORIGIN, GPS_LAT, GPS_LON, GPS_ALT, GPS_ALT_REF, GPS_DIRECTION, GPS_DIRECTION_REF];

    pub(crate) fn write_corrections(path: &Path, edit: SidecarEdit, policy: WritePolicy) -> Result<String, String> {
        let store = store_for(path);
        let date_in_original = policy.can_embed_capture(path);
        let gps_in_original = !matches!(store, Store::Sidecar(_)) && policy.placement(path) == Placement::Embedded;
        let embedded = SidecarEdit {
            date: if date_in_original { edit.date } else { None },
            location: if gps_in_original { edit.location } else { None },
        };
        let sidecar = SidecarEdit {
            date: if !date_in_original || sidecar_path(path).is_file() { edit.date } else { None },
            location: if !gps_in_original || sidecar_path(path).is_file() { edit.location } else { None },
        };
        if embedded.date.is_some() || embedded.location.is_some() {
            let current = read_original_packet(path)?;
            let mut target = writable_packet(&store, &current);
            update_corrections(&mut target, embedded);
            save_packet(path, store, &target)?;
            let back = embedded_corrections(path)?.ok_or("the original has no XMP after writing")?;
            verify_corrections(&back, embedded)?;
        }
        if sidecar.date.is_some() || sidecar.location.is_some() {
            write_sidecar_edit(path, sidecar)?;
        }
        Ok(stamp(path))
    }

    fn update_corrections(doc: &mut Xmp, edit: SidecarEdit) {
        if let Some(date) = edit.date {
            if let Some(date) = date { doc.set(CAPTURE_DATE, &date.xmp_date()); }
            else { doc.clear_value(CAPTURE_DATE); }
        }
        if let Some(location) = edit.location {
            for field in GPS_FIELDS { doc.clear_value(field); }
            if let Some(location) = location {
                for (field, value) in gps_properties(location) { doc.set(field, &value); }
            }
        }
    }

    /// Update corrections on the sidecar without touching the original.
    pub(crate) fn write_sidecar_edit(path: &Path, edit: SidecarEdit) -> Result<String, String> {
        if !path.exists() { return Err("the file is missing".into()); }
        let sidecar = sidecar_path(path);
        let existing = capture_packet(&sidecar)?;
        if existing.is_none() && edit.date.flatten().is_none() && edit.location.flatten().is_none() {
            return Ok(stamp(path));
        }
        let mut doc = existing.unwrap_or_else(|| {
            if matches!(store_for(path), Store::Sidecar(_)) {
                read_original_packet(path).ok()
                    .and_then(|doc| SidecarXmp::parse(&doc.serialize()).ok()).unwrap_or_default()
            } else {
                SidecarXmp::new()
            }
        });
        if let Some(date) = edit.date {
            if let Some(date) = date { doc.set(CAPTURE_DATE, &date.xmp_date()); }
            else { doc.clear_value(CAPTURE_DATE); }
        }
        if let Some(location) = edit.location {
            for field in GPS_FIELDS { doc.clear_value(field); }
            if let Some(location) = location {
                for (field, value) in gps_properties(location) { doc.set(field, &value); }
            }
        }
        write_atomically(&sidecar, &doc.serialize())?;
        let saved = capture_packet(&sidecar)?.ok_or("the sidecar is missing after the write")?;
        verify_corrections(&saved, edit)?;
        Ok(stamp(path))
    }

    fn verify_corrections(saved: &SidecarXmp, edit: SidecarEdit) -> Result<(), String> {
        if edit.date.is_some_and(|date| sidecar_capture_time(saved) != date) {
            return Err("the XMP did not keep the capture time".into());
        }
        if let Some(expected) = edit.location {
            let same = match (expected, sidecar_location(saved)) {
                (None, None) => true,
                (Some(a), Some(b)) if a.source == b.source => match (a.gps, b.gps) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.distance(b) < 0.000_001
                        && near_gps_value(a.altitude, b.altitude)
                        && near_gps_value(a.direction.map(|v| v.min(359.999)), b.direction),
                    _ => false,
                },
                _ => false,
            };
            if !same { return Err("the XMP did not keep the location".into()); }
        }
        Ok(())
    }

    fn near_gps_value(a: Option<f64>, b: Option<f64>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() <= 0.001,
            (None, None) => true,
            _ => false,
        }
    }

    #[cfg(test)]
    pub(crate) fn write_capture_date(path: &Path, date: Option<CaptureTime>) -> Result<String, String> {
        write_sidecar_edit(path, SidecarEdit { date: Some(date), location: None })
    }

    #[cfg(test)]
    pub fn write(path: &Path, m: &Managed, as_shot: Option<(f32, f32)>) -> Result<String, String> {
        write_with(path, m, as_shot, WritePolicy::default()).map(|(stamp, _)| stamp)
    }

    /// Update the selected XMP groups and verify the packet in the chosen holder.
    pub(crate) fn write_with(
        path: &Path, m: &Managed, as_shot: Option<(f32, f32)>, policy: WritePolicy,
    ) -> Result<(String, Managed), String> {
        if !path.exists() { return Err("the file is missing".into()); }
        let mut expected = Managed { aspect: aspect(path).unwrap_or(m.aspect), ..m.clone() };
        let store = policy.store(path);
        let current = match &store {
            Store::Sidecar(sidecar) => match read_sidecar(sidecar)? {
                Some(existing) => existing,
                None => read_original_packet(path)?,
            },
            _ => read_original_packet(path)?,
        };
        #[cfg(target_os = "macos")]
        let mut target = if store == Store::Tiff {
            tiff_xmp::read(path)?.map_or_else(|| Ok(Xmp::new()), |packet| Xmp::parse(&packet))?
        } else {
            writable_packet(&store, &current)
        };
        #[cfg(target_os = "linux")]
        let mut target = writable_packet(&store, &current);
        if matches!(store, Store::Sidecar(_)) && !matches!(store_for(path), Store::Sidecar(_)) {
            target.set(FULL_SIDECAR, "True");
        }
        apply_with(&current, &mut target, &expected, as_shot, policy);
        let mut details = crate::photo_metadata::Values::read_details(&current);
        details.merge(&expected.details);
        expected.details = details;
        if let Some(previous) = current.list("lr:hierarchicalSubject") {
            expected.keywords = preserve_keyword_paths(&previous, &expected.keywords);
        }
        if let Store::Sidecar(sidecar) = &store {
            // Keep edits made by the capture-time and GPS writer, including in an older
            // supplementary sidecar that is becoming a full metadata sidecar.
            if let Some(authored) = capture_packet(sidecar)? {
                for field in std::iter::once(CAPTURE_DATE).chain(GPS_FIELDS) {
                    if let Some(value) = authored.get(field) { target.set(field, &value); }
                }
            }
        }
        save_packet(path, store.clone(), &target)?;
        let back = match store {
            Store::Sidecar(sidecar) => read_sidecar(&sidecar)?.ok_or("the sidecar is missing after the write")?,
            _ => read_original_packet(path)?,
        };
        let (capture_time, location) = corrections(path)?;
        let back = Managed { capture_time, location, ..extract(&back, as_shot, expected.aspect) };
        if !back.for_policy(policy).same_as(&expected.for_policy(policy)) {
            #[cfg(test)]
            eprintln!("XMP readback differs for {}\nExpected: {:?}\nRead back: {:?}", path.display(), expected, back);
            return Err("the file didn't keep the new metadata".into());
        }
        Ok((stamp(path), back))
    }

    fn writable_packet(store: &Store, current: &Xmp) -> Xmp {
        #[cfg(target_os = "macos")]
        if *store == Store::Jpeg { return Xmp::delta(); }
        let mut target = current.clone();
        #[cfg(target_os = "linux")]
        if !matches!(store, Store::Sidecar(_)) { target.keep_clear_values(); }
        #[cfg(target_os = "macos")]
        if *store == Store::Png { target.keep_clear_values(); }
        target
    }

    fn save_packet(path: &Path, store: Store, target: &Xmp) -> Result<(), String> {
        match store {
            Store::Sidecar(sidecar) => write_atomically(&sidecar, &target.serialize()),
            #[cfg(target_os = "macos")]
            Store::Jpeg => xmp::embed(path, target),
            #[cfg(target_os = "macos")]
            Store::Tiff => tiff_xmp::write(path, &target.serialize()),
            Store::Png => crate::imaging::metadata_file::write_xmp(path, &target.serialize()),
            #[cfg(target_os = "linux")]
            Store::Jpeg | Store::Tiff => crate::imaging::metadata_file::write_xmp(path, &target.serialize()),
        }
    }

    #[cfg(target_os = "linux")]
    use crate::imaging::metadata_file::atomic_write as write_atomically;

    #[cfg(target_os = "macos")]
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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn read(_: &Path, _: Option<(f32, f32)>) -> Result<(Managed, String), String> {
    Err("Reading XMP is unavailable on this platform".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn write_with(_: &Path, _: &Managed, _: Option<(f32, f32)>, _: WritePolicy) -> Result<(String, Managed), String> {
    Err("Writing XMP is unavailable on this platform".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn read_with(path: &Path, as_shot: Option<(f32, f32)>, _: WritePolicy) -> Result<(Managed, String), String> {
    read(path, as_shot)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn write_corrections(_: &Path, _: SidecarEdit, _: WritePolicy) -> Result<String, String> {
    Err("Writing XMP is unavailable on this platform".into())
}

/// A photo's XMP as it is now, if its file changed since the last sync (`None` when the stamp is
/// the same). The caller compares it with the catalog.
pub(crate) fn changed_on_disk(path: &Path, sync: &Sync, as_shot: Option<(f32, f32)>, policy: WritePolicy) -> Result<Option<(Managed, String)>, String> {
    if sync.stamp.as_deref() == Some(stamp(path).as_str()) {
        return Ok(None);
    }
    read_with(path, as_shot, policy).map(Some)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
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
        let masks = MaskSet::of(Masks { masks: vec![Mask { name: "Sky".into(), preset: None, on: true, invert: false, components: vec![component], adjust: Default::default() }] });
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
            details: Default::default(),
            capture_time: None,
            location: None,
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
    fn catalog_and_xmp_round_trip_orientation_with_a_reflected_crop() {
        use crate::imaging::orientation::Orientation;
        let orientation = Orientation::Transverse;
        let mut m = sample(None);
        m.settings.crop = orientation.crop(m.settings.crop);
        m.settings.orientation = orientation;
        let catalog = crate::db::settings_to_json(&m.settings);
        assert_eq!(crate::db::settings_from_json(&catalog), m.settings);
        let mut target = Xmp::new();
        apply(&Xmp::new(), &mut target, &m, None);
        let restored = extract(&Xmp::parse(&target.serialize()).unwrap(), None, m.aspect);
        assert!(m.same_as(&restored));
        assert_eq!(restored.settings.orientation, orientation);
        assert!(restored.settings.crop.angle < 0.0);
        let mut cleared = target.clone();
        apply(&target, &mut cleared, &Managed::default(), None);
        assert_eq!(extract(&cleared, None, 1.5).settings.orientation, Orientation::Normal);
    }

    #[test]
    fn point_colour_writes_and_clears_the_develop_xmp() {
        use crate::imaging::point_colour::{PointColours, XMP_COLOURS};
        let mut expected = Managed::default();
        expected.settings.point_colours = PointColours::from_xmp(
            &[crate::imaging::point_colour::tests::ORANGE.into()], &["0.15".into()],
        ).unwrap();
        let mut current = Xmp::new();
        current.set("crs:LocalSaturation", "-45");
        let mut saved = current.clone();
        apply(&current, &mut saved, &expected, None);
        let file = Xmp::parse(&saved.serialize()).unwrap();
        assert!(extract(&file, None, 1.0).same_as(&expected));
        assert_eq!(file.get("crs:LocalSaturation").as_deref(), Some("-45"));
        let mut cleared = file.clone();
        apply(&file, &mut cleared, &Managed::default(), None);
        let read = Xmp::parse(&cleared.serialize()).unwrap();
        assert!(extract(&read, None, 1.0).settings.point_colours.is_empty());
        assert_eq!(read.list(XMP_COLOURS).unwrap()[0], ["-1.000000"; 19].join(", "));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jacket.jpg");
        image::RgbImage::from_pixel(12, 8, image::Rgb([195, 30, 45])).save(&path).unwrap();
        let policy = WritePolicy { jpeg: crate::metadata_policy::Placement::Sidecar, ..WritePolicy::default() };
        write_with(&path, &expected, None, policy).unwrap();
        assert_eq!(read_photo_point_colours(&path), expected.settings.point_colours);
        write_with(&path, &Managed::default(), None, policy).unwrap();
        assert!(read_photo_point_colours(&path).is_empty());

        fn read_photo_point_colours(path: &Path) -> PointColours {
            super::read(path, None).unwrap().0.settings.point_colours
        }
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
        #[cfg(target_os = "macos")]
        let sips = |format: &str, out: &Path| {
            let status = std::process::Command::new("sips").args(["-s", "format", format]).arg(&jpeg).arg("--out").arg(out).output();
            assert!(status.unwrap().status.success());
        };
        let tiff = dir.join("c.tif");
        #[cfg(target_os = "macos")]
        let sidecar_original = {
            sips("tiff", &tiff);
            let path = dir.join("d.heic");
            sips("heic", &path);
            path
        };
        #[cfg(target_os = "linux")]
        let sidecar_original = {
            img.save(&tiff).unwrap();
            let path = dir.join("d.nef");
            // A stand-in for a sidecar host. A separate test exercises a real camera DNG.
            std::fs::copy(&tiff, &path).unwrap();
            path
        };
        #[cfg(target_os = "macos")]
        let pixels = |p: &Path| crate::imaging::macos::decode(p, None).unwrap().rgb;
        #[cfg(target_os = "linux")]
        let pixels = |p: &Path| image::load_from_memory(&std::fs::read(p).unwrap()).unwrap().into_rgb8().into_raw();
        std::fs::write(dir.join("d.xmp"), crate::imaging::xmp::tests::LIGHTROOM_SIDECAR).unwrap();
        let m = sample(None);
        for path in [&jpeg, &png, &tiff, &sidecar_original] {
            let before = pixels(path);
            let stamp = write(path, &m, None).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(stamp, super::stamp(path));
            let (back, _) = read(path, None).unwrap();
            let expected = if path == &sidecar_original {
                Managed { keywords: vec!["Places|harbour".into(), "night".into()], ..m.clone() }
            } else {
                m.clone()
            };
            assert!(back.same_as(&expected), "{}: {back:?}", path.display());
            assert_eq!(pixels(path), before, "{}", path.display());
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
        let fixture = ["pentax-k-1-ii.dng", "pentax-k1m2.dng", "pentax.dng"]
            .map(|name| samples.join(name))
            .into_iter()
            .find(|path| path.is_file())
            .expect("Pentax DNG fixture missing from RAW_SAMPLES");
        std::fs::copy(fixture, &path).unwrap();
        let exif = crate::ingest::probe(&path).unwrap().exif;
        let as_shot = crate::imaging::raw::as_shot(&path);
        let mut m = sample(as_shot);
        m.details = read(&path, as_shot).unwrap().0.details;
        write(&path, &m, as_shot).unwrap();
        let actual = read(&path, as_shot).unwrap().0;
        assert!(actual.same_as(&m), "Camera DNG readback differed: {actual:?}");
        let back = crate::ingest::probe(&path).unwrap().exif;
        assert_eq!((back.camera, back.lens, back.dimensions, back.iso), (exif.camera, exif.lens, exif.dimensions, exif.iso));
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

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn gps_sidecar_round_trips_and_preserves_camera_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.jpg");
    image::RgbImage::from_pixel(16, 16, image::Rgb([62, 101, 170])).save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let gps = crate::geo::Gps::new(64.1466, -21.9426).unwrap().with_details(Some(-3.0), Some(14.5));
    let location = Location { gps: Some(gps), source: crate::geo::Provenance::Gpx };
    write_sidecar_edit(&path, SidecarEdit { date: None, location: Some(Some(location)) }).unwrap();
    let read_back = read(&path, None).unwrap().0.location.unwrap();
    assert_eq!(read_back.source, location.source);
    let at = read_back.gps.unwrap();
    assert!(at.distance(gps) < 0.000_001);
    assert_eq!((at.altitude, at.direction), (gps.altitude, gps.direction));
    let removed = Location { gps: None, source: crate::geo::Provenance::User };
    write_sidecar_edit(&path, SidecarEdit { date: None, location: Some(Some(removed)) }).unwrap();
    assert_eq!(read(&path, None).unwrap().0.location, Some(removed));
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod policy_tests {
    use super::*;

    #[test]
    fn jpeg_embeds_and_camera_raw_keeps_a_lightroom_sidecar() {
        let temp = tempfile::tempdir().unwrap();
        let jpeg = temp.path().join("harbour.jpg");
        let raw = temp.path().join("harbour.nef");
        image::RgbImage::from_pixel(56, 48, image::Rgb([33, 81, 135])).save(&jpeg).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/welcome-samples/Frozen-harbor.nef");
        std::fs::copy(fixture, &raw).unwrap();
        let raw_bytes = std::fs::read(&raw).unwrap();
        let pixels = image::open(&jpeg).unwrap().into_rgb8();
        let mut managed = Managed { rating: 4, label: "Yellow".into(),
            keywords: vec!["Places|Iceland|Harbour".into()], ..Default::default() };
        managed.settings.set(Param::Exposure, 0.75);
        let policy = WritePolicy { jpeg: Placement::Embedded, ..Default::default() };
        write_with(&jpeg, &managed, None, policy).unwrap();
        write_with(&raw, &managed, None, policy).unwrap();
        let embedded = crate::imaging::metadata_file::read(&jpeg).unwrap().xmp.unwrap();
        let sidecar = sidecar_path(&raw);
        let raw_xmp = std::fs::read(&sidecar).unwrap();
        for bytes in [&embedded, &raw_xmp] {
            let packet = crate::imaging::sidecar_xmp::Xmp::parse(bytes).unwrap();
            assert_eq!(packet.get("xmp:Rating").as_deref(), Some("4"));
            assert_eq!(packet.get("crs:Exposure2012").as_deref(), Some("+0.75"));
            assert_eq!(packet.list("lr:hierarchicalSubject").unwrap(), ["Places|Iceland|Harbour"]);
        }
        assert_eq!(sidecar.file_name().unwrap(), "harbour.xmp");
        assert!(!sidecar_path(&jpeg).exists());
        assert_eq!(image::open(&jpeg).unwrap().into_rgb8(), pixels);
        assert_eq!(std::fs::read(&raw).unwrap(), raw_bytes);

        // The desktop runners also provide an independent XMP reader.
        for path in [&jpeg, &sidecar] {
            if let Ok(output) = std::process::Command::new("exiftool")
                .args(["-s3", "-XMP-xmp:Rating", "-XMP-crs:Exposure2012"]).arg(path).output()
            {
                assert!(output.status.success(), "{:?}", output);
                let values = String::from_utf8_lossy(&output.stdout);
                let mut lines = values.lines();
                assert_eq!(lines.next(), Some("4"), "{values}");
                assert_eq!(lines.next().and_then(|line| line.parse::<f64>().ok()), Some(0.75), "{values}");
                println!("ExifTool read the XMP rating and Camera Raw exposure from {}", path.display());
            }
        }
    }

    #[test]
    fn storage_and_field_choices_preserve_existing_metadata() {
        use crate::metadata_policy::KeywordStyle;
        use crate::photo_metadata::Field;

        let temp = tempfile::tempdir().unwrap();
        for (extension, format) in [("jpg", image::ImageFormat::Jpeg), ("png", image::ImageFormat::Png),
            ("tiff", image::ImageFormat::Tiff), ("dng", image::ImageFormat::Tiff)]
        {
            let photo = temp.path().join(format!("still.{extension}"));
            image::RgbImage::from_pixel(24, 20, image::Rgb([18, 51, 89])).save_with_format(&photo, format).unwrap();
            let mut original = Managed { rating: 5, label: "Blue".into(),
                keywords: vec!["Places|Old".into()], ..Default::default() };
            original.details.insert(Field::City, "Reykjavík".into());
            original.settings.set(Param::Exposure, 0.5);
            write_with(&photo, &original, None, WritePolicy::default()).unwrap();
            let bytes = std::fs::read(&photo).unwrap();
            let mut changed = Managed { title: "New title".into(),
                keywords: vec!["Places|New".into()], ..Default::default() };
            changed.details.insert(Field::City, "Do not write".into());
            let policy = WritePolicy {
                jpeg: Placement::Sidecar, png: Placement::Sidecar, tiff: Placement::Sidecar, dng: Placement::Sidecar,
                ratings: false, develop: false, location: false, keyword_style: KeywordStyle::Slash, ..Default::default()
            };
            write_with(&photo, &changed, None, policy).unwrap();
            let packet = crate::imaging::sidecar_xmp::Xmp::parse(&std::fs::read(sidecar_path(&photo)).unwrap()).unwrap();
            assert_eq!(packet.list("dc:subject").unwrap(), ["Places/New"]);
            assert_eq!(packet.list("lr:hierarchicalSubject").unwrap(), ["Places|New"]);
            let (back, _) = read_with(&photo, None, policy).unwrap();
            assert_eq!((back.rating, back.label.as_str(), back.title.as_str()), (5, "Blue", "New title"));
            assert_eq!(back.settings.get(Param::Exposure), 0.5);
            assert_eq!(back.details.get(Field::City), Some("Reykjavík"));
            assert_eq!(back.keywords, ["Places|New"]);
            assert_eq!(std::fs::read(&photo).unwrap(), bytes, "{extension} writes only its sidecar");
        }
    }

    #[test]
    fn opting_in_embeds_the_corrected_capture_time_and_gps() {
        use crate::geo::{Gps, Provenance};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("clock.jpg");
        image::RgbImage::from_pixel(24, 20, image::Rgb([34, 67, 89])).save(&path).unwrap();
        let date = CaptureTime::parse_metadata("2026-06-17T15:43:26+02:00").unwrap();
        let gps = Location { gps: Gps::new(48.5, -3.25), source: Provenance::User };
        let policy = WritePolicy { jpeg: Placement::Embedded, embed_capture: true, ..Default::default() };
        write_corrections(&path, SidecarEdit { date: Some(Some(date)), location: Some(Some(gps)) }, policy).unwrap();
        assert!(!sidecar_path(&path).exists());
        let embedded = crate::imaging::metadata_file::read(&path).unwrap().xmp.unwrap();
        let packet = crate::imaging::sidecar_xmp::Xmp::parse(&embedded).unwrap();
        assert_eq!(packet.get("exif:DateTimeOriginal").as_deref(), Some("2026-06-17T15:43:26+02:00"));
        let (read, _) = read_with(&path, None, policy).unwrap();
        assert_eq!((read.capture_time, read.location), (Some(date), Some(gps)));
    }
}
