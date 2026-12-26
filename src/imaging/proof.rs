//! Soft proofing: what a photo will look like through an output profile, shown on screen, and
//! which of its colours the destination cannot reproduce.
//!
//! A [`Proof`] is made once for a profile, a rendering intent and whether paper and ink are
//! simulated. Making it sends a 33 × 33 × 33 grid of sRGB colours to the destination and back
//! and keeps, for each, the colour the print would show and a measure of how far outside the
//! destination's gamut the colour started. [`Proof::apply`] then only interpolates that table,
//! so proofing a preview costs a few milliseconds.
//!
//! The develop pipeline hands over 8-bit sRGB (there is no wide-gamut working space until
//! L29), so the proof starts from sRGB and its result is sRGB again, for a display taken to
//! be sRGB. A print colour the display could not show is clipped to it.
//!
//! The path of one colour:
//!
//! 1. sRGB to the profile connection space, XYZ under D50.
//! 2. To the device, through the profile's perceptual table for [`Intent::Perceptual`] or its
//!    colorimetric one for [`Intent::Relative`], with black point compensation either way, as
//!    Lightroom always does: a straight-line scaling in XYZ that puts the photo's black on the
//!    darkest black the table tells apart, so shadows compress instead of blocking up. For the
//!    colorimetric table that black is what black comes back as from a trip to the device;
//!    for the perceptual one it is found as Adobe's method finds it, from where a ramp of
//!    greys stops coming back flat (zero for a table that scales black itself).
//! 3. Back from the device through the colorimetric table: the colour of the print, measured
//!    against its paper. Without simulation that is scaled, channel by channel in XYZ, so
//!    that what the print makes of white and of black land exactly on the display's white and
//!    black, and only the gamut's squeeze is left to see. With simulation it is left as it
//!    is and scaled by the paper's own white instead (the profile's media white point), so
//!    the paper's tint and the ink's weak black show.
//! 4. To sRGB.
//!
//! The gamut measure is the round trip LittleCMS uses: a colour (after black point
//! compensation, so deep shadows are not all marked merely because paper black is not zero)
//! goes to the device and back twice through the colorimetric tables, whatever the intent.
//! The second trip starts from a colour the device has just made, so what it moves is the
//! table's own looseness; a colour is out of gamut when the first trip moved it 5 ΔE further
//! than that. (LittleCMS judges the two errors by their ratio when both are large. On a
//! coarse table that passes saturated reds and yellows the first trip moved by 25 ΔE, so
//! the difference is used here.) A profile that is only a matrix and tone curves is exact, so
//! its test is exact too: the colour is out when one of its linear device channels would be
//! below zero or above one. A grey destination holds no colour at all, so nothing is marked
//! for it; the proof itself shows the loss.
//!
//! moxcms reads the profile; the tables are evaluated here. moxcms can only build a whole
//! transform between two profiles, resampled onto its own grid, with no black point
//! compensation and no absolute colorimetry. Evaluating the profile's own curves and tables
//! directly keeps every step above exact, and agrees with LittleCMS to a level or two.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use super::space::Target;
use moxcms::{ColorProfile, DataColorSpace, LutStore, LutType, LutWarehouse, ProfileClass, ProfileText, ProfileVersion, ToneReprCurve};

use super::par_lines;

/// How colours outside the destination's gamut are brought into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Intent {
    /// The whole range is compressed so that the relations between colours survive.
    #[default]
    Perceptual,
    /// Colours the destination holds stay as they are; the rest go to its edge.
    Relative,
}

impl Intent {
    pub fn id(self) -> &'static str {
        match self {
            Intent::Perceptual => "perceptual",
            Intent::Relative => "relative",
        }
    }

    pub fn from_id(id: &str) -> Option<Intent> {
        [Intent::Perceptual, Intent::Relative].into_iter().find(|intent| intent.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Intent::Perceptual => "Perceptual",
            Intent::Relative => "Relative",
        }
    }
}

/// The kind of device a profile describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Rgb,
    Cmyk,
    Gray,
}

/// A profile that can be proofed to.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileInfo {
    pub path: PathBuf,
    /// The profile's own description, or the file's name when it has none.
    pub name: String,
    pub space: Space,
}

/// The colour out-of-gamut pixels are painted, as RGB. Lightroom marks the destination's
/// gamut in red too.
pub const WARNING: [u8; 3] = [255, 0, 0];

/// A profile file larger than this is not read: real ones are a few megabytes at most.
const LARGEST_PROFILE: u64 = 64 << 20;

/// What a profile file is, or `None` when it cannot be a proofing destination: it can't be
/// read, it is an effect, device-link or named-colour profile, its device is neither RGB, CMYK
/// nor grey, or it has no way from the connection space to the device and back.
pub fn describe(path: &Path) -> Option<ProfileInfo> {
    if std::fs::metadata(path).ok()?.len() > LARGEST_PROFILE {
        return None;
    }
    let device = Device::read(&std::fs::read(path).ok()?).ok()?;
    Some(ProfileInfo { path: path.to_path_buf(), name: device.name.unwrap_or_else(|| file_stem(path)), space: device.space })
}

#[cfg(not(target_family = "wasm"))]
pub(crate) struct PrintProfile {
    device: Device,
    to_pcs: Matrix,
    to_srgb: Matrix,
    black: f64,
    intent: Intent,
    pub(crate) icc: Vec<u8>,
}

#[cfg(not(target_family = "wasm"))]
impl PrintProfile {
    pub(crate) fn load(path: &Path, intent: Intent, compensate: bool) -> Result<Self, String> {
        if std::fs::metadata(path).map_err(|error| error.to_string())?.len() > LARGEST_PROFILE {
            return Err("The ICC profile is too large.".into());
        }
        let icc = std::fs::read(path).map_err(|error| error.to_string())?;
        let device = Device::read(&icc)?;
        let black = if compensate {
            match intent {
                Intent::Perceptual => device.perceptual_black(),
                Intent::Relative => device.black(),
            }
        } else {
            0.0
        };
        let to_pcs = srgb_to_pcs();
        let to_srgb = inverse(&to_pcs).unwrap_or(IDENTITY);
        Ok(Self { device, to_pcs, to_srgb, black, intent, icc })
    }

    pub(crate) fn space(&self) -> Space {
        self.device.space
    }

    /// Convert linear sRGB (including extended colours) into printer code values.
    pub(crate) fn samples(&self, rgb: [f32; 3]) -> [u16; 4] {
        let way = match self.intent {
            Intent::Perceptual => self.device.perceptual.as_ref().unwrap_or(&self.device.colorimetric),
            Intent::Relative => &self.device.colorimetric,
        };
        let pcs = lift_black(mul(&self.to_pcs, rgb.map(f64::from)), self.black);
        way.to_device(pcs).map(|v| (unit(v) * 65535.0).round() as u16)
    }

    pub(crate) fn preview(&self, samples: [u16; 4]) -> [u8; 3] {
        let pcs = self.device.back.to_pcs(samples.map(|v| f64::from(v) / 65535.0));
        mul(&self.to_srgb, pcs).map(|v| (srgb_encode(unit(v)) * 255.0).round() as u8)
    }
}

/// Every profile on this Mac that can be proofed to, sorted by name whatever its case, one
/// per name: ColorSync's folders for the system, the machine and the user (display profiles
/// sit in a `Displays` folder inside them), and `/Library/Printers`, where printer drivers
/// keep theirs. This reads every profile it finds, so call it once and keep the answer.
pub fn installed() -> Vec<ProfileInfo> {
    let mut folders = vec![(PathBuf::from("/System/Library/ColorSync/Profiles"), 3), (PathBuf::from("/Library/ColorSync/Profiles"), 3)];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push((PathBuf::from(home).join("Library/ColorSync/Profiles"), 3));
    }
    // Drivers bury theirs: `Canon/BJPrinter/Resources/ICCProfiles/X.canonicc/Contents/Resources`.
    folders.push((PathBuf::from("/Library/Printers"), 8));
    profiles_in(&folders)
}

/// No folder tree is searched past this many entries, however a driver has laid it out.
const MOST_ENTRIES: usize = 20_000;

/// The usable profiles in `folders`, each searched to its own depth; of two with one name the
/// one in the earlier folder stays.
fn profiles_in(folders: &[(PathBuf, usize)]) -> Vec<ProfileInfo> {
    let mut found: Vec<ProfileInfo> = Vec::new();
    for (folder, depth) in folders {
        let (mut files, mut budget) = (Vec::new(), MOST_ENTRIES);
        collect(folder, *depth, &mut budget, &mut files);
        // Nearer the top of the folder first, then by name: of two with one name the nearer stays.
        files.sort_by(|a, b| a.components().count().cmp(&b.components().count()).then_with(|| a.cmp(b)));
        for file in files {
            if let Some(info) = describe(&file)
                && !found.iter().any(|other| other.name == info.name)
            {
                found.push(info);
            }
        }
    }
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    found
}

/// The `.icc` and `.icm` files in a folder and, `depth` levels down, in its folders. Links to
/// folders are not followed.
fn collect(folder: &Path, depth: usize, budget: &mut usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if depth > 0 {
                collect(&path, depth - 1, budget, files);
            }
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm")) {
            files.push(path);
        }
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Table nodes along each of red, green and blue.
const NODES: usize = 33;

/// A proof made for a screen is read with the pipeline's own values: sRGB-encoded, and
/// outside 0..1 for a colour outside sRGB. Its table runs from [`WIDE_LOW`] to 1.25 in the
/// same steps of 1/32, which holds Display P3 and Adobe RGB; anything further out is read at
/// the table's edge. sRGB's own edges (0 and 1) fall on nodes, so a destination that ends
/// where sRGB does is read exactly either side of them.
const WIDE_NODES: usize = 65;
const WIDE_LOW: f64 = -0.75;

/// For each 8-bit level, the table node at or below it and how far it is towards the next.
const AXIS: [(u16, f32); 256] = {
    let mut axis = [(0u16, 0.0f32); 256];
    let mut level = 0;
    while level < 256 {
        let scaled = level * (NODES - 1);
        // The last level is the far end of the last cell, not the start of one past it.
        axis[level] = if level == 255 { (NODES as u16 - 2, 1.0) } else { ((scaled / 255) as u16, (scaled % 255) as f32 / 255.0) };
        level += 1;
    }
    axis
};

