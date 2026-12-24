//! Profiles (L22): a photo's base look, chosen without moving a slider.
//!
//! A profile is a colour-to-colour table (a 3D lookup table, as creative profiles are in
//! Camera Raw) applied over everything the sliders have done, before the vignette and the
//! grain. Its Amount fades it in: 0 leaves the photo as the sliders made it, 100 is the look
//! as made, 200 pushes it as far again.
//!
//! - **Laika** profiles are the plain renderings: Color (the default: no table at
//!   all), Neutral, Portrait, Landscape, Vivid and Monochrome.
//! - **Camera matching** has one entry, for RAW files that carry the camera's own rendering
//!   (its embedded JPEG): a tone curve and a colour matrix fitted, for that photo, between
//!   Laika's rendering and the camera's.
//! - **Artistic** and **B&W** are looks.
//!
//! Each built-in look is written as ordinary develop settings (a tone curve, the mixer,
//! saturation, a grade) and run through the pipeline's own colour stage to fill its table,
//! so a profile can do what the panels can and nothing they can't.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::creative_lut::CreativeLut;
pub use super::creative_lut::LutSpace;
pub(crate) use super::creative_lut::MAX_BYTES as MAX_CUBE_BYTES;
use super::curve::{Channel, PointCurve};
use super::develop::{ColourStage, Param, Settings};
use super::grading::{Part, Zone};
use super::mixer::{Band, Mix};
use super::{SourceImage, luma};

/// The profile a photo starts with: Laika's own rendering, with no table.
pub const DEFAULT: &str = "color";
/// The profile fitted to the camera's own rendering.
pub const CAMERA: &str = "camera";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileGroup {
    Laika,
    Camera,
    Artistic,
    Monochrome,
}

impl ProfileGroup {
    pub const ALL: [ProfileGroup; 4] = [ProfileGroup::Laika, ProfileGroup::Camera, ProfileGroup::Artistic, ProfileGroup::Monochrome];

    pub fn label(self) -> &'static str {
        match self {
            ProfileGroup::Laika => "Laika",
            ProfileGroup::Camera => "Camera matching",
            ProfileGroup::Artistic => "Artistic",
            ProfileGroup::Monochrome => "B&W",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub group: ProfileGroup,
}

const fn info(id: &'static str, name: &'static str, group: ProfileGroup) -> ProfileInfo {
    ProfileInfo { id, name, group }
}

/// Every profile, in the order the browser lists them.
pub const PROFILES: [ProfileInfo; 22] = [
    info(DEFAULT, "Color", ProfileGroup::Laika),
    info("neutral", "Neutral", ProfileGroup::Laika),
    info("portrait", "Portrait", ProfileGroup::Laika),
    info("landscape", "Landscape", ProfileGroup::Laika),
    info("vivid", "Vivid", ProfileGroup::Laika),
    info("monochrome", "Monochrome", ProfileGroup::Laika),
    info(CAMERA, "Camera", ProfileGroup::Camera),
    info("faded-film", "Faded film", ProfileGroup::Artistic),
    info("teal-amber", "Teal and amber", ProfileGroup::Artistic),
    info("cross-process", "Cross process", ProfileGroup::Artistic),
    info("warm-matte", "Warm matte", ProfileGroup::Artistic),
    info("cool-chrome", "Cool chrome", ProfileGroup::Artistic),
    info("bleach", "Bleach bypass", ProfileGroup::Artistic),
    info("golden", "Golden hour", ProfileGroup::Artistic),
    info("bw-red", "Red filter", ProfileGroup::Monochrome),
    info("bw-yellow", "Yellow filter", ProfileGroup::Monochrome),
    info("bw-green", "Green filter", ProfileGroup::Monochrome),
    info("bw-blue", "Blue filter", ProfileGroup::Monochrome),
    info("bw-contrast", "High contrast", ProfileGroup::Monochrome),
    info("bw-soft", "Soft", ProfileGroup::Monochrome),
    info("bw-sepia", "Sepia", ProfileGroup::Monochrome),
    info("bw-selenium", "Selenium", ProfileGroup::Monochrome),
];

pub fn find(id: &str) -> Option<&'static ProfileInfo> {
    PROFILES.iter().find(|profile| profile.id == id)
}

/// The profile `id` names, as the id settings keep; one that isn't known is the default.
pub fn known(id: &str) -> &'static str {
    if let Some(info) = find(id) {
        return info.id;
    }
    // Keep references from another machine so importing its settings can restore the look.
    if id.strip_prefix("cube-").is_some_and(|hash| {
        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    }) {
        return creative().intern(id);
    }
    DEFAULT
}

