//! Lens corrections and Transform (L21): their settings, the lens profile for a photo, and
//! the parts of the correction that work pixel by pixel.
//!
//! - **The profile** comes from the Lensfun database (`assets/lensfun`, CC BY-SA 3.0), read by
//!   [`super::lensfun`]. A photo's lens is the one its EXIF names, on the camera it names; a
//!   different lens can be chosen by hand.
//! - **Distortion, chromatic aberration and the transform** move pixels: they are part of the
//!   geometry stage ([`super::geometry::Warp`]), with crop and straighten.
//! - **Vignetting** (the profile's and the manual one) is a gain on the light a pixel
//!   recorded, and **Defringe** takes the colour out of purple and green edges. Both are here,
//!   and the develop pipeline calls them for each pixel.
//!
//! The manual sliders' strengths and the defringe are Laika's own, not Lightroom's.

use std::path::PathBuf;
use std::sync::OnceLock;

use super::develop::{Param, Settings};
use super::lensfun::{Correction, Database, Shot};
pub use super::perspective::Rectify;

/// The Lens corrections panel's settings that aren't sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensSettings {
    /// The panel's switch: off leaves everything as set but applies none of it.
    pub on: bool,
    /// Enable profile corrections.
    pub profile: bool,
    /// The lens whose profile to use, by its id in the database. 0 takes the lens EXIF names.
    pub lens: u32,
    /// Remove chromatic aberration.
    pub remove_ca: bool,
    /// Which hues Defringe takes for purple and for green fringes: two ends, 0 to 100.
    pub purple_hue: (f32, f32),
    pub green_hue: (f32, f32),
}

/// Lightroom's resting hue ranges.
pub const PURPLE_HUE: (f32, f32) = (30.0, 70.0);
pub const GREEN_HUE: (f32, f32) = (40.0, 60.0);

impl Default for LensSettings {
    fn default() -> Self {
        LensSettings { on: true, profile: false, lens: 0, remove_ca: false, purple_hue: PURPLE_HUE, green_hue: GREEN_HUE }
    }
}

/// What Upright goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UprightMode {
    #[default]
    Off,
    /// A balanced correction: whatever the photo clearly supports, kept moderate.
    Auto,
    /// Level only.
    Level,
    /// Level, and verticals made vertical.
    Vertical,
    /// Level, verticals vertical and horizontals horizontal.
    Full,
    /// From lines drawn on the photo.
    Guided,
}

impl UprightMode {
    pub const ALL: [UprightMode; 6] =
        [UprightMode::Off, UprightMode::Auto, UprightMode::Guided, UprightMode::Level, UprightMode::Vertical, UprightMode::Full];

    pub fn id(self) -> &'static str {
        match self {
            UprightMode::Off => "off",
            UprightMode::Auto => "auto",
            UprightMode::Level => "level",
            UprightMode::Vertical => "vertical",
            UprightMode::Full => "full",
            UprightMode::Guided => "guided",
        }
    }

    pub fn from_id(id: &str) -> Option<UprightMode> {
        UprightMode::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            UprightMode::Off => "Off",
            UprightMode::Auto => "Auto",
            UprightMode::Level => "Level",
            UprightMode::Vertical => "Vertical",
            UprightMode::Full => "Full",
            UprightMode::Guided => "Guided",
        }
    }

    /// Camera Raw's `PerspectiveUpright` number for the mode.
    pub fn crs(self) -> u8 {
        match self {
            UprightMode::Off => 0,
            UprightMode::Auto => 1,
            UprightMode::Full => 2,
            UprightMode::Level => 3,
            UprightMode::Vertical => 4,
            UprightMode::Guided => 5,
        }
    }

    pub fn from_crs(value: u8) -> Option<UprightMode> {
        UprightMode::ALL.into_iter().find(|mode| mode.crs() == value)
    }
}

/// The most guides Guided Upright takes.
pub const MAX_GUIDES: usize = 4;

/// The Transform panel's settings that aren't sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformSettings {
    /// The panel's switch.
    pub on: bool,
    pub upright: UprightMode,
    /// What Upright worked out, from the photo or from the guides. It is kept with the
    /// settings: working it out again could give another answer after other edits.
    pub rectify: Rectify,
    /// Guided Upright's lines: each `[x0, y0, x1, y1]` on the photo before Upright (after the
    /// lens corrections), from its centre, in half-diagonals.
    pub guides: [[f32; 4]; MAX_GUIDES],
    pub guide_count: u8,
    /// Constrain Crop: keep the crop on the part of the canvas the photo still covers.
    pub constrain: bool,
}