/// A photo's colours as a print through one profile would show them.
pub struct Proof {
    /// For each node (red slowest, blue fastest): the proofed colour and the gamut measure,
    /// over 1 when the colour is out of gamut. The colour is sRGB in levels (0 to 255), or
    /// for a proof made for a screen that screen's linear light.
    table: Vec<[f32; 4]>,
    /// The display the proof is shown on, when it was made for one.
    screen: Option<Target>,
    /// Nodes along each side of the table: [`NODES`] over sRGB, or [`WIDE_NODES`] over the
    /// wider range a proof made for a screen takes.
    nodes: usize,
    /// For a proof made for a screen through a destination that is only primaries and tone
    /// curves: the proof worked out for each colour, with no table to read between.
    exact: Option<Exact>,
    paper: [u8; 3],
    name: String,
    space: Space,
    intent: Intent,
    simulate: bool,
}

/// What an RGB destination of primaries and tone curves does to a colour: it holds each
/// channel of its own linear light to 0..1, and that is all.
struct Exact {
    /// Linear sRGB to the destination's linear light.
    to: [[f32; 3]; 3],
    /// The destination's linear light to the screen's.
    on: [[f32; 3]; 3],
}

impl Exact {
    #[inline]
    fn light(&self, v: [f32; 3]) -> [f32; 3] {
        let light = v.map(super::space::decode);
        [0, 1, 2].map(|c| self.to[c][0] * light[0] + self.to[c][1] * light[1] + self.to[c][2] * light[2])
    }
}

impl Proof {
    pub(crate) fn display_target(&self) -> Target {
        self.screen.clone().unwrap_or(Target::SRGB)
    }

    /// A proof through the profile in `icc`. The error is for the user to read.
    pub fn new(icc: &[u8], intent: Intent, simulate: bool) -> Result<Proof, String> {
        Proof::named(icc, intent, simulate, "Untitled profile".to_string())
    }

    /// A proof through a profile file.
    pub fn load(path: &Path, intent: Intent, simulate: bool) -> Result<Proof, String> {
        let file = file_stem(path);
        let icc = std::fs::read(path).map_err(|error| format!("The profile “{file}” could not be opened: {error}."))?;
        Proof::named(&icc, intent, simulate, file)
    }

    /// A proof through a profile file of the pipeline's own values (which hold colours sRGB
    /// can't), shown for `screen`: what comes out is in the display's own space, ready to
    /// paint. Read it with [`Proof::shown`] and [`Proof::outside`].
    pub fn load_for(path: &Path, intent: Intent, simulate: bool, black_point_compensation: bool, screen: &Target) -> Result<Proof, String> {
        let file = file_stem(path);
        let icc = std::fs::read(path).map_err(|error| format!("The profile “{file}” could not be opened: {error}."))?;
        Proof::through(&icc, intent, simulate, black_point_compensation, file, Some(screen))
    }

    /// A proof that goes by `fallback` when the profile does not describe itself.
    fn named(icc: &[u8], intent: Intent, simulate: bool, fallback: String) -> Result<Proof, String> {
        Proof::through(icc, intent, simulate, true, fallback, None)
    }

    /// With a `screen`, from the pipeline's values to that display; without, sRGB to sRGB.
    fn through(icc: &[u8], intent: Intent, simulate: bool, black_point_compensation: bool, fallback: String, screen: Option<&Target>) -> Result<Proof, String> {
        let device = Device::read(icc)?;
        let nodes = if screen.is_some() { WIDE_NODES } else { NODES };
        let exact = screen.and_then(|screen| {
            let to = device.primaries(simulate)?;
            let back = inverse(&to)?;
            let on = match screen.matrix() {
                Some(screen) => product(&screen.map(|row| row.map(|v| v as f64)), &back),
                None => back,
            };
            let narrow = |m: Matrix| m.map(|row| row.map(|v| v as f32));
            Some(Exact { to: narrow(to), on: narrow(on) })
        });
        // (Such a destination has no paper of its own and needs no table.)
        let (table, paper) = if exact.is_some() { (Vec::new(), [255; 3]) } else { device.table(intent, simulate, black_point_compensation, screen) };
        Ok(Proof { table, screen: screen.cloned(), nodes, exact, paper, name: device.name.unwrap_or(fallback), space: device.space, intent, simulate })
    }

    /// Proof `bgra` (four bytes a pixel, `width` pixels a line) in place; alpha is left alone.
    /// With `warn`, pixels the destination cannot reproduce become [`WARNING`] instead.
    pub fn apply(&self, bgra: &mut [u8], width: usize, warn: bool) {
        par_lines(bgra, width.max(1) * 4, |_, lines| {
            for pixel in lines.chunks_exact_mut(4) {
                let found = self.sample([pixel[2], pixel[1], pixel[0]]);
                let [r, g, b] = if warn && outside(found) { WARNING } else { self.levels(found) };
                (pixel[0], pixel[1], pixel[2]) = (b, g, r);
            }
        });
    }

    /// One sRGB colour as the print would show it.
    pub fn pixel(&self, rgb: [u8; 3]) -> [u8; 3] {
        self.levels(self.sample(rgb))
    }

    /// What is painted for a reading of the table.
    #[inline]
    fn levels(&self, sample: [f32; 4]) -> [u8; 3] {
        match &self.screen {
            Some(screen) => screen.code([sample[0], sample[1], sample[2]]).map(|v| (v * 255.0 + 0.5) as u8),
            None => [(sample[0] + 0.5) as u8, (sample[1] + 0.5) as u8, (sample[2] + 0.5) as u8],
        }
    }

    /// Whether the destination cannot reproduce an sRGB colour. Never for a grey destination.
    pub fn out_of_gamut(&self, rgb: [u8; 3]) -> bool {
        outside(self.sample(rgb))
    }

    /// The paper's colour on screen: white, or when simulating, the profile's own paper white
    /// as it would look beside the display's white.
    pub fn paper(&self) -> [u8; 3] {
        self.paper
    }

    /// The profile's description.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn intent(&self) -> Intent {
        self.intent
    }

    pub fn simulate(&self) -> bool {
        self.simulate
    }

    /// The table at one of the pipeline's values (sRGB-encoded, any range): only for a proof
    /// made for a screen ([`Proof::load_for`]).
    #[inline]
    fn sample_value(&self, v: [f32; 3]) -> [f32; 4] {
        let last = (self.nodes - 1) as f32;
        self.sample_at(v.map(|c| {
            // (A NaN falls to the table's low edge.)
            let place = if c > WIDE_LOW as f32 { ((c - WIDE_LOW as f32) * (NODES - 1) as f32).min(last) } else { 0.0 };
            let node = (place as usize).min(self.nodes - 2);
            (node, place - node as f32)
        }))
    }

    /// What the display paints (0 to 1) for one of the pipeline's values, which nothing has
    /// rounded on its way to the table. Only for a proof made for a screen.
    #[inline]
    pub fn shown(&self, v: [f32; 3]) -> [f32; 3] {
        if let (Some(exact), Some(screen)) = (&self.exact, &self.screen) {
            let held = exact.light(v).map(|c| if c > 0.0 { c.min(1.0) } else { 0.0 });
            let m = &exact.on;
            return screen.code([0, 1, 2].map(|c| m[c][0] * held[0] + m[c][1] * held[1] + m[c][2] * held[2]));
        }
        let found = self.sample_value(v);
        match &self.screen {
            Some(screen) => screen.code([found[0], found[1], found[2]]),
            None => [found[0], found[1], found[2]].map(|c| (c / 255.0).clamp(0.0, 1.0)),
        }
    }

    /// Whether the destination cannot reproduce one of the pipeline's values. Only for a proof
    /// made for a screen.
    #[inline]
    pub fn outside(&self, v: [f32; 3]) -> bool {
        if let Some(exact) = &self.exact {
            return exact.light(v).iter().any(|c| *c < -HAIR as f32 || *c > 1.0 + HAIR as f32);
        }
        outside(self.sample_value(v))
    }

    /// The table at an 8-bit colour.
    #[inline]
    fn sample(&self, rgb: [u8; 3]) -> [f32; 4] {
        // (A proof worked out exactly has no table; it is asked through `shown`.)
        if self.table.is_empty() {
            return [0.0; 4];
        }
        self.sample_at(rgb.map(|v| {
            let (node, along) = AXIS[v as usize];
            (node as usize, along)
        }))
    }

    /// The table at a place given, on each axis, by the node below it and how far along to the
    /// next: interpolated within the tetrahedron of its cell that the place lies in. A grey
    /// then only ever mixes greys, so a neutral table gives neutral greys.
    #[inline]
    fn sample_at(&self, at: [(usize, f32); 3]) -> [f32; 4] {
        let (red, green, blue) = (self.nodes * self.nodes, self.nodes, 1);
        let ((r, fr), (g, fg), (b, fb)) = (at[0], at[1], at[2]);
        let base = r * red + g * green + b;
        // The walk from the cell's near corner to its far one takes the longest step first and
        // the shortest last. Chosen without sorting, so that noisy pixels cost no more than flat.
        let (most, middle, least) = (fr.max(fg).max(fb), fr.min(fg).max(fr.max(fg).min(fb)), fr.min(fg).min(fb));
        let first = if fr >= fg { if fr >= fb { red } else { blue } } else if fg >= fb { green } else { blue };
        let last = if fb <= fg { if fb <= fr { blue } else { red } } else if fg <= fr { green } else { red };
        let far = base + red + green + blue;
        let (p0, p1, p2, p3) = (self.table[base], self.table[base + first], self.table[far - last], self.table[far]);
        let (w0, w1, w2, w3) = (1.0 - most, most - middle, middle - least, least);
        std::array::from_fn(|i| p0[i] * w0 + p1[i] * w1 + p2[i] * w2 + p3[i] * w3)
    }
}

/// Whether a table sample is out of gamut.
#[inline]
fn outside(sample: [f32; 4]) -> bool {
    sample[3] > 1.0
}