pub fn name(id: &str) -> &'static str {
    if let Some(info) = find(id) {
        return info.name;
    }
    if id.starts_with("cube-") {
        return creative().profiles.get(id).map_or("Missing LUT", |(name, _)| *name);
    }
    "Color"
}

#[derive(Default)]
struct Registry {
    ids: HashSet<&'static str>,
    profiles: HashMap<&'static str, (&'static str, Arc<Lut3>)>,
}

impl Registry {
    fn intern(&mut self, id: &str) -> &'static str {
        if let Some(&existing) = self.ids.get(id) {
            return existing;
        }
        let id = Box::leak(id.to_owned().into_boxed_str());
        self.ids.insert(id);
        id
    }
}

fn creative() -> std::sync::MutexGuard<'static, Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// An imported profile and the portable data needed to recreate it.
#[derive(Clone)]
pub struct CreativeProfile {
    id: String,
    pub name: String,
    pub space: LutSpace,
    source: Arc<str>,
    lut: Arc<Lut3>,
}

impl std::fmt::Debug for CreativeProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreativeProfile").field("id", &self.id).field("name", &self.name).field("space", &self.space).finish()
    }
}

impl PartialEq for CreativeProfile {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl CreativeProfile {
    pub fn from_cube(source: &str, fallback: &str, space: LutSpace) -> Result<Self, String> {
        let (title, source, table) = CreativeLut::parse(source, space)?;
        let valid = |name: &str| !name.is_empty() && name.len() <= 512 && !name.chars().any(char::is_control);
        let name = title.filter(|s| valid(s)).or_else(|| valid(fallback).then(|| fallback.to_owned()))
            .unwrap_or_else(|| "Creative LUT".into());
        let mut digest = Sha256::new();
        digest.update(space.id());
        digest.update([0]);
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(source.as_bytes());
        let id = format!("cube-{:x}", digest.finalize());
        Ok(Self { id, name, space, source: source.into(), lut: Arc::new(Lut3 { table: Vec::new(), creative: Some(table) }) })
    }

    pub fn id(&self) -> &'static str {
        creative().intern(&self.id)
    }

    pub fn key(&self) -> &str {
        &self.id
    }

    /// Publish a profile after the owning store has loaded or saved it.
    pub fn register(&self) {
        let mut registry = creative();
        let id = registry.intern(&self.id);
        registry.profiles.entry(id).or_insert_with(|| (Box::leak(self.name.clone().into_boxed_str()), self.lut.clone()));
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({ "id": self.id, "name": self.name, "space": self.space.id(), "cube": &*self.source })
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let name = value["name"].as_str()?;
        let space = LutSpace::from_id(value["space"].as_str()?)?;
        let profile = Self::from_cube(value["cube"].as_str()?, name, space).ok()?;
        (value["id"].as_str()? == profile.id && name == profile.name).then_some(profile)
    }
}

// ---------------------------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------------------------

/// Points along each edge of the table.
const EDGE: usize = 33;

/// A colour-to-colour table over display values 0 to 1, read with trilinear interpolation.
pub struct Lut3 {
    table: Vec<[f32; 3]>,
    creative: Option<CreativeLut>,
}

impl Lut3 {
    pub fn from_fn(f: impl Fn([f32; 3]) -> [f32; 3]) -> Lut3 {
        let step = 1.0 / (EDGE - 1) as f32;
        let mut table = Vec::with_capacity(EDGE * EDGE * EDGE);
        for b in 0..EDGE {
            for g in 0..EDGE {
                for r in 0..EDGE {
                    table.push(f([r as f32 * step, g as f32 * step, b as f32 * step]));
                }
            }
        }
        Lut3 { table, creative: None }
    }

    #[inline]
    fn lookup(&self, v: [f32; 3]) -> [f32; 3] {
        let at = v.map(|c| c.clamp(0.0, 1.0) * (EDGE - 1) as f32);
        let low = at.map(|c| (c.floor() as usize).min(EDGE - 2));
        let f = [at[0] - low[0] as f32, at[1] - low[1] as f32, at[2] - low[2] as f32];
        let cell = |dr: usize, dg: usize, db: usize| self.table[((low[2] + db) * EDGE + low[1] + dg) * EDGE + low[0] + dr];
        let mut out = [0.0f32; 3];
        for (db, wb) in [(0, 1.0 - f[2]), (1, f[2])] {
            for (dg, wg) in [(0, 1.0 - f[1]), (1, f[1])] {
                for (dr, wr) in [(0, 1.0 - f[0]), (1, f[0])] {
                    let (weight, c) = (wb * wg * wr, cell(dr, dg, db));
                    for k in 0..3 {
                        out[k] += c[k] * weight;
                    }
                }
            }
        }
        out
    }