impl Default for TransformSettings {
    fn default() -> Self {
        TransformSettings {
            on: true,
            upright: UprightMode::Off,
            rectify: Rectify::NONE,
            guides: [[0.0; 4]; MAX_GUIDES],
            guide_count: 0,
            constrain: false,
        }
    }
}

impl TransformSettings {
    pub fn guides(&self) -> &[[f32; 4]] {
        &self.guides[..(self.guide_count as usize).min(MAX_GUIDES)]
    }

    pub fn set_guides(&mut self, guides: &[[f32; 4]]) {
        self.guides = [[0.0; 4]; MAX_GUIDES];
        self.guide_count = guides.len().min(MAX_GUIDES) as u8;
        self.guides[..self.guide_count as usize].copy_from_slice(&guides[..self.guide_count as usize]);
    }

    /// The Upright correction in force, if any.
    pub fn upright_rectify(&self) -> Option<Rectify> {
        (self.on && self.upright != UprightMode::Off && !self.rectify.is_none()).then_some(self.rectify)
    }
}

// ---------------------------------------------------------------------------------------------
// The photo's lens
// ---------------------------------------------------------------------------------------------

/// What a file's EXIF says about the camera and lens it was taken with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShotInfo {
    /// Make and model, as EXIF gives them.
    pub camera: String,
    pub lens: String,
    /// Focal length in millimetres.
    pub focal: Option<f32>,
    /// The same on a 36 × 24 mm frame.
    pub focal35: Option<f32>,
    pub aperture: Option<f32>,
    /// Subject distance in metres.
    pub distance: Option<f32>,
    /// The RAW decoder has already applied the lens corrections the camera wrote into the
    /// file (Olympus, Panasonic, Fujifilm and others do): a profile on top would correct twice.
    pub built_in: bool,
}

/// Half the diagonal of a 36 × 24 mm frame, in millimetres.
const HALF_DIAGONAL_35: f32 = 21.633;

static DATABASE: OnceLock<(Option<PathBuf>, Result<Database, String>)> = OnceLock::new();
#[cfg(any(target_os = "macos", target_os = "linux"))]
static CONFIGURED_FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn configure_folder(folder: Option<PathBuf>) {
    let _ = CONFIGURED_FOLDER.set(folder);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn active_folder() -> Option<&'static std::path::Path> {
    DATABASE.get().and_then(|(folder, _)| folder.as_deref())
}

/// The Lensfun database, read once. `None` when its folder can't be found or read: profile
/// corrections are then unavailable and everything else works.
pub fn database() -> Option<&'static Database> {
    database_result().ok()
}

pub(crate) const PROFILES_UNAVAILABLE: &str = "Lens profiles are unavailable. Manual lens corrections still work.";

pub(crate) fn database_result() -> Result<&'static Database, &'static String> {
    DATABASE.get_or_init(|| {
        let dirs = database_dirs();
        let Some(found) = dirs.iter().find(|dir| dir.is_dir()) else {
            let paths = dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>().join(", ");
            return (None, Err(format!("Lensfun data directory not found. Checked {paths}")));
        };
        let database = Database::load_dir(found).and_then(|database| {
            if database.lenses().is_empty() {
                Err(format!("{} contains no lens profiles", found.display()))
            } else {
                Ok(database)
            }
        });
        (Some(found.clone()), database)
    }).1.as_ref()
}

/// Where the database may be: where `LAIKA_LENSFUN` says, in the app bundle, or in the
/// source tree (a `cargo run` or a test).
fn database_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    dirs.extend(crate::runtime_options::EnvSwitch::Lensfun.path());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    dirs.extend(CONFIGURED_FOLDER.get().and_then(|folder| folder.clone()));
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut source_build = cfg!(test) || !cfg!(any(target_os = "linux", target_os = "macos"));
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
    {
        dirs.push(bin_dir.join("lensfun"));
        if bin_dir.ends_with("Contents/MacOS") && let Some(contents) = bin_dir.parent() {
            dirs.push(contents.join("Resources").join("lensfun"));
        } else {
            // Cargo's profile directory also works for custom target directories. An
            // installed build should report missing resources even on a developer machine.
            let profile_dir = if bin_dir.ends_with("deps") { bin_dir.parent().unwrap_or(bin_dir) } else { bin_dir };
            source_build |= profile_dir.join(".fingerprint").is_dir();
        }
    }
    if source_build {
        dirs.push(source.join("assets").join("lensfun"));
    }
    dirs
}