/// The connection space's white: D50, as ICC profiles write it.
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// A colour that makes the trip to a table-based device and back within this many ΔE is in
/// its gamut (LittleCMS's figure too: such tables are not exact).
const TABLE_TOLERANCE: f64 = 5.0;

/// How far a linear channel of a matrix profile may leave 0 to 1 before the colour counts as
/// out of gamut: room for the rounding of the profile's own numbers and no more.
const HAIR: f64 = 0.001;

/// No destination's black is taken to be lighter than this (the luminance of L* 50); a
/// profile that says so is wrong about it.
const LIGHTEST_BLACK: f64 = 0.184_186_5;

type Matrix = [[f64; 3]; 3];

/// Linear sRGB to XYZ under D50 (Bradford-adapted), its rows scaled so that sRGB white is
/// exactly the connection space's white.
fn srgb_to_pcs() -> Matrix {
    let mut m = [[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]];
    for (row, white) in m.iter_mut().zip(D50) {
        let sum: f64 = row.iter().sum();
        row.iter_mut().for_each(|v| *v *= white / sum);
    }
    m
}

fn mul(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

pub(super) fn inverse(m: &Matrix) -> Option<Matrix> {
    let cofactor = |r: usize, c: usize| m[(r + 1) % 3][(c + 1) % 3] * m[(r + 2) % 3][(c + 2) % 3] - m[(r + 1) % 3][(c + 2) % 3] * m[(r + 2) % 3][(c + 1) % 3];
    let det = (0..3).map(|c| m[0][c] * cofactor(0, c)).sum::<f64>();
    (det.abs() > 1e-12).then(|| [0, 1, 2].map(|r| [0, 1, 2].map(|c| cofactor(c, r) / det)))
}

/// A value held to 0..1, a NaN becoming 0 (which `clamp` would pass on).
fn unit(v: f64) -> f64 {
    if v > 0.0 { v.min(1.0) } else { 0.0 }
}

fn srgb_decode(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn srgb_encode(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// XYZ (D50) to CIE L*a*b*.
fn lab(xyz: [f64; 3]) -> [f64; 3] {
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let [x, y, z] = [0, 1, 2].map(|i| f(xyz[i] / D50[i]));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// CIE L*a*b* to XYZ (D50).
fn xyz(lab: [f64; 3]) -> [f64; 3] {
    let f = |t: f64| if t > 6.0 / 29.0 { t * t * t } else { (116.0 * t - 16.0) * 27.0 / 24389.0 };
    let y = (lab[0] + 16.0) / 116.0;
    [f(y + lab[1] / 500.0) * D50[0], f(y) * D50[1], f(y - lab[2] / 200.0) * D50[2]]
}

/// The plain distance between two L*a*b* colours (ΔE 1976).
fn delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// A colour relative to the paper, as it is beside a perfect white: scaled, channel by
/// channel, by the paper's white over the connection space's.
fn on_paper(xyz: [f64; 3], paper: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| xyz[i] * paper[i] / D50[i])
}

/// Black point compensation: the straight line in XYZ that keeps white and takes black to a
/// neutral black of luminance `black`.
fn lift_black(xyz: [f64; 3], black: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| xyz[i] * (1.0 - black) + black * D50[i])
}

/// A black's luminance kept within reason: never a NaN, never lighter than [`LIGHTEST_BLACK`].
fn sound_black(black: f64) -> f64 {
    if black.is_finite() { black.clamp(0.0, LIGHTEST_BLACK) } else { 0.0 }
}

/// A colour placed between two others, channel by channel: `dark` goes to nothing and `light`
/// to the connection space's white.
fn between(xyz: [f64; 3], dark: [f64; 3], light: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| (xyz[i] - dark[i]) / (light[i] - dark[i]) * D50[i])
}

/// The black every version 4 perceptual table is made for (the reference medium's, L* 3.14).
const REFERENCE_BLACK: f64 = 0.00336;

/// The gamut measure from the errors of the two round trips, over 1 when out: how much
/// further the first trip moved the colour than the second moved what came back. The second
/// trip starts from a colour the device has just made, so its error is the table's own
/// looseness at that place, and what the first trip adds to it is the clipping.
fn round_trip_measure(first: f64, second: f64) -> f64 {
    (first - second) / TABLE_TOLERANCE
}

/// A curve from 0..1 to 0..1.
#[derive(Clone, Debug)]
enum Curve {
    Same,
    Gamma(f64),
    /// Evenly spaced samples, joined by straight lines.
    Table(Vec<f32>),
    /// ICC's parametric curve: (a·x + b)^g + e from d up, c·x + f below it.
    Parametric { g: f64, a: f64, b: f64, c: f64, d: f64, e: f64, f: f64 },
}

impl Curve {
    fn read(curve: &ToneReprCurve) -> Curve {
        match curve {
            ToneReprCurve::Lut(values) => match values.len() {
                0 => Curve::Same,
                // A lone value is a gamma, in 8.8 fixed point.
                1 => Curve::Gamma(values[0] as f64 / 256.0),
                _ => Curve::Table(values.iter().map(|&v| v as f32 / 65535.0).collect()),
            },
            ToneReprCurve::Parametric(p) => {
                let p: Vec<f64> = p.iter().map(|&v| v as f64).collect();
                match p[..] {
                    [g] => Curve::Gamma(g),
                    [g, a, b] => Curve::Parametric { g, a, b, c: 0.0, d: -b / a, e: 0.0, f: 0.0 },
                    [g, a, b, c] => Curve::Parametric { g, a, b, c: 0.0, d: -b / a, e: c, f: c },
                    [g, a, b, c, d] => Curve::Parametric { g, a, b, c, d, e: 0.0, f: 0.0 },
                    [g, a, b, c, d, e, f] => Curve::Parametric { g, a, b, c, d, e, f },
                    _ => Curve::Same,
                }
            }
        }
    }

    /// The curves of an old-style table: `count` tables of `entries` samples each, end to end.
    fn tables(store: &LutStore, count: usize, entries: usize) -> Option<Vec<Curve>> {
        let values = floats(store);
        (entries >= 2 && values.len() == count * entries).then(|| values.chunks_exact(entries).map(|c| Curve::Table(c.to_vec())).collect())
    }

    fn at(&self, x: f64) -> f64 {
        let x = unit(x);
        let y = match self {
            Curve::Same => x,
            Curve::Gamma(g) => x.powf(*g),
            Curve::Table(values) => {
                let place = x * (values.len() - 1) as f64;
                let i = (place as usize).min(values.len() - 2);
                let (from, to) = (values[i] as f64, values[i + 1] as f64);
                from + (to - from) * (place - i as f64)
            }
            &Curve::Parametric { g, a, b, c, d, e, f } => {
                if x >= d { (a * x + b).max(0.0).powf(g) + e } else { c * x + f }
            }
        };
        unit(y)
    }

    /// The input that gives `y`, for a curve that only rises or only falls.
    fn find(&self, y: f64) -> f64 {
        let y = unit(y);
        match self {
            Curve::Same => y,
            Curve::Gamma(g) if *g > 0.0 => y.powf(1.0 / g),
            &Curve::Parametric { g, a, b, c, d, e, f } if g > 0.0 && a > 0.0 => {
                // Where the two pieces meet, by the upper one.
                let knee = (a * d + b).max(0.0).powf(g) + e;
                let x = if y >= knee { ((y - e).max(0.0).powf(1.0 / g) - b) / a } else if c > 0.0 { (y - f) / c } else { d };
                unit(x)
            }
            Curve::Table(values) => {
                // The first sample at or past `y`, and the place on the line up to it.
                let last = values.len() - 1;
                let rising = values[last] >= values[0];
                let to = values.partition_point(|&v| if rising { (v as f64) < y } else { v as f64 > y }).clamp(1, last);
                let (before, after) = (values[to - 1] as f64, values[to] as f64);
                let along = if after == before { 0.0 } else { unit((y - before) / (after - before)) };
                (to as f64 - 1.0 + along) / last as f64
            }
            _ => {
                let rising = self.at(1.0) >= self.at(0.0);
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..32 {
                    let middle = (low + high) / 2.0;
                    if (self.at(middle) < y) == rising { low = middle } else { high = middle }
                }
                (low + high) / 2.0
            }
        }
    }
}

fn floats(store: &LutStore) -> Vec<f32> {
    match store {
        LutStore::Store8(values) => values.iter().map(|&v| v as f32 / 255.0).collect(),
        LutStore::Store16(values) => values.iter().map(|&v| v as f32 / 65535.0).collect(),
    }
}

/// A table of colours over a grid of up to four inputs, the first input the slowest.
#[derive(Clone, Debug)]
struct Grid {
    /// Grid points along each input.
    sizes: Vec<usize>,
    outputs: usize,
    values: Vec<f32>,
}

impl Grid {
    fn new(sizes: Vec<usize>, outputs: usize, values: Vec<f32>) -> Option<Grid> {
        let nodes = sizes.iter().try_fold(1usize, |all, &size| all.checked_mul(size))?;
        let sound = (1..=4).contains(&sizes.len()) && (1..=4).contains(&outputs) && nodes > 0 && values.len() >= nodes.checked_mul(outputs)?;
        sound.then_some(Grid { sizes, outputs, values })
    }

    /// The table at `input`. Three inputs are interpolated within the tetrahedron of the cell
    /// they lie in, and a fourth along a straight line between two of those (as LittleCMS
    /// does), so a neutral axis in the table stays neutral between its nodes.
    fn at(&self, input: &[f64]) -> [f64; 4] {
        let n = self.sizes.len();
        let mut steps = [(0.0, 0usize); 4];
        let (mut base, mut stride) = (0, self.outputs);
        for i in (0..n).rev() {
            let last = self.sizes[i] - 1;
            let place = unit(input[i]) * last as f64;
            let cell = (place as usize).min(last.saturating_sub(1));
            base += cell * stride;
            // A grid one point wide has nowhere to step to.
            steps[i] = if last == 0 { (0.0, 0) } else { (place - cell as f64, stride) };
            stride *= self.sizes[i];
        }
        if n == 4 {
            let (t, step) = steps[0];
            let near = self.within(base, &mut steps[1..]);
            if t <= 0.0 {
                return near;
            }
            let far = self.within(base + step, &mut steps[1..]);
            return std::array::from_fn(|i| near[i] + (far[i] - near[i]) * t);
        }
        self.within(base, &mut steps[..n])
    }

    /// Interpolation within one simplex of a cell: from the corner at `base`, a step along
    /// each input in turn, the one the colour is furthest along first.
    fn within(&self, base: usize, steps: &mut [(f64, usize)]) -> [f64; 4] {
        steps.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out = [0.0; 4];
        let mut at = base;
        for (o, value) in out.iter_mut().enumerate().take(self.outputs) {
            *value = self.values[at + o] as f64;
        }
        for &(t, step) in steps.iter() {
            if t <= 0.0 {
                break;
            }
            for (o, value) in out.iter_mut().enumerate().take(self.outputs) {
                *value += t * (self.values[at + step + o] as f64 - self.values[at + o] as f64);
            }
            at += step;
        }
        out
    }
}

/// One step of a profile's table.
#[derive(Clone, Debug)]
enum Step {
    Curves(Vec<Curve>),
    /// A matrix and an offset, on the first three values.
    Matrix(Matrix, [f64; 3]),
    Grid(Grid),
}

/// How a table writes the connection space's colours as numbers from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Coding {
    /// XYZ, with 1.0 written as half the range.
    Xyz,
    /// L* over 100, a* and b* from −128 to 127.
    Lab,
    /// The same, in the 16-bit tables of version 2 profiles, which stop at 0xFF00.
    OldLab,
}