    /// `v` with `amount` of the look on it (1 is the look as made).
    #[inline]
    pub fn apply(&self, v: [f32; 3], amount: f32) -> [f32; 3] {
        if let Some(creative) = &self.creative {
            return creative.apply(v, amount);
        }
        let look = self.lookup(v);
        // Anything past white stays as far past it as it was.
        let inside = v.map(|c| c.clamp(0.0, 1.0));
        let mut out = [0, 1, 2].map(|k| v[k] + (look[k] - inside[k]) * amount);
        // The table covers sRGB. A colour outside it (a channel below zero) gets the look of
        // the nearest colour inside and keeps what it has below zero, as far as the look
        // keeps colour at all: a look that makes that colour grey must not leave a cast.
        if v[0] < 0.0 || v[1] < 0.0 || v[2] < 0.0 {
            let spread = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
            let lost = 1.0 - (spread(look) / spread(inside).max(1e-6)).min(1.0);
            for k in 0..3 {
                out[k] -= v[k].min(0.0) * lost * amount;
            }
        }
        out
    }

    pub(crate) fn pack_gpu(&self, values: &mut Vec<f32>) {
        if let Some(creative) = &self.creative {
            creative.pack(values);
        } else {
            // Same layout as a creative LUT. Encoding 0 selects the built-in interpolation.
            values.extend([0.0, 0.0, EDGE as f32]);
            values.extend([0.0; 12]);
            values.extend(self.table.iter().flatten());
        }
    }
}