/// A photo's lens profile: which lens, and what it corrects for this shot.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: u32,
    pub maker: String,
    pub model: String,
    /// Found from EXIF, rather than chosen by hand.
    pub from_exif: bool,
    pub correction: Correction,
}

impl Profile {
    pub fn name(&self) -> String {
        if self.model.to_lowercase().starts_with(&self.maker.to_lowercase()) {
            self.model.clone()
        } else {
            format!("{} {}", self.maker, self.model)
        }
    }
}

pub(crate) fn recognizes_exif(camera: &str, lens: &str) -> bool {
    !lens.trim().is_empty() && database().is_some_and(|db| {
        db.find_lens(db.find_camera(camera), lens).is_some()
    })
}

/// The profile for a shot: the lens `chosen` (an id), or with 0 the one EXIF names. `aspect`
/// is the photo's long side over its short side. `None` when there is no database, no such
/// lens, or EXIF names none that the database knows.
pub fn profile(shot: Option<&ShotInfo>, chosen: u32, aspect: f32) -> Option<Profile> {
    let database = database()?;
    let camera = shot.and_then(|shot| database.find_camera(&shot.camera));
    let (lens, from_exif) = if chosen != 0 {
        (database.lens_by_id(chosen)?, false)
    } else {
        (database.find_lens(camera, &shot?.lens)?, true)
    };
    // The camera's crop factor: the database's, or what EXIF's two focal lengths imply, or
    // the one the lens was calibrated on.
    let implied = shot.and_then(|shot| Some(shot.focal35? / shot.focal?)).filter(|f| f.is_finite() && (0.3..=12.0).contains(f));
    let crop_factor = camera.map(|camera| camera.crop_factor).or(implied).unwrap_or(lens.crop_factor);
    let focal = shot.and_then(|shot| shot.focal).or_else(|| shot.and_then(|shot| shot.focal35).map(|f| f / crop_factor));
    let shot = Shot {
        // Without a focal length the correction is the lens's at its widest calibration.
        focal: focal.unwrap_or(0.0),
        aperture: shot.and_then(|shot| shot.aperture),
        distance: shot.and_then(|shot| shot.distance),
        crop_factor,
        aspect: aspect.max(1.0 / aspect.max(1e-6)),
    };
    Some(Profile { id: lens.id(), maker: lens.maker.clone(), model: lens.model.clone(), from_exif, correction: lens.correction(&shot) })
}

/// A shot's focal length in half-diagonals of its frame, for the perspective maths.
pub fn focal_in_half_diagonals(shot: Option<&ShotInfo>) -> Option<f32> {
    let shot = shot?;
    let focal35 = shot.focal35.or_else(|| {
        let camera = database()?.find_camera(&shot.camera)?;
        Some(shot.focal? * camera.crop_factor)
    })?;
    (focal35.is_finite() && focal35 > 4.0).then_some(focal35 / HALF_DIAGONAL_35)
}

// ---------------------------------------------------------------------------------------------
// Vignetting
// ---------------------------------------------------------------------------------------------

/// Lens vignetting, the profile's and the manual one: what the light a pixel recorded is
/// multiplied by, going by how far the pixel is from the middle of the photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensGain {
    pub(crate) centre: (f32, f32),
    /// One over the half-diagonal in pixels.
    pub(crate) per_pixel: f32,
    /// The profile's falloff and how much of it to undo (0 to 2).
    pub(crate) falloff: [f32; 3],
    pub(crate) amount: f32,
    /// The manual one: stops at the corner (either way), and the radius it starts from.
    pub(crate) stops: f32,
    pub(crate) start: f32,
}

impl LensGain {
    /// For a photo `full` pixels in size. `None` when nothing asks for a gain.
    pub fn new(settings: &Settings, correction: Option<&Correction>, full: (f32, f32)) -> Option<LensGain> {
        if !settings.lens.on {
            return None;
        }
        let falloff = correction.filter(|_| settings.lens.profile).and_then(|c| c.vignetting);
        let amount = if falloff.is_some() { settings.get(Param::LensProfileVignetting) / 100.0 } else { 0.0 };
        let manual = settings.get(Param::LensVignetting) / 100.0;
        if amount == 0.0 && manual == 0.0 {
            return None;
        }
        Some(LensGain {
            centre: (full.0 / 2.0, full.1 / 2.0),
            per_pixel: 2.0 / (full.0 * full.0 + full.1 * full.1).sqrt().max(1.0),
            falloff: falloff.unwrap_or([0.0; 3]),
            amount,
            // A stop and a half at the corner at ±100.
            stops: manual * 1.5,
            // Midpoint 0 starts at the centre, 100 four fifths of the way to the corner.
            start: settings.get(Param::LensVignettingMidpoint) / 100.0 * 0.8,
        })
    }