const XYZ_SCALE: f64 = 32768.0 / 65535.0;
const OLD_LAB_SCALE: f64 = 65280.0 / 65535.0;

impl Coding {
    fn of(pcs: DataColorSpace, old: bool) -> Option<Coding> {
        match pcs {
            DataColorSpace::Xyz => Some(Coding::Xyz),
            DataColorSpace::Lab => Some(if old { Coding::OldLab } else { Coding::Lab }),
            _ => None,
        }
    }

    fn write(self, colour: [f64; 3]) -> [f64; 3] {
        if self == Coding::Xyz {
            return colour.map(|v| v * XYZ_SCALE);
        }
        let scale = if self == Coding::OldLab { OLD_LAB_SCALE } else { 1.0 };
        let [l, a, b] = lab(colour);
        [l / 100.0 * scale, (a + 128.0) / 255.0 * scale, (b + 128.0) / 255.0 * scale]
    }

    fn read(self, coded: [f64; 3]) -> [f64; 3] {
        if self == Coding::Xyz {
            return coded.map(|v| v / XYZ_SCALE);
        }
        let scale = if self == Coding::OldLab { OLD_LAB_SCALE } else { 1.0 };
        xyz([coded[0] / scale * 100.0, coded[1] / scale * 255.0 - 128.0, coded[2] / scale * 255.0 - 128.0])
    }
}

/// One of a profile's tables: its steps in order, and how its connection-space end is coded.
#[derive(Clone, Debug)]
struct Chain {
    steps: Vec<Step>,
    coding: Coding,
}

impl Chain {
    /// The profile's table as steps, or `None` when it is not a table between `device`
    /// channels and the connection space (`to_pcs` says which way) or is malformed.
    fn read(lut: &LutWarehouse, to_pcs: bool, pcs: DataColorSpace, device: usize) -> Option<Chain> {
        let (inputs, outputs) = if to_pcs { (device, 3) } else { (3, device) };
        let mut steps = Vec::new();
        match lut {
            LutWarehouse::Lut(table) => {
                if (table.num_input_channels as usize, table.num_output_channels as usize) != (inputs, outputs) {
                    return None;
                }
                let coding = Coding::of(pcs, table.lut_type == LutType::Lut16)?;
                // The matrix is only for a table whose input is XYZ.
                if !to_pcs && coding == Coding::Xyz && table.matrix.v != IDENTITY {
                    steps.push(Step::Matrix(table.matrix.v, [0.0; 3]));
                }
                steps.push(Step::Curves(Curve::tables(&table.input_table, inputs, table.num_input_table_entries as usize)?));
                steps.push(Step::Grid(Grid::new(vec![table.num_clut_grid_points as usize; inputs], outputs, floats(&table.clut_table))?));
                steps.push(Step::Curves(Curve::tables(&table.output_table, outputs, table.num_output_table_entries as usize)?));
                Some(Chain { steps, coding })
            }
            LutWarehouse::Multidimensional(table) => {
                if (table.num_input_channels as usize, table.num_output_channels as usize) != (inputs, outputs) {
                    return None;
                }
                let curves = |curves: &[ToneReprCurve], count: usize| match curves.len() {
                    0 => Some(None),
                    n if n == count => Some(Some(Step::Curves(curves.iter().map(Curve::read).collect()))),
                    _ => None,
                };
                // "A" curves are on the device's side, "M" and "B" on the connection space's.
                let (a, m, b) = (curves(&table.a_curves, device)?, curves(&table.m_curves, 3)?, curves(&table.b_curves, 3)?);
                let matrix = (table.matrix.v != IDENTITY || table.bias.v != [0.0; 3]).then_some(Step::Matrix(table.matrix.v, table.bias.v));
                let grid = match &table.clut {
                    Some(clut) => Some(Step::Grid(Grid::new(table.grid_points[..inputs].iter().map(|&n| n as usize).collect(), outputs, floats(clut))?)),
                    // Without a grid the table is only curves and a matrix, three in and three out.
                    None if device == 3 => None,
                    None => return None,
                };
                let a = if grid.is_some() { a } else { None };
                let mut order = [a, grid, m, matrix, b];
                if !to_pcs {
                    order.reverse();
                }
                steps.extend(order.into_iter().flatten());
                Some(Chain { steps, coding: Coding::of(pcs, false)? })
            }
        }
    }

    fn run(&self, mut values: [f64; 4]) -> [f64; 4] {
        for step in &self.steps {
            match step {
                Step::Curves(curves) => values.iter_mut().zip(curves).for_each(|(v, curve)| *v = curve.at(*v)),
                Step::Matrix(m, offset) => {
                    let moved = mul(m, [values[0], values[1], values[2]]);
                    values.iter_mut().zip(moved).zip(offset).for_each(|((v, moved), offset)| *v = moved + offset);
                }
                Step::Grid(grid) => values = grid.at(&values),
            }
        }
        values
    }

    /// Device values for a colour.
    fn to_device(&self, colour: [f64; 3]) -> [f64; 4] {
        let [a, b, c] = self.coding.write(colour);
        self.run([a, b, c, 0.0])
    }

    /// The colour of device values.
    fn to_pcs(&self, device: [f64; 4]) -> [f64; 3] {
        let [a, b, c, _] = self.run(device);
        self.coding.read([a, b, c])
    }
}

const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// One way of turning the connection space's colours into device values and back.
#[derive(Clone, Debug)]
enum Way {
    Table(Chain),
    /// An RGB device that is three tone curves and a matrix of its primaries.
    Primaries { to_xyz: Matrix, from_xyz: Matrix, curves: Box<[Curve; 3]> },
    /// A grey device that is one tone curve, on L* when the connection space is Lab.
    Tone { curve: Curve, lab: bool },
}

impl Way {
    fn to_device(&self, colour: [f64; 3]) -> [f64; 4] {
        match self {
            Way::Table(chain) => chain.to_device(colour),
            Way::Primaries { from_xyz, curves, .. } => {
                let linear = mul(from_xyz, colour);
                [curves[0].find(linear[0]), curves[1].find(linear[1]), curves[2].find(linear[2]), 0.0]
            }
            Way::Tone { curve, lab: in_lab } => [curve.find(if *in_lab { lab(colour)[0] / 100.0 } else { colour[1] }), 0.0, 0.0, 0.0],
        }
    }

    fn to_pcs(&self, device: [f64; 4]) -> [f64; 3] {
        match self {
            Way::Table(chain) => chain.to_pcs(device),
            Way::Primaries { to_xyz, curves, .. } => mul(to_xyz, [curves[0].at(device[0]), curves[1].at(device[1]), curves[2].at(device[2])]),
            Way::Tone { curve, lab: in_lab } => {
                let light = curve.at(device[0]);
                if *in_lab { xyz([light * 100.0, 0.0, 0.0]) } else { D50.map(|white| white * light) }
            }
        }
    }
}

/// A destination: a profile, read and ready to be asked about colours.
struct Device {
    space: Space,
    name: Option<String>,
    /// To the device with colours it holds kept as they are.
    colorimetric: Way,
    /// To the device with the whole range compressed, when the profile has that separately.
    perceptual: Option<Way>,
    /// From the device: the colour of the print, relative to its paper.
    back: Way,
    /// The paper's white.
    paper: [f64; 3],
    /// Whether the profile is of version 4, whose perceptual tables share one black.
    modern: bool,
}