/// A built-in profile's look as develop settings, or `None` for the default and for the
/// camera's (which is fitted to a photo, not written down).
fn recipe(id: &str) -> Option<Settings> {
    let mut s = Settings::default();
    let curve = |s: &mut Settings, points: &[(u8, u8)]| *s.curve.point_mut(Channel::Rgb) = PointCurve::from_points(points);
    let tint = |s: &mut Settings, zone: Zone, hue: f32, saturation: f32| {
        s.set(Param::Grade(zone, Part::Hue), hue);
        s.set(Param::Grade(zone, Part::Saturation), saturation);
    };
    let grey = |s: &mut Settings, mix: [f32; 8]| {
        s.bw = true;
        for (band, value) in Band::ALL.into_iter().zip(mix) {
            s.set(Param::Mix(Mix::Grey, band), value);
        }
    };
    match id {
        "neutral" => {
            // Flatter and quieter: room to work in.
            curve(&mut s, &[(0, 0), (64, 72), (128, 130), (192, 186), (255, 255)]);
            s.set(Param::Saturation, -12.0);
        }
        "portrait" => {
            // Gentle contrast, skin a little lighter and less red.
            curve(&mut s, &[(0, 0), (64, 66), (128, 132), (192, 194), (255, 255)]);
            s.set(Param::Mix(Mix::Saturation, Band::Red), -8.0);
            s.set(Param::Mix(Mix::Saturation, Band::Orange), -6.0);
            s.set(Param::Mix(Mix::Luminance, Band::Orange), 6.0);
            s.set(Param::Vibrance, 6.0);
        }
        "landscape" => {
            // More contrast, deeper skies, richer foliage.
            curve(&mut s, &[(0, 0), (64, 56), (128, 128), (192, 200), (255, 255)]);
            s.set(Param::Mix(Mix::Saturation, Band::Green), 18.0);
            s.set(Param::Mix(Mix::Saturation, Band::Aqua), 14.0);
            s.set(Param::Mix(Mix::Saturation, Band::Blue), 18.0);
            s.set(Param::Mix(Mix::Luminance, Band::Blue), -10.0);
            s.set(Param::Vibrance, 10.0);
        }
        "vivid" => {
            *s.curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
            s.set(Param::Saturation, 18.0);
            s.set(Param::Vibrance, 12.0);
        }
        "monochrome" => grey(&mut s, [0.0; 8]),
        "faded-film" => {
            // Lifted blacks, held-back whites, a little colour taken out, warm highlights.
            curve(&mut s, &[(0, 26), (60, 68), (128, 130), (200, 198), (255, 238)]);
            s.set(Param::Saturation, -18.0);
            tint(&mut s, Zone::Highlights, 45.0, 14.0);
            tint(&mut s, Zone::Shadows, 210.0, 10.0);
        }
        "teal-amber" => {
            curve(&mut s, &[(0, 4), (64, 56), (128, 128), (192, 200), (255, 252)]);
            tint(&mut s, Zone::Shadows, 190.0, 30.0);
            tint(&mut s, Zone::Highlights, 38.0, 28.0);
            s.set(Param::Vibrance, 8.0);
        }
        "cross-process" => {
            // Each channel on its own curve, as film in the wrong chemistry.
            *s.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(0, 0), (80, 64), (176, 198), (255, 255)]);
            *s.curve.point_mut(Channel::Green) = PointCurve::from_points(&[(0, 0), (64, 60), (128, 140), (255, 250)]);
            *s.curve.point_mut(Channel::Blue) = PointCurve::from_points(&[(0, 28), (128, 122), (255, 222)]);
            s.set(Param::Saturation, 10.0);
        }
        "warm-matte" => {
            curve(&mut s, &[(0, 20), (70, 78), (128, 132), (255, 244)]);
            tint(&mut s, Zone::Global, 40.0, 14.0);
            s.set(Param::Saturation, -8.0);
        }
        "cool-chrome" => {
            curve(&mut s, &[(0, 0), (64, 52), (128, 126), (192, 202), (255, 255)]);
            s.set(Param::Saturation, -22.0);
            tint(&mut s, Zone::Shadows, 220.0, 20.0);
            tint(&mut s, Zone::Midtones, 205.0, 8.0);
        }
        "bleach" => {
            *s.curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
            s.set(Param::Saturation, -45.0);
        }
        "golden" => {
            curve(&mut s, &[(0, 6), (128, 134), (255, 252)]);
            tint(&mut s, Zone::Highlights, 42.0, 30.0);
            tint(&mut s, Zone::Midtones, 35.0, 16.0);
            s.set(Param::Mix(Mix::Saturation, Band::Orange), 12.0);
            s.set(Param::Mix(Mix::Saturation, Band::Yellow), 10.0);
        }
        // A coloured filter over black-and-white film lightens its own colour and darkens
        // the one opposite. Red to Magenta.
        "bw-red" => grey(&mut s, [45.0, 30.0, 12.0, -15.0, -40.0, -60.0, -20.0, 15.0]),
        "bw-yellow" => grey(&mut s, [15.0, 25.0, 35.0, 10.0, -15.0, -35.0, -20.0, 0.0]),
        "bw-green" => grey(&mut s, [-25.0, -5.0, 15.0, 40.0, 15.0, -20.0, -30.0, -30.0]),
        "bw-blue" => grey(&mut s, [-45.0, -30.0, -20.0, -5.0, 25.0, 45.0, 25.0, -10.0]),
        "bw-contrast" => {
            grey(&mut s, [10.0, 10.0, 5.0, 0.0, -10.0, -20.0, -10.0, 0.0]);
            *s.curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
        }
        "bw-soft" => {
            grey(&mut s, [0.0; 8]);
            curve(&mut s, &[(0, 14), (64, 74), (128, 134), (192, 190), (255, 244)]);
        }
        "bw-sepia" => {
            grey(&mut s, [0.0; 8]);
            tint(&mut s, Zone::Global, 38.0, 26.0);
            curve(&mut s, &[(0, 8), (128, 130), (255, 248)]);
        }
        "bw-selenium" => {
            grey(&mut s, [0.0; 8]);
            tint(&mut s, Zone::Shadows, 250.0, 22.0);
            tint(&mut s, Zone::Highlights, 40.0, 8.0);
        }
        _ => return None,
    }
    Some(s)
}

/// A built-in profile's table, made the first time it is asked for. `None` for the default
/// (which has no table) and for the camera's (see [`fit_camera`]).
pub fn table(id: &str) -> Option<Arc<Lut3>> {
    if id.starts_with("cube-") {
        return creative().profiles.get(id).map(|(_, lut)| lut.clone());
    }
    static TABLES: OnceLock<Mutex<HashMap<&'static str, Arc<Lut3>>>> = OnceLock::new();
    let id = find(id)?.id;
    let mut tables = TABLES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(table) = tables.get(id) {
        return Some(table.clone());
    }
    let stage = ColourStage::new(&recipe(id)?);
    let table = Arc::new(Lut3::from_fn(|v| stage.apply(v).map(|c| c.clamp(0.0, 1.0))));
    tables.insert(id, table.clone());
    Some(table)
}

// ---------------------------------------------------------------------------------------------
// Camera matching
// ---------------------------------------------------------------------------------------------

/// The camera's own rendering of a photo (the JPEG it embeds in a RAW file), small: 8-bit
/// sRGB, three bytes per pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// The grid the two renderings are compared on: coarse enough that the few pixels by which
/// a camera's JPEG is framed differently stop counting.
const GRID: (usize, usize) = (48, 32);