    /// The gain for the pixel at `(x, y)` of the whole photo.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = ((x - self.centre.0) * self.per_pixel, (y - self.centre.1) * self.per_pixel);
        let r2 = dx * dx + dy * dy;
        let mut gain = 1.0;
        if self.amount != 0.0 {
            let [k1, k2, k3] = self.falloff;
            let recorded = (1.0 + r2 * (k1 + r2 * (k2 + r2 * k3))).clamp(0.05, 4.0);
            gain *= 1.0 + self.amount * (1.0 / recorded - 1.0);
        }
        if self.stops != 0.0 {
            let t = ((r2.sqrt() - self.start) / (1.0 - self.start)).clamp(0.0, 1.0);
            gain *= (self.stops * t * t * std::f32::consts::LN_2).exp();
        }
        gain.max(0.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Defringe
// ---------------------------------------------------------------------------------------------

/// Takes the colour out of purple and green fringes: pixels of those hues beside a strong
/// edge, where a lens's colours come apart along the axis.
#[derive(Clone, Copy, Debug)]
pub struct Defringe {
    pub(crate) purple: f32,
    pub(crate) green: f32,
    pub(crate) purple_hue: (f32, f32),
    pub(crate) green_hue: (f32, f32),
}

/// Hue in degrees for a place on the purple scale (0 is blue-violet, 100 magenta-red) and on
/// the green one (0 is yellow, 100 cyan).
pub fn purple_degrees(v: f32) -> f32 {
    230.0 + v.clamp(0.0, 100.0) * 1.2
}

pub fn green_degrees(v: f32) -> f32 {
    60.0 + v.clamp(0.0, 100.0) * 1.2
}

impl Defringe {
    pub fn new(settings: &Settings) -> Option<Defringe> {
        let (purple, green) = (settings.get(Param::DefringePurple) / 20.0, settings.get(Param::DefringeGreen) / 20.0);
        if !settings.lens.on || (purple <= 0.0 && green <= 0.0) {
            return None;
        }
        let ordered = |(a, b): (f32, f32)| (a.min(b), a.max(b));
        let (p, g) = (ordered(settings.lens.purple_hue), ordered(settings.lens.green_hue));
        Some(Defringe {
            purple,
            green,
            purple_hue: (purple_degrees(p.0), purple_degrees(p.1)),
            green_hue: (green_degrees(g.0), green_degrees(g.1)),
        })
    }

    /// `v` with a fringe's colour taken out. `edge` is how far the pixel's brightness stands
    /// from its surroundings (0 to 1): a fringe sits beside a strong edge.
    pub fn apply(&self, v: [f32; 3], edge: f32) -> [f32; 3] {
        let (max, min) = (v[0].max(v[1]).max(v[2]), v[0].min(v[1]).min(v[2]));
        let chroma = max - min;
        if chroma < 0.02 {
            return v;
        }
        let near_edge = smooth(0.015, 0.09, edge.abs());
        if near_edge <= 0.0 {
            return v;
        }
        let hue = if max == v[0] {
            60.0 * ((v[1] - v[2]) / chroma).rem_euclid(6.0)
        } else if max == v[1] {
            60.0 * ((v[2] - v[0]) / chroma + 2.0)
        } else {
            60.0 * ((v[0] - v[1]) / chroma + 4.0)
        };
        // Inside the range in full, fading out over 15° either side.
        let within = |(lo, hi): (f32, f32)| {
            let outside = if hue < lo { lo - hue } else if hue > hi { hue - hi } else { 0.0 };
            1.0 - smooth(0.0, 15.0, outside)
        };
        let take = (self.purple * within(self.purple_hue) + self.green * within(self.green_hue)).min(1.0) * near_edge;
        if take <= 0.0 {
            return v;
        }
        let grey = super::luma(v);
        v.map(|c| grey + (c - grey) * (1.0 - take))
    }
}

// ---------------------------------------------------------------------------------------------
// Chromatic aberration, measured
// ---------------------------------------------------------------------------------------------

/// Lateral chromatic aberration measured from the photo itself, for lenses without a profile:
/// how much larger or smaller the red and the blue image are than the green one. In the form
/// the geometry stage takes: for red, then blue, `r_channel = r_green * P(r_green)`.
///
/// Along lines out from the centre, an edge in green is looked for again in red and in blue;
/// how far each has slipped, against how far out the edge is, gives the difference in size.
/// `None` when the photo has too few clear edges away from its centre to go by.
pub fn measure_fringe(source: &super::SourceImage) -> Option<[[f32; 5]; 2]> {
    let (w, h) = (source.width as usize, source.height as usize);
    if w < 64 || h < 64 {
        return None;
    }
    let rgb = &source.rgb;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let half_diagonal = (cx * cx + cy * cy).sqrt();
    let channel = |c: usize, x: f32, y: f32| -> f32 {
        let (x, y) = ((x - 0.5).clamp(0.0, (w - 1) as f32), (y - 0.5).clamp(0.0, (h - 1) as f32));
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| rgb[(y * w + x) * 3 + c] as f32;
        (at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx) * (1.0 - fy) + (at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx) * fy
    };
    // Edges that cross the line from the centre, from a third of the way out: nearer in, the
    // slip is too small to read. The strongest few thousand are measured.
    const REACH: f32 = 9.0; // pixels either side of the edge
    const STEP: f32 = 0.25;
    let stride = (w.max(h) / 500).max(2);
    let mut edges: Vec<(f32, f32, f32)> = Vec::new();
    for y in (8..h - 8).step_by(stride) {
        for x in (8..w - 8).step_by(stride) {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - cx, py - cy);
            let r = (dx * dx + dy * dy).sqrt();
            if r < half_diagonal * 0.33 || r > half_diagonal * 0.97 {
                continue;
            }
            let (ux, uy) = (dx / r, dy / r);
            let across = (channel(1, px + ux * 1.5, py + uy * 1.5) - channel(1, px - ux * 1.5, py - uy * 1.5)).abs();
            if across >= 30.0 {
                edges.push((across, px, py));
            }
        }
    }
    if edges.len() < 150 {
        return None;
    }
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    edges.truncate(6000);
    let samples = (2.0 * REACH / STEP) as usize + 1;
    let window = (5.0 / STEP) as isize; // compare over 5 px either side, wider than a soft edge
    let reach = (2.5 / STEP) as isize; // look for a slip of up to 2.5 px
    // (slip in pixels, radius in pixels) for red and for blue.
    let mut slips: [Vec<(f32, f32)>; 2] = [Vec::new(), Vec::new()];
    for &(_, px, py) in &edges {
        let (dx, dy) = (px - cx, py - cy);
        let r = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / r, dy / r);
        // Each channel along the line, and its slope: an edge is a peak in the slope, whatever
        // the colours either side of it are.
        let along = |c: usize| -> Vec<f32> {
            (0..=samples).map(|i| channel(c, px + ux * (i as f32 - samples as f32 / 2.0) * STEP, py + uy * (i as f32 - samples as f32 / 2.0) * STEP)).collect()
        };
        let slope = |line: &[f32]| -> Vec<f32> { line.windows(2).map(|pair| pair[1] - pair[0]).collect() };
        let green = along(1);
        let green_slope = slope(&green);
        let mid = (samples / 2) as isize;
        // A pixel's worth of samples: the baseline for green's own slope below.
        let pixel = (1.0 / STEP) as isize;
        for (which, c) in [0usize, 2].into_iter().enumerate() {
            let other = along(c);
            let other_slope = slope(&other);
            let score = |shift: isize| -> f32 {
                let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
                for k in -window..=window {
                    let (a, b) = (green_slope[(mid + k) as usize], other_slope[(mid + k + shift) as usize]);
                    ab += a * b;
                    aa += a * a;
                    bb += b * b;
                }
                if aa <= 0.0 || bb <= 0.0 { 0.0 } else { ab / (aa * bb).sqrt() }
            };
            let scores: Vec<f32> = (-reach..=reach).map(score).collect();
            let (best, &peak) = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
            // The same edge, clearly, and not at the end of the search.
            if peak < 0.9 || best == 0 || best == scores.len() - 1 {
                continue;
            }
            // The rest of the slip, a fraction of a step. Near the edge the other channel is
            // green, as strong and as bright as it happens to be there, moved a little:
            // other = a·green − a·slip·green' + b. Fitting a, a·slip and b gives the slip.
            let shift = best as isize - reach;
            let mut normal = [[0.0f64; 4]; 3];
            for k in -window..=window {
                let at = mid + k;
                let g = green[at as usize] as f64;
                let dg = (green[(at + pixel) as usize] - green[(at - pixel) as usize]) as f64 / (2 * pixel) as f64;
                let o = other[(at + shift) as usize] as f64;
                let row = [g, dg, 1.0];
                for i in 0..3 {
                    for j in 0..3 {
                        normal[i][j] += row[i] * row[j];
                    }
                    normal[i][3] += row[i] * o;
                }
            }
            let Some([gain, moved, _]) = solve3(normal) else { continue };
            if gain.abs() < 0.2 {
                continue;
            }
            let fine = (-moved / gain).clamp(-2.0, 2.0) as f32;
            slips[which].push(((shift as f32 + fine) * STEP, r));
        }
    }
    let fit = |found: &[(f32, f32)]| -> Option<f32> {
        if found.len() < 100 {
            return None;
        }
        // The slip grows with the radius: its slope, by the median first and then a fit of
        // the edges that agree with it.
        let mut slopes: Vec<f32> = found.iter().map(|(slip, r)| slip / r).collect();
        slopes.sort_by(f32::total_cmp);
        let median = slopes[slopes.len() / 2];
        let tolerance = 0.6 / half_diagonal; // about half a pixel at the corner
        let (mut sr, mut rr) = (0.0f64, 0.0f64);
        for &(slip, r) in found.iter().filter(|(slip, r)| (slip / r - median).abs() <= tolerance) {
            sr += (slip * r) as f64;
            rr += (r * r) as f64;
        }
        (rr > 0.0).then(|| (sr / rr) as f32)
    };
    let (red, blue) = (fit(&slips[0])?, fit(&slips[1])?);
    Some([[1.0 + red, 0.0, 0.0, 0.0, 0.0], [1.0 + blue, 0.0, 0.0, 0.0, 0.0]])
}