impl Device {
    fn read(icc: &[u8]) -> Result<Device, String> {
        if icc.len() < 132 || &icc[36..40] != b"acsp" {
            return Err("That file is not an ICC colour profile.".to_string());
        }
        // The reader checks its input, but a profile is a file from anywhere: a panic in it
        // must not take the app down.
        let profile = std::panic::catch_unwind(|| ColorProfile::new_from_slice(icc))
            .ok()
            .and_then(Result::ok)
            .ok_or("The profile is damaged and could not be read.")?;
        let kind = match profile.profile_class {
            ProfileClass::Abstract => Some("an effect profile"),
            ProfileClass::DeviceLink => Some("a device-link profile"),
            ProfileClass::Named => Some("a named-colour profile"),
            _ => None,
        };
        if let Some(kind) = kind {
            return Err(format!("This is {kind}, not the profile of a printer or a display, so there is nothing to proof."));
        }
        let (space, channels) = match profile.color_space {
            DataColorSpace::Rgb => (Space::Rgb, 3),
            DataColorSpace::Cmyk => (Space::Cmyk, 4),
            DataColorSpace::Gray => (Space::Gray, 1),
            _ => return Err("This profile is for a kind of device that can't be proofed yet: only RGB, CMYK and grey profiles can.".to_string()),
        };
        let table = |lut: &Option<LutWarehouse>, to_pcs: bool| lut.as_ref().and_then(|lut| Chain::read(lut, to_pcs, profile.pcs, channels)).map(Way::Table);
        // Without tables the profile is its tone curves, and for RGB its primaries.
        let plain = match space {
            Space::Rgb if profile.pcs == DataColorSpace::Xyz => {
                let to_xyz = profile.colorant_matrix().v;
                match (inverse(&to_xyz), &profile.red_trc, &profile.green_trc, &profile.blue_trc) {
                    (Some(from_xyz), Some(r), Some(g), Some(b)) => Some(Way::Primaries { to_xyz, from_xyz, curves: Box::new([Curve::read(r), Curve::read(g), Curve::read(b)]) }),
                    _ => None,
                }
            }
            Space::Gray => profile.gray_trc.as_ref().map(|curve| Way::Tone { curve: Curve::read(curve), lab: profile.pcs == DataColorSpace::Lab }),
            _ => None,
        };
        // A profile with one table to the device uses it for every intent.
        let (perceptual, colorimetric) = (table(&profile.lut_b_to_a_perceptual, false), table(&profile.lut_b_to_a_colorimetric, false));
        let (colorimetric, perceptual) = match (colorimetric, perceptual) {
            (Some(colorimetric), perceptual) => (colorimetric, perceptual),
            (None, Some(perceptual)) => (perceptual, None),
            (None, None) => (
                plain.clone().ok_or("This profile only says how to read colours from its device, not how to send colours to it, so it can't be proofed.")?,
                None,
            ),
        };
        let back = table(&profile.lut_a_to_b_colorimetric, true)
            .or_else(|| table(&profile.lut_a_to_b_perceptual, true))
            .or(plain)
            .ok_or("This profile does not say what its device's colours look like, so its print can't be shown.")?;
        // A display's white is the connection space's own, whatever an old profile says: the
        // eye adapts to it. Paper is seen beside other things, and keeps its colour.
        let paper = profile
            .media_white_point
            .map(|white| [white.x, white.y, white.z])
            .filter(|white| profile.profile_class != ProfileClass::DisplayDevice && white.iter().all(|v| v.is_finite() && *v > 0.05 && *v < 1.5))
            .unwrap_or(D50);
        let name = profile.description.as_ref().map(title).filter(|name| !name.is_empty());
        Ok(Device { space, name, colorimetric, perceptual, back, paper, modern: profile.version() >= ProfileVersion::V4_0 })
    }

    /// What the print through `way` shows for a colour, after black point compensation to
    /// `black`.
    fn print(&self, way: &Way, black: f64, colour: [f64; 3]) -> [f64; 3] {
        self.back.to_pcs(way.to_device(lift_black(colour, black)))
    }

    /// The luminance of the darkest neutral the colorimetric table makes: what black comes
    /// back as from a trip to the device.
    fn black(&self) -> f64 {
        sound_black(self.print(&self.colorimetric, 0.0, [0.0; 3])[1])
    }

    /// The luminance below which the perceptual table no longer tells shadows apart, found
    /// as Adobe's black point compensation finds it: a ramp of greys goes to the device and
    /// back, and a parabola fitted to the foot of what returns says where it leaves the floor.
    /// A table that scales black itself has no floor, and the answer is zero.
    fn perceptual_black(&self) -> f64 {
        let way = self.perceptual.as_ref().unwrap_or(&self.colorimetric);
        if !matches!(way, Way::Table(_)) {
            return self.black();
        }
        if self.modern {
            return REFERENCE_BLACK;
        }
        const STEPS: usize = 256;
        let light = |step: usize| step as f64 * 100.0 / (STEPS - 1) as f64;
        let mut back: Vec<f64> = (0..STEPS).map(|step| lab(self.print(way, 0.0, xyz([light(step), 0.0, 0.0])))[0]).collect();
        for step in (1..STEPS - 1).rev() {
            back[step] = back[step].min(back[step + 1]);
        }
        let (floor, top) = (back[0], back[STEPS - 1]);
        if floor.is_nan() || floor >= top {
            return 0.0;
        }
        // Least squares for y = c + b·x + a·x² over the foot: 3% to 25% of the way up.
        let (mut powers, mut products, mut count) = ([0.0; 5], [0.0; 3], 0);
        for (step, &returned) in back.iter().enumerate() {
            let (x, y) = (light(step), (returned - floor) / (top - floor));
            if (0.03..0.25).contains(&y) {
                count += 1;
                powers.iter_mut().enumerate().for_each(|(power, sum)| *sum += x.powi(power as i32));
                products.iter_mut().enumerate().for_each(|(power, sum)| *sum += y * x.powi(power as i32));
            }
        }
        let fit = inverse(&[[powers[0], powers[1], powers[2]], [powers[1], powers[2], powers[3]], [powers[2], powers[3], powers[4]]]);
        let Some([c, b, a]) = fit.filter(|_| count >= 3).map(|fit| mul(&fit, products)) else { return 0.0 };
        let root = b * b - 4.0 * a * c;
        if a.abs() < 1e-10 || root <= 0.0 {
            return 0.0;
        }
        let corner = (-b + root.sqrt()) / (2.0 * a);
        if corner > 0.0 { sound_black(xyz([corner, 0.0, 0.0])[1]) } else { 0.0 }
    }

    /// For an RGB destination that is only primaries and tone curves, with nothing of its
    /// own to add (no tables, no black above zero, no paper colour to simulate): the matrix
    /// from linear sRGB to its linear light, white to white. Printing to it is holding each
    /// channel of that light to 0..1, whatever the intent.
    fn primaries(&self, simulate: bool) -> Option<Matrix> {
        let (Way::Primaries { from_xyz, .. }, Way::Primaries { .. }, None, Space::Rgb) = (&self.colorimetric, &self.back, &self.perceptual, self.space) else {
            return None;
        };
        if self.black() != 0.0 || (simulate && self.paper != D50) {
            return None;
        }
        let to = whitened(product(from_xyz, &srgb_to_pcs()));
        to.iter().flatten().all(|v| v.is_finite()).then_some(to)
    }

    /// The proof table for an intent, and the paper's colour on screen.
    fn table(&self, intent: Intent, simulate: bool, black_point_compensation: bool, screen: Option<&Target>) -> (Vec<[f32; 4]>, [u8; 3]) {
        // The pixels proofed are sRGB's; with a screen, over the wider range the pipeline's
        // values have (the curve mirrored below zero).
        let to_pcs = srgb_to_pcs();
        let from_pcs = inverse(&srgb_to_pcs()).unwrap_or(IDENTITY);
        let (nodes, low) = if screen.is_some() { (WIDE_NODES, WIDE_LOW) } else { (NODES, 0.0) };
        let light_at = |i: usize| {
            let v = low + i as f64 / (NODES - 1) as f64;
            if v < 0.0 { -srgb_decode(-v) } else { srgb_decode(v) }
        };
        let shown = |colour: [f64; 3]| {
            let light = mul(&from_pcs, colour);
            match screen {
                // For a screen, its linear light and not held to its range: the table
                // reaches past the display's gamut, and a table of code values turns a sharp
                // corner there that can't be read between its nodes. The tone curve and the
                // range come after the reading ([`Proof::levels`]).
                Some(screen) => screen.light(light.map(|v| if v.is_finite() { v as f32 } else { 0.0 })).map(|v| v as f64),
                None => light.map(|v| srgb_encode(unit(v)) * 255.0),
            }
        };
        let black = self.black();
        let (way, way_black) = match intent {
            Intent::Relative => (&self.colorimetric, black),
            Intent::Perceptual => (self.perceptual.as_ref().unwrap_or(&self.colorimetric), self.perceptual_black()),
        };
        // The colorimetric trip is made anyway, for the gamut measure.
        let way_black = if black_point_compensation { way_black } else { 0.0 };
        let reuse = way_black == black && (intent == Intent::Relative || self.perceptual.is_none());
        // What the print makes of white and of black: the ends the display's range is fitted to.
        let (mut light, mut dark) = (self.print(way, way_black, D50), self.print(way, way_black, [0.0; 3]));
        if !(0..3).all(|i| light[i] - dark[i] > 0.05) {
            (light, dark) = (D50, [0.0; 3]);
        }
        let mut table = Vec::with_capacity(nodes * nodes * nodes);
        for node in 0..nodes * nodes * nodes {
            let rgb = [node / (nodes * nodes), node / nodes % nodes, node % nodes].map(light_at);
            let colour = mul(&to_pcs, rgb);
            let lifted = lift_black(colour, black);
            let exact = self.back.to_pcs(self.colorimetric.to_device(lifted));
            let measure = match (&self.colorimetric, self.space) {
                (_, Space::Gray) => 0.0,
                (Way::Primaries { from_xyz, .. }, _) => mul(from_xyz, colour).into_iter().map(|v| (-v).max(v - 1.0)).fold(f64::MIN, f64::max) / HAIR,
                _ => {
                    let again = self.back.to_pcs(self.colorimetric.to_device(exact));
                    round_trip_measure(delta_e(lab(lifted), lab(exact)), delta_e(lab(exact), lab(again)))
                }
            };
            let printed = if reuse { exact } else { self.print(way, way_black, colour) };
            let seen = if simulate { on_paper(printed, self.paper) } else { between(printed, dark, light) };
            let [r, g, b] = shown(seen).map(|v| v as f32);
            let measure = if measure.is_finite() { measure.clamp(-1e3, 1e3) as f32 } else { 0.0 };
            table.push([r, g, b, measure]);
        }
        let paper = match (simulate, screen) {
            (false, _) => [255; 3],
            (true, Some(screen)) => screen.code(shown(self.paper).map(|v| v as f32)).map(|v| (v * 255.0 + 0.5) as u8),
            (true, None) => shown(self.paper).map(|v| (v + 0.5) as u8),
        };
        (table, paper)
    }
}

/// Linear sRGB to linear light with Rec. 2020's primaries: a wide space for tests to
/// develop into. White stays white.
#[cfg(test)]
pub(super) fn proofing_matrix() -> Matrix {
    whitened(product(&inverse(&proofing_to_pcs()).unwrap_or(IDENTITY), &srgb_to_pcs()))
}