/// A rendering averaged down to the grid, as display values 0 to 1.
fn blocks(rgb: &[u8], w: usize, h: usize, grid: (usize, usize)) -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity(grid.0 * grid.1);
    for gy in 0..grid.1 {
        let (y0, y1) = (gy * h / grid.1, ((gy + 1) * h / grid.1).max(gy * h / grid.1 + 1).min(h));
        for gx in 0..grid.0 {
            let (x0, x1) = (gx * w / grid.0, ((gx + 1) * w / grid.0).max(gx * w / grid.0 + 1).min(w));
            let mut sum = [0u64; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    for c in 0..3 {
                        sum[c] += rgb[(y * w + x) * 3 + c] as u64;
                    }
                }
            }
            let count = ((y1 - y0) * (x1 - x0)).max(1) as f32 * 255.0;
            out.push(sum.map(|s| s as f32 / count));
        }
    }
    out
}

/// The look that takes Laika's rendering of `source` to the camera's: a tone curve on
/// brightness, then a colour matrix. `None` when the two can't be compared (the camera's
/// JPEG is framed to another shape, or either is too small) or when the fit is no closer to
/// the camera than the photo already is.
pub fn fit_camera(source: &SourceImage, reference: &Reference) -> Option<Lut3> {
    let (w, h) = (source.width as usize, source.height as usize);
    let (rw, rh) = (reference.width as usize, reference.height as usize);
    if w < GRID.0 || h < GRID.1 || rw < GRID.0 || rh < GRID.1 || reference.rgb.len() < rw * rh * 3 {
        return None;
    }
    // Both the same way up, and the same shape to within a few percent.
    if (w as f32 / h as f32 - rw as f32 / rh as f32).abs() > 0.03 {
        return None;
    }
    let grid = if w >= h { GRID } else { (GRID.1, GRID.0) };
    let ours = blocks(&source.rgb, w, h, grid);
    let theirs = blocks(&reference.rgb, rw, rh, grid);
    // Blocks where either rendering has run out of range say nothing about the other.
    let usable: Vec<usize> = (0..ours.len())
        .filter(|&i| [ours[i], theirs[i]].iter().all(|c| c.iter().all(|&v| v > 0.02 && v < 0.98)))
        .collect();
    if usable.len() < ours.len() / 4 {
        return None;
    }
    // The tone curve: the camera's brightness at each of ours, rank for rank. (Matching by
    // rank doesn't need the two to line up pixel for pixel.)
    let mut from: Vec<f32> = usable.iter().map(|&i| luma(ours[i])).collect();
    let mut to: Vec<f32> = usable.iter().map(|&i| luma(theirs[i])).collect();
    from.sort_by(f32::total_cmp);
    to.sort_by(f32::total_cmp);
    const KNOTS: usize = 17;
    let mut knots: Vec<(f32, f32)> = vec![(0.0, 0.0)];
    for k in 0..KNOTS {
        let at = (k * (from.len() - 1)) / (KNOTS - 1);
        // A few blocks either side, so one odd block doesn't bend the curve.
        let (lo, hi) = (at.saturating_sub(4), (at + 5).min(from.len()));
        let mean = |values: &[f32]| values[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        let (x, y) = (mean(&from), mean(&to));
        if x > knots.last().unwrap().0 + 0.01 {
            knots.push((x, y.max(knots.last().unwrap().1)));
        }
    }
    // Beyond the brightest block, carry on to white.
    let last = *knots.last().unwrap();
    if last.0 < 0.995 {
        knots.push((1.0, (last.1 + (1.0 - last.0)).clamp(last.1, 1.0)));
    }
    let tone = move |l: f32| -> f32 {
        let l = l.clamp(0.0, 1.0);
        let i = knots.partition_point(|k| k.0 < l).clamp(1, knots.len() - 1);
        let (a, b) = (knots[i - 1], knots[i]);
        a.1 + (b.1 - a.1) * ((l - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0)
    };
    let toned = |v: [f32; 3]| -> [f32; 3] {
        let l = luma(v);
        if l > 0.004 { v.map(|c| c * tone(l) / l) } else { v.map(|c| c + tone(l) - l) }
    };
    // The colour matrix: least squares from our toned blocks to the camera's, held towards
    // "leave it alone" so a photo of one colour can't make up a wild matrix.
    let mut ata = [[0.0f64; 3]; 3];
    let mut atb = [[0.0f64; 3]; 3];
    for &i in &usable {
        let (a, b) = (toned(ours[i]), theirs[i]);
        for r in 0..3 {
            for c in 0..3 {
                ata[r][c] += (a[r] * a[c]) as f64;
                atb[r][c] += (a[r] * b[c]) as f64;
            }
        }
    }
    let hold = 0.02 * usable.len() as f64;
    for k in 0..3 {
        ata[k][k] += hold;
        atb[k][k] += hold;
    }
    let inverse = invert3(ata)?;
    // matrix[out][in] = sum over k of atb[k][out] * inverse[in][k].
    let mut matrix = [[0.0f32; 3]; 3];
    for (out, row) in matrix.iter_mut().enumerate() {
        for (input, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| inverse[input][k] * atb[k][out]).sum::<f64>() as f32;
        }
    }
    let look = move |v: [f32; 3]| -> [f32; 3] {
        let t = toned(v);
        [0, 1, 2].map(|r| (matrix[r][0] * t[0] + matrix[r][1] * t[1] + matrix[r][2] * t[2]).clamp(0.0, 1.0))
    };
    // Worth having only if it brings the photo closer to the camera's.
    let error = |f: &dyn Fn([f32; 3]) -> [f32; 3]| -> f32 {
        usable.iter().map(|&i| (0..3).map(|c| (f(ours[i])[c] - theirs[i][c]).abs()).sum::<f32>()).sum::<f32>() / usable.len() as f32
    };
    if error(&look) >= error(&|v| v) * 0.95 {
        return None;
    }
    Some(Lut3::from_fn(look))
}

fn invert3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let cof = |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    let det = m[0][0] * cof(1, 2, 1, 2) - m[0][1] * cof(1, 2, 0, 2) + m[0][2] * cof(1, 2, 0, 1);
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let mut out = [[0.0f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            let (r0, r1) = ((c + 1) % 3, (c + 2) % 3);
            let (c0, c1) = ((r + 1) % 3, (r + 2) % 3);
            out[r][c] = (m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]) / det;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_has_a_place_and_a_look() {
        let mut ids: Vec<&str> = PROFILES.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PROFILES.len(), "ids are unique");
        assert_eq!((known("vivid"), known("no such profile"), name("bw-red")), ("vivid", DEFAULT, "Red filter"));
        for profile in PROFILES {
            let has_table = table(profile.id).is_some();
            // The default has none (it is the pipeline as it is) and the camera's is fitted.
            assert_eq!(has_table, ![DEFAULT, CAMERA].contains(&profile.id), "{}", profile.id);
        }
        for group in ProfileGroup::ALL {
            assert!(PROFILES.iter().any(|p| p.group == group), "{}", group.label());
        }
    }

    /// The looks do what their names say, and Amount fades them in.
    #[test]
    fn looks_change_colour_as_named() {
        let skin = [0.78, 0.56, 0.45];
        let sky = [0.35, 0.55, 0.85];
        let look = |id: &str, v: [f32; 3]| table(id).unwrap().apply(v, 1.0);
        let chroma = |v: [f32; 3]| v[0].max(v[1]).max(v[2]) - v[0].min(v[1]).min(v[2]);
        assert!(chroma(look("vivid", sky)) > chroma(sky) * 1.15 && chroma(look("neutral", sky)) < chroma(sky));
        // Black & white profiles are grey; a red filter darkens a blue sky and lightens skin.
        for id in ["monochrome", "bw-red", "bw-blue", "bw-contrast", "bw-soft"] {
            assert!(chroma(look(id, sky)) < 0.01, "{id}");
        }
        assert!(look("bw-red", sky)[1] < look("monochrome", sky)[1] - 0.05 && look("bw-red", skin)[1] > look("monochrome", skin)[1]);
        assert!(look("bw-blue", sky)[1] > look("monochrome", sky)[1] + 0.05);
        // Toned ones keep a colour: sepia is warm.
        let sepia = look("bw-sepia", [0.5, 0.5, 0.5]);
        assert!(sepia[0] > sepia[2] + 0.03, "{sepia:?}");
        // A faded film lifts black and holds white back.
        assert!(look("faded-film", [0.0; 3])[1] > 0.05 && look("faded-film", [1.0; 3])[1] < 0.97);
        // Amount: none of it, half of it, twice it.
        let vivid = table("vivid").unwrap();
        assert_eq!(vivid.apply(sky, 0.0), sky);
        let (half, full, twice) = (vivid.apply(sky, 0.5), vivid.apply(sky, 1.0), vivid.apply(sky, 2.0));
        for c in 0..3 {
            assert!((half[c] - (sky[c] + full[c]) / 2.0).abs() < 1e-5);
            assert!((twice[c] - (2.0 * full[c] - sky[c])).abs() < 1e-5);
        }
        // What is past white stays past it.
        assert!(vivid.apply([1.4, 1.4, 1.4], 1.0)[0] > 1.3);
    }

    /// A table reads back what it was filled with, between its points too.
    #[test]
    fn the_table_interpolates() {
        let lut = Lut3::from_fn(|v| [v[0] * 0.5, v[1] * v[1], 1.0 - v[2]]);
        let out = lut.apply([0.3, 0.6, 0.9], 1.0);
        assert!((out[0] - 0.15).abs() < 1e-4 && (out[1] - 0.36).abs() < 2e-3 && (out[2] - 0.1).abs() < 1e-4, "{out:?}");
    }

    /// The table covers sRGB. A colour outside it (a channel below zero) gets the look of the
    /// nearest colour inside and keeps what it has below zero, as far as the look keeps
    /// colour: all of it through a look that changes nothing, none of it through one that
    /// makes greys. Nothing steps where a channel crosses zero, and what is past white is
    /// carried as it always was.
    #[test]
    fn a_look_on_a_colour_outside_srgb() {
        let wide = [0.8, -0.2, -0.1];
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|c| (a[c] - b[c]).abs() < 2e-3);
        let same = Lut3::from_fn(|v| v);
        for amount in [0.5, 1.0, 2.0] {
            assert!(close(same.apply(wide, amount), wide), "{:?}", same.apply(wide, amount));
        }
        assert!(close(same.apply([1.3, 0.5, -0.2], 1.0), [1.3, 0.5, -0.2]));
        // A black & white look: grey, the grey of the nearest colour sRGB holds, with no cast
        // left over from the channels below zero. Half of it is half way there.
        let mono = Lut3::from_fn(|v| [luma(v); 3]);
        let grey = luma([0.8, 0.0, 0.0]);
        assert!(close(mono.apply(wide, 1.0), [grey; 3]), "{:?}", mono.apply(wide, 1.0));
        assert!(close(mono.apply(wide, 0.5), [0.4 + grey / 2.0, -0.1 + grey / 2.0, -0.05 + grey / 2.0]));
        // A look that takes half the colour away keeps half of what was below zero.
        let pale = Lut3::from_fn(|v| v.map(|c| luma(v) + (c - luma(v)) * 0.5));
        assert!(close(pale.apply(wide, 1.0), [grey / 2.0 + 0.4, grey / 2.0 - 0.1, grey / 2.0 - 0.05]), "{:?}", pale.apply(wide, 1.0));
        // A look that adds colour doesn't add to what is below zero: it is kept as it was.
        let vivid = Lut3::from_fn(|v| v.map(|c| (luma(v) + (c - luma(v)) * 1.5).clamp(0.0, 1.0)));
        let out = vivid.apply(wide, 1.0);
        assert!(out[1] <= wide[1] + 1e-4 && out[2] <= wide[2] + 1e-4, "{out:?}");
        // No step where green crosses zero, whatever the look.
        for look in [&same, &mono, &pale, &vivid] {
            let (above, below) = (look.apply([0.8, 1e-5, 0.3], 1.0), look.apply([0.8, -1e-5, 0.3], 1.0));
            assert!((0..3).all(|c| (above[c] - below[c]).abs() < 1e-3), "{above:?} and {below:?}");
        }
    }

    /// How close the camera's profile brings real RAW files to their own camera's rendering:
    /// `RAW_SAMPLES=<dir> cargo test camera_profiles_on_real_files -- --ignored --nocapture`
    /// (with `PROFILE_OUT=<dir>` it also writes ours, the camera's and the match side by side).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn camera_profiles_on_real_files() {
        use crate::imaging::color::{delta_e2000, srgb8_to_lab};
        use crate::imaging::{DEFAULT_WHITE, Prepared, develop};
        let dir = std::path::PathBuf::from(std::env::var("RAW_SAMPLES").expect("set RAW_SAMPLES"));
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| crate::imaging::raw::is_raw(p)).collect();
        files.sort();
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let started = std::time::Instant::now();
            let source = crate::imaging::decode::decode_file(&path, Some(1200)).unwrap();
            let Some(reference) = source.reference.clone() else {
                println!("{name:<16} no camera rendering in the file");
                continue;
            };
            let white = source.as_shot.unwrap_or(DEFAULT_WHITE);
            let prepared = Prepared::new(Arc::new(source));
            let fitted = std::time::Instant::now();
            let Some(_) = prepared.camera_look() else {
                println!("{name:<16} no match made (camera rendering {}×{})", reference.width, reference.height);
                continue;
            };
            let fit_time = fitted.elapsed();
            let mut settings = Settings::default();
            let ours = develop(&prepared, &settings, white);
            settings.profile = CAMERA;
            let matched = develop(&prepared, &settings, white);
            // Colour difference from the camera's rendering, block by block.
            let grid = (reference.width as usize / 2, reference.height as usize / 2);
            let rgb = |d: &crate::imaging::Developed| -> Vec<u8> { d.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect() };
            let theirs = blocks(&reference.rgb, reference.width as usize, reference.height as usize, grid);
            let against = |d: &crate::imaging::Developed| -> f64 {
                let mine = blocks(&rgb(d), d.width as usize, d.height as usize, grid);
                let lab = |v: [f32; 3]| srgb8_to_lab(v.map(|c| (c * 255.0 + 0.5) as u8));
                let mut errors: Vec<f64> = mine.iter().zip(&theirs).map(|(a, b)| delta_e2000(lab(*a), lab(*b))).collect();
                errors.sort_by(f64::total_cmp);
                errors[errors.len() / 2]
            };
            println!(
                "{name:<16} median ΔE00 from the camera's rendering: {:.2} as Laika renders it, {:.2} with the camera's profile · fit {fit_time:?}, decode {:?}",
                against(&ours),
                against(&matched),
                started.elapsed() - fit_time
            );
            if let Ok(out) = std::env::var("PROFILE_OUT") {
                let (w, h) = (ours.width, ours.height);
                let camera = image::imageops::resize(
                    &image::RgbImage::from_raw(reference.width, reference.height, reference.rgb.clone()).unwrap(),
                    w,
                    h,
                    image::imageops::FilterType::Triangle,
                );
                let mut sheet = image::RgbImage::new(w * 3 + 20, h);
                for (i, part) in [image::RgbImage::from_raw(w, h, rgb(&ours)).unwrap(), camera, image::RgbImage::from_raw(w, h, rgb(&matched)).unwrap()].iter().enumerate() {
                    image::imageops::replace(&mut sheet, part, (i as u32 * (w + 10)) as i64, 0);
                }
                sheet.save(format!("{out}/{}-ours-camera-matched.jpg", name.replace('.', "-"))).unwrap();
            }
        }
    }

    /// A camera rendering made from ours by a known curve and a known shift of colour is
    /// found again: the fitted look brings ours to within a level or two of it.
    #[test]
    fn a_camera_rendering_is_matched() {
        let (w, h) = (240usize, 160usize);
        // A scene with every brightness and a spread of colours.
        let mut ours = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let base = 0.06 + 0.86 * u;
                let tilt = (v * 6.3).sin() * 0.12;
                ours.extend([base + tilt, base, base - tilt * 0.8].map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8));
            }
        }
        // The camera: more contrast, a warmer and richer rendering.
        let camera = |v: [f32; 3]| -> [f32; 3] {
            let l = luma(v);
            let curved = l * l * (3.0 - 2.0 * l) * 0.6 + l * 0.4;
            let toned = v.map(|c| c * curved / l.max(1e-3));
            [toned[0] * 1.08 - toned[1] * 0.04, toned[1] * 1.02 - toned[2] * 0.02, toned[2] * 0.9 + toned[1] * 0.04]
        };
        let theirs: Vec<u8> = ours
            .chunks_exact(3)
            .flat_map(|p| camera([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
            .collect();
        let source = SourceImage { width: w as u32, height: h as u32, rgb: ours.clone(), linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let reference = Reference { width: w as u32, height: h as u32, rgb: theirs.clone() };
        let look = fit_camera(&source, &reference).expect("a fit");
        let (mut before, mut after) = (0.0f32, 0.0f32);
        for (o, t) in ours.chunks_exact(3).zip(theirs.chunks_exact(3)).step_by(7) {
            let v = [o[0] as f32 / 255.0, o[1] as f32 / 255.0, o[2] as f32 / 255.0];
            let fitted = look.apply(v, 1.0);
            for c in 0..3 {
                before += (o[c] as f32 - t[c] as f32).abs();
                after += (fitted[c] * 255.0 - t[c] as f32).abs();
            }
        }
        assert!(after < before * 0.25, "{after} against {before}");
        // The same picture is its own match: no look worth having.
        assert!(fit_camera(&source, &Reference { width: w as u32, height: h as u32, rgb: ours }).is_none());
        // A camera JPEG cropped to another shape can't be compared.
        assert!(fit_camera(&source, &Reference { width: 160, height: 160, rgb: vec![128; 160 * 160 * 3] }).is_none());
    }
}