/// Solve three equations in three unknowns, given as rows `[a, b, c, right-hand side]`.
fn solve3(mut m: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let pivot = (col..3).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-9 {
            return None;
        }
        m.swap(col, pivot);
        for row in 0..3 {
            if row != col {
                let k = m[row][col] / m[col][col];
                for j in col..4 {
                    m[row][j] -= k * m[col][j];
                }
            }
        }
    }
    Some([m[0][3] / m[0][0], m[1][3] / m[1][1], m[2][3] / m[2][2]])
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The profile's vignetting is undone in proportion to its amount; the manual one works
    /// from its midpoint outwards and leaves the centre alone.
    #[test]
    fn vignetting_gain_grows_towards_the_corner() {
        let correction = Correction { vignetting: Some([-0.3, 0.0, 0.0]), ..Correction::default() };
        let mut settings = Settings::default();
        assert!(LensGain::new(&settings, Some(&correction), (600.0, 400.0)).is_none(), "the profile is off");
        settings.lens.profile = true;
        let gain = LensGain::new(&settings, Some(&correction), (600.0, 400.0)).expect("a profile with vignetting");
        assert!((gain.at(300.0, 200.0) - 1.0).abs() < 1e-5, "the centre is left alone");
        // The corner was recorded at 0.7 of its light.
        assert!((gain.at(0.0, 0.0) - 1.0 / 0.7).abs() < 1e-3, "{}", gain.at(0.0, 0.0));
        assert!(gain.at(150.0, 100.0) > 1.0 && gain.at(150.0, 100.0) < gain.at(0.0, 0.0));
        // Half the amount undoes half of it; none, none.
        settings.set(Param::LensProfileVignetting, 50.0);
        let half = LensGain::new(&settings, Some(&correction), (600.0, 400.0)).unwrap();
        assert!((half.at(0.0, 0.0) - (1.0 + 0.5 * (1.0 / 0.7 - 1.0))).abs() < 1e-3);
        settings.set(Param::LensProfileVignetting, 0.0);
        assert!(LensGain::new(&settings, Some(&correction), (600.0, 400.0)).is_none());
        // By hand: +100 is a stop and a half at the corner, nothing inside the midpoint.
        settings.set(Param::LensVignetting, 100.0);
        let manual = LensGain::new(&settings, None, (600.0, 400.0)).unwrap();
        assert!((manual.at(0.0, 0.0) - 2f32.powf(1.5)).abs() < 1e-2);
        assert_eq!(manual.at(300.0, 200.0), 1.0);
        assert_eq!(manual.at(300.0 + 0.39 * 360.0, 200.0), 1.0, "inside the midpoint");
        settings.set(Param::LensVignetting, -100.0);
        assert!(LensGain::new(&settings, None, (600.0, 400.0)).unwrap().at(0.0, 0.0) < 0.4);
        // The panel's switch turns all of it off.
        settings.lens.on = false;
        assert!(LensGain::new(&settings, Some(&correction), (600.0, 400.0)).is_none());
    }

    /// A purple pixel beside an edge loses its colour; the same pixel in a flat area, a blue
    /// sky and a neutral edge are left alone.
    #[test]
    fn defringe_takes_purple_and_green_edges_only() {
        let mut settings = Settings::default();
        assert!(Defringe::new(&settings).is_none());
        settings.set(Param::DefringePurple, 20.0);
        let defringe = Defringe::new(&settings).unwrap();
        let purple = [0.6, 0.3, 0.7];
        let out = defringe.apply(purple, 0.2);
        assert!(out[0].max(out[2]) - out[1] < 0.02, "the fringe is grey: {out:?}");
        assert!((crate::imaging::luma(out) - crate::imaging::luma(purple)).abs() < 1e-4, "as bright as it was");
        assert_eq!(defringe.apply(purple, 0.0), purple, "no edge, no fringe");
        let sky = [0.3, 0.5, 0.9];
        assert_eq!(defringe.apply(sky, 0.2), sky, "blue is not purple");
        let green = [0.3, 0.7, 0.35];
        assert_eq!(defringe.apply(green, 0.2), green, "green is its own slider");
        settings.set(Param::DefringeGreen, 10.0);
        let both = Defringe::new(&settings).unwrap().apply(green, 0.2);
        let kept = (both[1] - both[0]) / (green[1] - green[0]);
        assert!((0.4..0.6).contains(&kept), "half the amount takes half the colour: {kept}");
        // A narrower purple range lets this purple go.
        settings.lens.purple_hue = (90.0, 100.0);
        assert_eq!(Defringe::new(&settings).unwrap().apply(purple, 0.2), purple);
    }

    /// A photo whose red image is `red` times the size of its green one and whose blue is
    /// `blue` times it: soft-edged discs on a grid, as a lens draws them.
    pub(crate) fn fringed(w: usize, h: usize, red: f32, blue: f32) -> crate::imaging::SourceImage {
        let scene = |x: f32, y: f32| -> f32 {
            let (gx, gy) = ((x / 36.0).fract() - 0.5, (y / 36.0).fract() - 0.5);
            let d = (gx * gx + gy * gy).sqrt() * 36.0;
            let t = ((11.5 - d) / 3.0).clamp(0.0, 1.0);
            0.15 + 0.7 * t * t * (3.0 - 2.0 * t)
        };
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 + 0.5 - w as f32 / 2.0, y as f32 + 0.5 - h as f32 / 2.0);
                // A channel k times as large shows at (x, y) what the scene has at (x, y) / k.
                let at = |k: f32| scene(w as f32 / 2.0 + dx / k, h as f32 / 2.0 + dy / k);
                rgb.extend([at(red), at(1.0), at(blue)].map(|v| (v * 255.0 + 0.5) as u8));
            }
        }
        crate::imaging::SourceImage { width: w as u32, height: h as u32, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
    }

    /// A photo whose red image is a little larger than its green one and whose blue is a
    /// little smaller: the measurement finds both sizes.
    #[test]
    fn fringes_are_measured_from_the_photo() {
        let (w, h) = (900usize, 600usize);
        let (red, blue) = (1.0016f32, 0.9990f32);
        let source = fringed(w, h, red, blue);
        let [found_red, found_blue] = measure_fringe(&source).expect("plenty of edges");
        assert!((found_red[0] - red).abs() < 0.0002, "red {} against {red}", found_red[0]);
        assert!((found_blue[0] - blue).abs() < 0.0002, "blue {} against {blue}", found_blue[0]);
        // Nothing to go by in a flat photo.
        let flat = crate::imaging::SourceImage { rgb: vec![128; w * h * 3], ..source };
        assert!(measure_fringe(&flat).is_none());
    }

    /// What real files' EXIF finds in the database: `LENS_SAMPLES=<dir> cargo test
    /// real_files_find_their_lens -- --ignored --nocapture`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_files_find_their_lens() {
        let dir = PathBuf::from(std::env::var("LENS_SAMPLES").expect("set LENS_SAMPLES to a folder of photos"));
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let Some(shot) = crate::imaging::macos::shot_info(&path) else { continue };
            let found = profile(Some(&shot), 0, 1.5);
            let camera = database().and_then(|db| db.find_camera(&shot.camera)).map(|c| format!("{} {} (crop {})", c.maker, c.model, c.crop_factor));
            println!("  the decoder corrects the lens itself: {}", crate::imaging::raw::is_raw(&path) && crate::imaging::raw::corrects_lens(&path));
            println!("{}\n  exif: {shot:?}\n  camera: {camera:?}\n  profile: {:?}", path.display(), found.map(|p| (p.name(), p.correction)));
        }
    }

    /// A check of the profiles against the camera makers' own corrections. Some cameras
    /// write their lens correction into the RAW file, and Apple's decoder applies it. Decoded
    /// without it and corrected with the Lensfun profile instead, the photo should land where
    /// the maker's correction puts it, up to an overall zoom.
    /// `LENS_SAMPLES=<dir> cargo test profiles_agree_with_the_makers -- --ignored --nocapture`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn profiles_agree_with_the_makers() {
        use crate::imaging::geometry::{Crop, Warp, apply};
        use crate::imaging::{Developed, Histogram, raw};
        let dir = PathBuf::from(std::env::var("LENS_SAMPLES").expect("set LENS_SAMPLES to a folder of photos"));
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if !raw::is_raw(&path) || !raw::corrects_lens(&path) {
                continue;
            }
            let Some(shot) = crate::imaging::macos::shot_info(&path) else { continue };
            let (w, h, makers) = raw::decode_with_lens_correction(&path, 1200, true).unwrap();
            let (w2, h2, plain) = raw::decode_with_lens_correction(&path, 1200, false).unwrap();
            assert_eq!((w, h), (w2, h2));
            let Some(found) = profile(Some(&shot), 0, w.max(h) as f32 / w.min(h) as f32) else {
                println!("{}: no profile", path.display());
                continue;
            };
            let developed = |rgb: &[u8]| Developed {
                width: w,
                height: h,
                bgra: rgb.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 255]).collect(),
                histogram: Histogram::empty(),
            };
            let mut settings = Settings::default();
            settings.lens.profile = true;
            let correction = Correction { tca: None, vignetting: None, ..found.correction };
            let ours = apply(&developed(&plain), &Crop::default(), &Warp::new(&settings, Some(&correction), None, w as f32, h as f32));
            // The mean difference in green from the maker's version, at the best overall zoom,
            // over the middle of the frame (the edges differ in how much each keeps).
            let makers = developed(&makers);
            let differ = |candidate: &Developed| -> (f32, f32) {
                let mut best = (f32::MAX, 1.0f32);
                for step in -40..=40 {
                    let zoom = 1.0 + step as f32 * 0.002;
                    let (mut sum, mut count) = (0.0f64, 0u32);
                    for y in (h / 8..h * 7 / 8).step_by(3) {
                        for x in (w / 8..w * 7 / 8).step_by(3) {
                            let (sx, sy) = (w as f32 / 2.0 + (x as f32 - w as f32 / 2.0) * zoom, h as f32 / 2.0 + (y as f32 - h as f32 / 2.0) * zoom);
                            let (ix, iy) = (sx.round() as i64, sy.round() as i64);
                            if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
                                continue;
                            }
                            let a = makers.bgra[((y * w + x) * 4 + 1) as usize] as f64;
                            let b = candidate.bgra[((iy as u32 * w + ix as u32) * 4 + 1) as usize] as f64;
                            sum += (a - b).abs();
                            count += 1;
                        }
                    }
                    let mean = (sum / count.max(1) as f64) as f32;
                    if mean < best.0 {
                        best = (mean, zoom);
                    }
                }
                best
            };
            if let Ok(out) = std::env::var("LENS_OUT") {
                let stem = path.file_stem().unwrap().to_string_lossy().to_string();
                for (name, d) in [("makers", &makers), ("plain", &developed(&plain)), ("ours", &ours)] {
                    let rgb: Vec<u8> = d.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
                    image::RgbImage::from_raw(d.width, d.height, rgb).unwrap().save(format!("{out}/{stem}-{name}.png")).unwrap();
                }
            }
            let (uncorrected, _) = differ(&developed(&plain));
            let (corrected, zoom) = differ(&ours);
            println!(
                "{}\n  {}\n  from the maker's version: uncorrected {uncorrected:.2}/255, with the profile {corrected:.2}/255 (at zoom {zoom:.3})",
                path.display(),
                found.name()
            );
        }
    }

    #[test]
    fn upright_modes_keep_their_names_and_numbers() {
        for mode in UprightMode::ALL {
            assert_eq!(UprightMode::from_id(mode.id()), Some(mode));
            assert_eq!(UprightMode::from_crs(mode.crs()), Some(mode));
        }
        let mut transform = TransformSettings::default();
        transform.set_guides(&[[0.0, -0.5, 0.1, 0.5], [0.3, -0.5, 0.25, 0.5]]);
        assert_eq!(transform.guides().len(), 2);
        assert_eq!(transform.guides()[1], [0.3, -0.5, 0.25, 0.5]);
        assert!(transform.upright_rectify().is_none(), "Upright is off");
    }
}