/// That space's linear light to XYZ under D50, white on the connection space's white.
#[cfg(test)]
fn proofing_to_pcs() -> Matrix {
    let mut m = ColorProfile::new_bt2020().colorant_matrix().v;
    for (row, white) in m.iter_mut().zip(D50) {
        let sum: f64 = row.iter().sum();
        row.iter_mut().for_each(|v| *v *= white / sum);
    }
    m
}

fn product(a: &Matrix, b: &Matrix) -> Matrix {
    [0, 1, 2].map(|r| [0, 1, 2].map(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

/// `m` with each row scaled to add up to 1, so that white goes to white exactly.
fn whitened(mut m: Matrix) -> Matrix {
    for row in &mut m {
        let sum: f64 = row.iter().sum();
        if sum.abs() > 1e-9 {
            row.iter_mut().for_each(|v| *v /= sum);
        }
    }
    m
}

/// A profile that is a matrix of primaries and three tone curves, as a display's and a
/// working space's are: its name, the matrix from linear sRGB to its own linear light, and
/// for each channel its code value at `steps + 1` evenly spaced square roots of linear light
/// (the square root keeps the table fine where a tone curve is steep, near black). `None`
/// for a profile built on tables, or for anything that isn't an RGB profile.
pub(super) fn matrix_profile(icc: &[u8], steps: usize) -> Option<(String, Matrix, [Vec<f32>; 3])> {
    if icc.len() < 132 || &icc[36..40] != b"acsp" {
        return None;
    }
    let profile = std::panic::catch_unwind(|| ColorProfile::new_from_slice(icc)).ok().and_then(Result::ok)?;
    if profile.color_space != DataColorSpace::Rgb || profile.pcs != DataColorSpace::Xyz {
        return None;
    }
    let from_xyz = inverse(&profile.colorant_matrix().v)?;
    let curves = [profile.red_trc.as_ref()?, profile.green_trc.as_ref()?, profile.blue_trc.as_ref()?].map(Curve::read);
    let matrix = whitened(product(&from_xyz, &srgb_to_pcs()));
    if matrix.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let table = |curve: &Curve| -> Vec<f32> {
        (0..=steps)
            .map(|i| {
                let root = i as f64 / steps as f64;
                curve.find(root * root) as f32
            })
            .collect()
    };
    let name = profile.description.as_ref().map(title).unwrap_or_default();
    Some((name, matrix, [table(&curves[0]), table(&curves[1]), table(&curves[2])]))
}

/// A profile's description as one line of text.
fn title(text: &ProfileText) -> String {
    let text = match text {
        ProfileText::PlainString(text) => text.clone(),
        ProfileText::Localizable(all) => all.iter().find(|one| one.language == "en").or(all.first()).map(|one| one.value.clone()).unwrap_or_default(),
        ProfileText::Description(text) => [&text.ascii_string, &text.unicode_string, &text.mac_string]
            .into_iter()
            .map(|one| one.trim_matches(|c: char| c == '\0' || c.is_whitespace()))
            .find(|one| !one.is_empty())
            .unwrap_or_default()
            .to_string(),
    };
    text.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string()
}

#[cfg(test)]
mod tests {
    use moxcms::{LutDataType, LutMultidimensionalType, Matrix3d, Vector3d};

    use super::*;

    const FOLDER: &str = "/System/Library/ColorSync/Profiles";
    /// The printer profile every Mac has. Its black is L* 3.8 and its paper's white L* 88.7.
    const PRINTER: &str = "Generic CMYK Profile.icc";

    const BLUE: [u8; 3] = [0, 0, 255];
    const GREEN: [u8; 3] = [0, 255, 0];
    const SKIN: [u8; 3] = [205, 150, 125];
    const MUTED_GREEN: [u8; 3] = [90, 120, 80];
    const MUTED_BLUE: [u8; 3] = [70, 90, 130];

    /// A profile that ships with macOS, or `None` on a Mac that somehow lacks it.
    fn system(file: &str) -> Option<Vec<u8>> {
        std::fs::read(Path::new(FOLDER).join(file)).ok()
    }

    fn proof(file: &str, intent: Intent, simulate: bool) -> Option<Proof> {
        Some(Proof::new(&system(file)?, intent, simulate).expect("a system profile can be proofed"))
    }

    /// Every seventeenth level of each channel: 4096 colours over the whole cube.
    fn sweep() -> impl Iterator<Item = [u8; 3]> {
        (0..4096usize).map(|i| [i / 256, i / 16 % 16, i % 16].map(|v| (v * 17) as u8))
    }

    /// The grey ramp, every sixteenth level from 16 to 240.
    fn greys() -> impl Iterator<Item = [u8; 3]> {
        (16..=240).step_by(16).map(|v| [v as u8; 3])
    }

    /// The largest difference between two colours' channels, in levels.
    fn apart(a: [u8; 3], b: [u8; 3]) -> i32 {
        (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).max().unwrap_or(0)
    }

    /// How far a colour's channels are from each other.
    fn spread(colour: [u8; 3]) -> i32 {
        colour.into_iter().max().unwrap_or(0) as i32 - colour.into_iter().min().unwrap_or(0) as i32
    }

    #[test]
    fn proof_black_point_compensation_recovers_shadow_steps() {
        let tone = Way::Tone { curve: Curve::Table(vec![0.025, 1.0]), lab: false };
        let printer = Device { space: Space::Gray, name: None, colorimetric: tone.clone(),
            perceptual: None, back: tone, paper: D50, modern: false };
        let (compensated, _) = printer.table(Intent::Relative, false, true, None);
        let (raw, _) = printer.table(Intent::Relative, false, false, None);
        let gray = |step| (NODES * NODES + NODES + 1) * step;
        let dark = gray(NODES / 8);
        assert!(compensated[dark][0] > raw[dark][0] + 5.0);
        assert_eq!(raw[dark][0], 0.0);
        assert!((compensated[gray(NODES - 1)][0] - raw[gray(NODES - 1)][0]).abs() < 0.01);
    }

    #[test]
    fn a_saturated_blue_is_outside_a_printers_gamut() {
        for intent in [Intent::Perceptual, Intent::Relative] {
            let Some(proof) = proof(PRINTER, intent, false) else { return };
            assert!(proof.out_of_gamut(BLUE), "{intent:?}");
            assert!(proof.out_of_gamut(GREEN), "{intent:?}");
        }
    }

    #[test]
    fn greys_skin_and_muted_colours_are_inside_a_printers_gamut() {
        let Some(proof) = proof(PRINTER, Intent::Relative, false) else { return };
        for colour in greys().chain([[0; 3], [255; 3], SKIN, MUTED_GREEN, MUTED_BLUE]) {
            assert!(!proof.out_of_gamut(colour), "{colour:?}");
        }
    }

    #[test]
    fn about_three_fifths_of_srgb_is_outside_the_generic_printers_gamut() {
        let Some(proof) = proof(PRINTER, Intent::Relative, false) else { return };
        // Measured: 2471 of the 4096.
        let out = sweep().filter(|&colour| proof.out_of_gamut(colour)).count();
        assert!((2300..2650).contains(&out), "{out}");
    }

    #[test]
    fn the_warning_paints_exactly_the_colours_that_are_out_of_gamut() {
        let Some(proof) = proof(PRINTER, Intent::Perceptual, false) else { return };
        let colours: Vec<[u8; 3]> = sweep().collect();
        let image: Vec<u8> = colours.iter().enumerate().flat_map(|(i, c)| [c[2], c[1], c[0], (i % 251) as u8]).collect();
        let (mut warned, mut plain) = (image.clone(), image.clone());
        proof.apply(&mut warned, 64, true);
        proof.apply(&mut plain, 64, false);
        let mut painted = 0;
        for (i, &colour) in colours.iter().enumerate() {
            let read = |image: &[u8]| [image[i * 4 + 2], image[i * 4 + 1], image[i * 4]];
            let out = proof.out_of_gamut(colour);
            assert_eq!(read(&warned), if out { WARNING } else { proof.pixel(colour) }, "{colour:?}");
            assert_eq!(read(&plain), proof.pixel(colour), "{colour:?}");
            assert_eq!((warned[i * 4 + 3], plain[i * 4 + 3]), ((i % 251) as u8, (i % 251) as u8), "alpha of {colour:?}");
            painted += out as usize;
        }
        assert!(painted > 0 && painted < colours.len());
    }

    #[test]
    fn a_large_image_is_proofed_like_a_small_one() {
        let Some(proof) = proof(PRINTER, Intent::Relative, true) else { return };
        let (width, height) = (512, 300);
        let mut state = 0x2545_f491u32;
        let image: Vec<u8> = (0..width * height * 4)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        // Enough for `par_lines` to share the lines out; one line at a time never is.
        assert!(image.len() >= super::super::SMALL_WORK && width * 4 < super::super::SMALL_WORK);
        for warn in [false, true] {
            let (mut whole, mut lines) = (image.clone(), image.clone());
            proof.apply(&mut whole, width, warn);
            lines.chunks_mut(width * 4).for_each(|line| proof.apply(line, width, warn));
            assert!(whole == lines, "warn {warn}");
            assert!(whole != image);
        }
    }

    #[test]
    fn without_simulation_white_and_black_stay_and_greys_stay_neutral() {
        for intent in [Intent::Relative, Intent::Perceptual] {
            let Some(proof) = proof(PRINTER, intent, false) else { return };
            // Exactly: the highlight and shadow clipping overlays look for 255 and 0.
            assert_eq!(proof.pixel([255; 3]), [255; 3], "{intent:?}");
            assert_eq!(proof.pixel([0; 3]), [0; 3], "{intent:?}");
            assert_eq!(proof.paper(), [255; 3]);
            for grey in greys() {
                let printed = proof.pixel(grey);
                // Measured: 3 levels apart at most (Relative), 4 (Perceptual). The profile's
                // 8-bit tables do not hold grey any closer.
                assert!(spread(printed) <= 5, "{intent:?} {grey:?} -> {printed:?}");
                // Measured: 6 levels at most (Relative), 9 (Perceptual), both at level 16, where
                // the print's shadows are closer together than the photo's.
                assert!(apart(printed, grey) <= 10, "{intent:?} {grey:?} -> {printed:?}");
            }
        }
    }

    #[test]
    fn colours_inside_the_gamut_barely_move_under_relative() {
        let Some(proof) = proof(PRINTER, Intent::Relative, false) else { return };
        // Measured: skin moves 2 levels, the muted green 1, the muted blue 4.
        for colour in [SKIN, MUTED_GREEN, MUTED_BLUE] {
            assert!(apart(proof.pixel(colour), colour) <= 5, "{colour:?} -> {:?}", proof.pixel(colour));
        }
        // While one outside it is brought a long way in.
        assert!(apart(proof.pixel(BLUE), BLUE) > 60);
    }

    #[test]
    fn simulating_paper_and_ink_lifts_black_and_tints_the_paper() {
        for intent in [Intent::Relative, Intent::Perceptual] {
            let Some(proof) = proof(PRINTER, intent, true) else { return };
            // Measured: black shows as (15, 15, 14) under Relative, (13, 14, 13) under Perceptual.
            let black = proof.pixel([0; 3]);
            assert!(black.iter().all(|&v| (8..40).contains(&v)), "{intent:?} {black:?}");
            // The paper is the proof of white, and this profile's is darker and yellower than
            // the display's white: measured (224, 223, 216).
            let paper = proof.paper();
            assert!(apart(paper, proof.pixel([255; 3])) <= 1, "{paper:?} against {:?}", proof.pixel([255; 3]));
            assert!(paper.iter().all(|&v| (200..240).contains(&v)), "{paper:?}");
            assert!(paper[2] + 4 < paper[0] && paper[2] + 4 < paper[1], "{paper:?}");
            // A mid grey is dimmer on that paper than it was on the display.
            assert!(proof.pixel([128; 3]).iter().all(|&v| v < 120));
        }
    }

    #[test]
    fn paper_white_scales_a_colour_channel_by_channel() {
        let paper = [0.7066, 0.7344, 0.5699];
        let white = on_paper(D50, paper);
        let half = on_paper(D50.map(|v| v / 2.0), paper);
        for i in 0..3 {
            assert!((white[i] - paper[i]).abs() < 1e-12 && (half[i] - paper[i] / 2.0).abs() < 1e-12);
        }
        let unchanged = on_paper([0.2, 0.3, 0.1], D50);
        assert!((0..3).all(|i| (unchanged[i] - [0.2, 0.3, 0.1][i]).abs() < 1e-12));
    }

    #[test]
    fn a_display_profiles_paper_is_white_even_when_simulated() {
        // sRGB's profile gives D65 as its white point, but a display's white is simply white.
        let Some(proof) = proof("sRGB Profile.icc", Intent::Relative, true) else { return };
        assert_eq!(proof.paper(), [255; 3]);
        assert_eq!(proof.pixel([255; 3]), [255; 3]);
    }

    #[test]
    fn perceptual_and_relative_differ_for_a_colour_out_of_gamut() {
        let (Some(perceptual), Some(relative)) = (proof(PRINTER, Intent::Perceptual, false), proof(PRINTER, Intent::Relative, false)) else { return };
        // This profile's two tables are nearly one: out of gamut they are 3 levels apart at
        // most. Measured for this blue: (25, 64, 131) and (22, 64, 132).
        let colour = [17, 34, 170];
        assert!(relative.out_of_gamut(colour) && perceptual.out_of_gamut(colour));
        let (a, b) = (perceptual.pixel(colour), relative.pixel(colour));
        assert!(apart(a, b) >= 2, "{a:?} and {b:?}");
        // Both are still that blue, brought in.
        for printed in [a, b] {
            assert!(printed[2] > printed[1] && printed[1] > printed[0] && apart(printed, colour) < 60, "{printed:?}");
        }
        // Measured: 1774 of the sweep's 4096 colours come out differently.
        let different = sweep().filter(|&c| perceptual.pixel(c) != relative.pixel(c)).count();
        assert!(different > 1000, "{different}");
    }

    #[test]
    fn srgb_holds_every_srgb_colour_and_proofs_to_itself() {
        for (intent, simulate) in [(Intent::Relative, false), (Intent::Perceptual, false), (Intent::Relative, true)] {
            let Some(proof) = proof("sRGB Profile.icc", intent, simulate) else { return };
            for colour in sweep() {
                assert!(!proof.out_of_gamut(colour), "{colour:?}");
                // Measured: 1 level at most, from the profile's 1024-step tone curve.
                assert!(apart(proof.pixel(colour), colour) <= 1, "{colour:?} -> {:?}", proof.pixel(colour));
            }
        }
    }

    #[test]
    fn wider_rgb_spaces_hold_every_srgb_colour() {
        for file in ["Display P3.icc", "AdobeRGB1998.icc", "ROMM RGB.icc"] {
            let Some(proof) = proof(file, Intent::Relative, false) else { continue };
            assert_eq!(proof.space(), Space::Rgb);
            for colour in sweep() {
                assert!(!proof.out_of_gamut(colour), "{file} {colour:?}");
                // Measured: exact on this sweep.
                assert!(apart(proof.pixel(colour), colour) <= 1, "{file} {colour:?} -> {:?}", proof.pixel(colour));
            }
        }
    }

    #[test]
    fn a_narrower_rgb_space_does_not_hold_srgbs_red() {
        // The old Apple RGB of "Generic RGB": measured, 828 of the sweep's 4096 are outside it.
        let Some(proof) = proof("Generic RGB Profile.icc", Intent::Relative, false) else { return };
        assert!(proof.out_of_gamut([255, 0, 0]));
        assert!(!proof.out_of_gamut([128; 3]) && !proof.out_of_gamut(SKIN));
        assert_eq!(proof.pixel([128; 3]), [128; 3]);
    }

    #[test]
    fn a_grey_destination_shows_the_photo_in_grey_and_marks_nothing() {
        let Some(proof) = proof("Generic Gray Gamma 2.2 Profile.icc", Intent::Relative, false) else { return };
        assert_eq!(proof.space(), Space::Gray);
        for colour in sweep() {
            let printed = proof.pixel(colour);
            assert!(spread(printed) == 0, "{colour:?} -> {printed:?}");
            assert!(!proof.out_of_gamut(colour));
        }
        assert_eq!((proof.pixel([0; 3]), proof.pixel([255; 3])), ([0; 3], [255; 3]));
        assert!(apart(proof.pixel([128; 3]), [128; 3]) <= 1);
        // Green is the lightest of the primaries, blue the darkest.
        assert!(proof.pixel(GREEN)[0] > proof.pixel([255, 0, 0])[0] && proof.pixel([255, 0, 0])[0] > proof.pixel(BLUE)[0]);
    }

    #[test]
    fn installed_profiles_are_usable_sorted_and_named_once() {
        if system("sRGB Profile.icc").is_none() || system(PRINTER).is_none() {
            return;
        }
        let found = installed();
        let named = |name: &str| found.iter().find(|info| info.name == name);
        assert_eq!(named("sRGB IEC61966-2.1").map(|info| info.space), Some(Space::Rgb));
        assert_eq!(named("Generic CMYK Profile").map(|info| (info.space, info.path.clone())), Some((Space::Cmyk, Path::new(FOLDER).join(PRINTER))));
        assert!(found.iter().any(|info| info.space == Space::Gray));
        for pair in found.windows(2) {
            assert!(pair[0].name.to_lowercase() <= pair[1].name.to_lowercase(), "{} before {}", pair[0].name, pair[1].name);
            assert!(pair[0].name != pair[1].name);
        }
        for info in &found {
            assert!(!info.name.is_empty());
            assert_eq!(describe(&info.path).map(|again| again.name), Some(info.name.clone()));
        }
        // Effects, Lab and XYZ are not places a photo can be printed.
        for name in ["Sepia", "Black & White", "Generic Lab Profile", "Generic XYZ Profile", "Web Safe Colors"] {
            assert!(named(name).is_none(), "{name}");
        }
    }

    #[test]
    fn an_effect_profile_is_not_a_destination() {
        let sepia = Path::new("/Library/ColorSync/Profiles/Sepia Tone.icc");
        if !sepia.exists() {
            return;
        }
        assert_eq!(describe(sepia), None);
        let refused = Proof::load(sepia, Intent::Relative, false).err().expect("an effect is refused");
        assert!(refused.contains("effect profile"), "{refused}");
    }

    #[test]
    fn profiles_in_a_folder_are_listed_once_per_name() {
        let (Some(srgb), Some(printer)) = (system("sRGB Profile.icc"), system(PRINTER)) else { return };
        let folder = std::env::temp_dir().join(format!("laika-proof-{}", std::process::id()));
        let deeper = folder.join("Displays").join("Deeper");
        std::fs::create_dir_all(&deeper).unwrap();
        std::fs::write(folder.join("a.icc"), &srgb).unwrap();
        std::fs::write(folder.join("Displays").join("the same again.ICM"), &srgb).unwrap();
        std::fs::write(deeper.join("printer.icc"), &printer).unwrap();
        std::fs::write(folder.join("junk.icc"), b"not a profile at all").unwrap();
        std::fs::write(folder.join("notes.txt"), &srgb).unwrap();
        let names = |depth: usize| profiles_in(&[(folder.clone(), depth)]).into_iter().map(|info| (info.name, info.path)).collect::<Vec<_>>();
        let (shallow, deep) = (names(1), names(2));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(shallow, [("sRGB IEC61966-2.1".to_string(), folder.join("a.icc"))]);
        assert_eq!(deep, [("Generic CMYK Profile".to_string(), deeper.join("printer.icc")), ("sRGB IEC61966-2.1".to_string(), folder.join("a.icc"))]);
    }

    #[test]
    fn a_proof_is_named_after_its_profile() {
        let path = Path::new(FOLDER).join(PRINTER);
        let Ok(proof) = Proof::load(&path, Intent::Perceptual, true) else { return };
        assert_eq!((proof.name(), proof.space(), proof.intent(), proof.simulate()), ("Generic CMYK Profile", Space::Cmyk, Intent::Perceptual, true));
        let missing = Proof::load(Path::new("/nowhere/Fine Art Matte.icc"), Intent::Relative, false).err().expect("no such file");
        assert!(missing.contains("Fine Art Matte"), "{missing}");
    }

    #[test]
    fn garbage_is_refused_in_plain_words() {
        let mut noise: Vec<u8> = (0..4000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut signed = noise.clone();
        signed[36..40].copy_from_slice(b"acsp");
        noise[36] = 0;
        for bytes in [&[][..], &[0; 4], b"not a profile at all", &noise, &signed] {
            let refused = Proof::new(bytes, Intent::Relative, false).err().expect("garbage is refused");
            assert!(refused.contains(' ') && refused.ends_with('.') && !refused.contains("Err"), "{refused}");
        }
    }

    #[test]
    fn a_cut_off_or_damaged_profile_never_panics() {
        let Some(icc) = system(PRINTER) else { return };
        let try_it = |bytes: &[u8]| {
            if let Ok(device) = Device::read(bytes) {
                // Whatever was read can be asked about colours.
                for colour in [[0.0; 3], D50, [0.3, 0.2, 0.5]] {
                    let printed = device.print(&device.colorimetric, device.black(), colour);
                    assert!(printed.iter().all(|v| !v.is_nan()));
                }
                device.perceptual_black();
            }
        };
        for length in (0..icc.len()).step_by(1009) {
            try_it(&icc[..length]);
        }
        // The header and the list of tags, one byte spoiled at a time.
        for at in (0..400).step_by(3) {
            let mut spoiled = icc.clone();
            spoiled[at] ^= 0x5a;
            try_it(&spoiled);
        }
    }

    #[test]
    fn intents_are_found_again_by_their_ids() {
        for intent in [Intent::Perceptual, Intent::Relative] {
            assert_eq!(Intent::from_id(intent.id()), Some(intent));
        }
        assert_eq!((Intent::Perceptual.id(), Intent::Relative.id()), ("perceptual", "relative"));
        assert_eq!((Intent::Perceptual.label(), Intent::Relative.label()), ("Perceptual", "Relative"));
        assert_eq!(Intent::from_id("absolute"), None);
        assert_eq!(Intent::default(), Intent::Perceptual);
    }

    /// A 2 × 2 × 2 grid that returns what it is given.
    fn plain_grid() -> Vec<u16> {
        (0..8u16).flat_map(|node| [node >> 2 & 1, node >> 1 & 1, node & 1].map(|bit| bit * 65535)).collect()
    }

    #[test]
    fn lab_is_written_as_each_kind_of_table_expects() {
        // ICC's own examples: in the old 16-bit tables L* 100 is 0xFF00 and a* 0 is 0x8000; in
        // 8-bit ones they are 255 and 128.
        let ends = |entries: u16| (0..3).flat_map(|_| (0..entries).map(move |i| (i as u32 * 65535 / (entries as u32 - 1)) as u16)).collect::<Vec<_>>();
        let table = |lut_type, entries: u16| {
            let narrow = |values: Vec<u16>| if lut_type == LutType::Lut8 { LutStore::Store8(values.iter().map(|&v| (v >> 8) as u8).collect()) } else { LutStore::Store16(values) };
            LutWarehouse::Lut(LutDataType {
                num_input_channels: 3,
                num_output_channels: 3,
                num_clut_grid_points: 2,
                matrix: Matrix3d { v: IDENTITY },
                num_input_table_entries: entries,
                num_output_table_entries: entries,
                input_table: narrow(ends(entries)),
                clut_table: narrow(plain_grid()),
                output_table: narrow(ends(entries)),
                lut_type,
            })
        };
        let old = Chain::read(&table(LutType::Lut16, 2), false, DataColorSpace::Lab, 3).unwrap();
        let new = Chain::read(&table(LutType::Lut8, 256), false, DataColorSpace::Lab, 3).unwrap();
        assert_eq!((old.coding, new.coding), (Coding::OldLab, Coding::Lab));
        let close = |found: [f64; 4], expected: [f64; 3]| (0..3).all(|i| (found[i] - expected[i]).abs() < 1e-6);
        assert!(close(old.to_device(D50), [65280.0, 32768.0, 32768.0].map(|v| v / 65535.0)), "{:?}", old.to_device(D50));
        assert!(close(new.to_device(D50), [255.0, 128.0, 128.0].map(|v| v / 255.0)), "{:?}", new.to_device(D50));
        // And each reads back what it wrote.
        for chain in [&old, &new] {
            let colour = xyz([62.0, 31.0, -48.0]);
            let back = chain.to_pcs(chain.to_device(colour));
            assert!(delta_e(lab(back), [62.0, 31.0, -48.0]) < 1e-3, "{:?}", lab(back));
        }
        // A table for some other number of channels is not this device's.
        assert!(Chain::read(&table(LutType::Lut16, 2), false, DataColorSpace::Lab, 4).is_none());
    }

    #[test]
    fn a_version_4_table_gives_the_colours_of_the_matrix_it_was_made_from() {
        // sRGB written the version 4 way: curves, a matrix and (to try it) a grid that changes
        // nothing, towards XYZ; and the same backwards.
        let to_pcs = srgb_to_pcs();
        let from_pcs = inverse(&to_pcs).unwrap();
        let same = || vec![ToneReprCurve::Lut(vec![]); 3];
        let decode = || vec![ToneReprCurve::Parametric(vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]); 3];
        let encode = || vec![ToneReprCurve::Lut((0..4096).map(|i| (srgb_encode(i as f64 / 4095.0) * 65535.0).round() as u16).collect()); 3];
        let mut grid_points = [0u8; 16];
        grid_points[..3].copy_from_slice(&[2; 3]);
        let forward = LutWarehouse::Multidimensional(LutMultidimensionalType {
            num_input_channels: 3,
            num_output_channels: 3,
            grid_points,
            clut: Some(LutStore::Store16(plain_grid())),
            a_curves: same(),
            b_curves: same(),
            m_curves: decode(),
            matrix: Matrix3d { v: to_pcs.map(|row| row.map(|v| v * XYZ_SCALE)) },
            bias: Vector3d { v: [0.0; 3] },
        });
        let backward = LutWarehouse::Multidimensional(LutMultidimensionalType {
            num_input_channels: 3,
            num_output_channels: 3,
            grid_points: [0; 16],
            clut: None,
            a_curves: vec![],
            b_curves: same(),
            m_curves: encode(),
            matrix: Matrix3d { v: from_pcs.map(|row| row.map(|v| v / XYZ_SCALE)) },
            bias: Vector3d { v: [0.0; 3] },
        });
        let forward = Chain::read(&forward, true, DataColorSpace::Xyz, 3).unwrap();
        let backward = Chain::read(&backward, false, DataColorSpace::Xyz, 3).unwrap();
        assert_eq!((forward.steps.len(), backward.steps.len()), (5, 3));
        for colour in sweep().step_by(7) {
            let rgb = colour.map(|v| v as f64 / 255.0);
            let expected = mul(&to_pcs, rgb.map(srgb_decode));
            let found = forward.to_pcs([rgb[0], rgb[1], rgb[2], 0.0]);
            assert!((0..3).all(|i| (found[i] - expected[i]).abs() < 1e-6), "{colour:?}: {found:?} for {expected:?}");
            let device = backward.to_device(expected);
            assert!((0..3).all(|i| (device[i] - rgb[i]).abs() < 2e-3), "{colour:?}: {device:?}");
        }
        // A grid needs its device's channels; curves and a matrix alone only do for three.
        assert!(Chain::read(&LutWarehouse::Multidimensional(LutMultidimensionalType { num_output_channels: 4, ..match &backward_cmyk() { LutWarehouse::Multidimensional(table) => table.clone(), LutWarehouse::Lut(_) => unreachable!() } }), false, DataColorSpace::Xyz, 4).is_none());
    }

    /// A table to four inks that has no grid: not a thing a profile may hold.
    fn backward_cmyk() -> LutWarehouse {
        LutWarehouse::Multidimensional(LutMultidimensionalType {
            num_input_channels: 3,
            num_output_channels: 4,
            grid_points: [0; 16],
            clut: None,
            a_curves: vec![],
            b_curves: vec![ToneReprCurve::Lut(vec![]); 3],
            m_curves: vec![],
            matrix: Matrix3d { v: IDENTITY },
            bias: Vector3d { v: [0.0; 3] },
        })
    }

    #[test]
    fn tone_curves_are_undone_by_find() {
        let curves = [
            Curve::Same,
            Curve::Gamma(2.2),
            Curve::read(&ToneReprCurve::Parametric(vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])),
            Curve::read(&ToneReprCurve::Parametric(vec![1.8, 1.0, 0.0])),
            Curve::Table((0..=64).map(|i| (i as f32 / 64.0).powi(2)).collect()),
        ];
        for curve in &curves {
            for step in 0..=50 {
                let x = step as f64 / 50.0;
                assert!((curve.find(curve.at(x)) - x).abs() < 1e-6, "{curve:?} at {x}");
            }
        }
        // One that falls is undone too.
        let falling = Curve::Table(vec![1.0, 0.5, 0.0]);
        assert!((falling.find(0.25) - 0.75).abs() < 1e-6);
    }

    /// How long a proof takes to make and to apply: `cargo test imaging::proof -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn timing() {
        let (width, height) = (2048, 1365);
        let mut state = 7u32;
        let image: Vec<u8> = (0..width * height * 4)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        for file in [PRINTER, "sRGB Profile.icc", "Display P3.icc"] {
            let Some(icc) = system(file) else { continue };
            for intent in [Intent::Relative, Intent::Perceptual] {
                let started = std::time::Instant::now();
                let proof = Proof::new(&icc, intent, false).unwrap();
                let made = started.elapsed();
                let mut best = std::time::Duration::MAX;
                for warn in [false, true, false, true, false, true] {
                    let mut pixels = image.clone();
                    let started = std::time::Instant::now();
                    proof.apply(&mut pixels, width, warn);
                    best = best.min(started.elapsed());
                }
                println!("{file}, {}: table made in {made:.1?}, {width} × {height} proofed in {best:.1?}", intent.label());
            }
        }
    }
}
