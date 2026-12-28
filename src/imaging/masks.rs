//! Local adjustments (L26, L27): masks that say where on the photo an edit applies, and how
//! much.
//!
//! A photo has a list of [`Mask`]s. Each is built from [`Component`]s (a linear gradient, a
//! radial gradient, brush strokes, something found in the photo, or a range of its
//! brightness, colour or depth) joined by Add, Subtract and Intersect, and carries its
//! own [`Adjust`]: fourteen local sliders. This file is the data, the weight of a mask at a
//! point ([`Field`]), and how masks are kept; the develop pipeline (`develop.rs`) is where the
//! weights change pixels.
//!
//! **Where things are.** Positions are fractions of the *source* image: the photo as decoded
//! and turned upright, before lens corrections, transform, straighten and crop. `x` is a
//! fraction of its width and `y` of its height, so a mask stays on the same part of the
//! picture whatever the geometry does afterwards. Lengths (a radial's two radii, a brush's
//! radius) are fractions of the image **width**, the vertical ones too, so a circle is a
//! circle: a point's offset from a centre, in width units, is
//! `(dx, dy) = (x − cx, (y − cy) / aspect)`, with `aspect` the width over the height and `y`
//! pointing down as in the image.
//!
//! - **Linear:** full weight at `from` and behind it, none at `to` and beyond, a smooth step
//!   between, measured along the line from `from` to `to` in width units.
//! - **Radial:** an ellipse. Its own axes are `u = dx·cos(angle) + dy·sin(angle)` and
//!   `v = −dx·sin(angle) + dy·cos(angle)`, and a point is inside when
//!   `(u / radius[0])² + (v / radius[1])² ≤ 1`. A positive angle (degrees) therefore turns the
//!   first axis from +x towards +y, clockwise on screen, and the end of the first radius is at
//!   `centre + radius[0]·(cos, sin·aspect)` in image fractions. The weight is full inside and
//!   falls to nothing at the edge over the outer `feather` share of the radius: 0 is a hard
//!   edge, 1 falls all the way from the centre.
//! - **Brush:** each [`Dab`] is a disc of its stroke's `radius` with a soft edge over the outer
//!   `feather` share. A dab moves the coverage under it towards the stroke's `density` by
//!   `flow` times its falloff (`c += (density − c) · flow · falloff`, and nothing where the
//!   coverage is already above the density), so strokes build up to the density and no
//!   further; an erasing stroke moves it towards nothing the same way. A dab with `like`
//!   (auto mask) only paints where the photo is close in colour to `like`, so brushing along
//!   an edge doesn't spill across it: its falloff is multiplied by 1 where the photo's sRGB
//!   colour is within 28 of `like` (the distance between the two colours, channels 0 to
//!   255), by 0 beyond 56, with a smooth step between.
//!
//! - **Found things** ([`Shape::Detected`]: the subject, the sky, a person's hair) are
//!   coverage maps made elsewhere ([`super::detect`]) and handed to [`put_map`]. The weight
//!   is the map read between its pixels; a component whose thing hasn't been found yet (no
//!   map) weighs nothing.
//! - **Ranges** ([`Shape::Range`]) pick pixels by what they are. *Luminance*: the photo's
//!   own brightness (Rec. 709 luma of its sRGB values, 0 to 1) between two ends, falling
//!   off over the feather beyond each, in brightness and not in space. *Colour*: how near
//!   the photo's colour is to a given one, in Oklab with lightness counting 0.3 as much as
//!   hue and strength (`√((0.3·ΔL)² + Δa² + Δb²)`); a tolerance `t` takes colours within
//!   `0.15·t + 0.5·t²` in full and none beyond half as far again and 0.02, so 0 is that
//!   colour only, 0.1 a narrow band of one hue, 0.5 a broad family and 1 everything.
//!   *Depth*: a band of a depth map (0 nearest, 1 farthest) with the same kind of feather.
//!   Brightness and colour are read from the photo brought to the size of a brush's map,
//!   so the preview, the tiles and the export pick the same pixels; without the photo they
//!   weigh nothing.
//!
//! A component's weight is its shape's, turned over if it is inverted. A mask's weight starts
//! at nothing and takes its components in order: Add gives `1 − (1 − m)(1 − c)`, Subtract
//! `m · (1 − c)`, Intersect `m · c`; then the mask's own invert.
//!
//! **Brush strokes are drawn once.** A component's strokes are painted, in order, into a
//! coverage map of the whole image (long edge [`RASTER_EDGE`] pixels, a float a pixel) and
//! every develop reads that map with bilinear sampling, so a pixel costs the same however
//! many strokes there are, and the preview, the zoom tiles and the export read the very same
//! map. For auto mask the photo is brought to the map's size by averaging, so the preview
//! and the full-size file give nearly the same guide. The maps are kept process-wide (the
//! last eight used) by a hash of their strokes, the map's size and, when a stroke has auto
//! mask dabs, the photo they were painted on. While a stroke is being painted it grows on
//! every pointer move: the map of all the strokes but the last is kept too, and so is the
//! last stroke as far as it had got, so only its new dabs are painted.
//!
//! **How masks are kept.** `Settings` is copied and compared all over the app, and masks are
//! as long as their brush strokes, so `Settings` holds a [`MaskSet`]: a handle, the hash of
//! the masks' content, into a table of every set the app has seen. Equal masks give equal
//! handles, so comparing settings still compares edits. A set is put in its canonical form as
//! it goes in ([`Masks::canonical`]): dab positions are kept to 1/65535 of the image, which is
//! also how they are stored, so what is read back from a catalog is exactly what was saved.
//!
//! **Coverage maps are kept apart from the masks.** A found thing's map (and a depth map) is
//! a few hundred thousand bytes, so a mask names it by a [`MapId`], the hash of its content,
//! and the map lives in a store of its own: packed (as a greyscale PNG) for every map put in
//! this run, unpacked for the sixteen used last. The catalog writes the maps a run has put
//! when it is next saved and reads one back when a mask asks for a map that isn't in memory
//! (see `db.rs`). The store also remembers what has been found in which source
//! ([`known_map`], [`learn_map`], [`forget_map`]), so nothing is looked for twice, in this
//! run or a later one. Nothing is thrown away yet: a map no mask uses any more stays in
//! memory for the run, and in the catalog for good.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

use super::SourceImage;
use super::detect::{Detect, Map};

/// What a mask can change where it applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Local {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Whites,
    Blacks,
    Temp,
    Tint,
    Texture,
    Clarity,
    Dehaze,
    Saturation,
    Sharpness,
    Noise,
}

impl Local {
    pub const ALL: [Local; 14] = [
        Local::Exposure,
        Local::Contrast,
        Local::Highlights,
        Local::Shadows,
        Local::Whites,
        Local::Blacks,
        Local::Temp,
        Local::Tint,
        Local::Texture,
        Local::Clarity,
        Local::Dehaze,
        Local::Saturation,
        Local::Sharpness,
        Local::Noise,
    ];

    /// The stable name used when masks are stored.
    pub fn id(self) -> &'static str {
        match self {
            Local::Exposure => "exposure",
            Local::Contrast => "contrast",
            Local::Highlights => "highlights",
            Local::Shadows => "shadows",
            Local::Whites => "whites",
            Local::Blacks => "blacks",
            Local::Temp => "temp",
            Local::Tint => "tint",
            Local::Texture => "texture",
            Local::Clarity => "clarity",
            Local::Dehaze => "dehaze",
            Local::Saturation => "saturation",
            Local::Sharpness => "sharpness",
            Local::Noise => "noise",
        }
    }

    pub fn from_id(id: &str) -> Option<Local> {
        Local::ALL.into_iter().find(|local| local.id() == id)
    }

    /// The slider label.
    pub fn label(self) -> &'static str {
        match self {
            Local::Exposure => "Exposure",
            Local::Contrast => "Contrast",
            Local::Highlights => "Highlights",
            Local::Shadows => "Shadows",
            Local::Whites => "Whites",
            Local::Blacks => "Blacks",
            Local::Temp => "Temp",
            Local::Tint => "Tint",
            Local::Texture => "Texture",
            Local::Clarity => "Clarity",
            Local::Dehaze => "Dehaze",
            Local::Saturation => "Saturation",
            Local::Sharpness => "Sharpness",
            Local::Noise => "Noise",
        }
    }

    /// The slider's least and greatest values and its step.
    pub fn range(self) -> (f32, f32, f32) {
        match self {
            Local::Exposure => (-4.0, 4.0, 0.01),
            Local::Noise => (0.0, 100.0, 1.0),
            _ => (-100.0, 100.0, 1.0),
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// One mask's local adjustments; all zero does nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjust {
    amount: u8,
    values: [f32; 14],
    pub(crate) point_colours: super::point_colour::PointColours,
}

impl Default for Adjust {
    fn default() -> Self {
        Self { amount: 100, values: [0.0; 14], point_colours: Default::default() }
    }
}

impl Adjust {
    pub fn amount(&self) -> u8 {
        self.amount
    }

    pub fn set_amount(&mut self, percent: f32) {
        self.amount = percent.round().clamp(0.0, 200.0) as u8;
    }

    pub(crate) fn strength(&self) -> f32 {
        f32::from(self.amount) / 100.0
    }

    pub fn get(&self, l: Local) -> f32 {
        self.values[l.index()]
    }

    /// Set one adjustment, held to its slider's range.
    pub fn set(&mut self, l: Local, v: f32) {
        let (min, max, _) = l.range();
        self.values[l.index()] = tidy(v).clamp(min, max);
    }

    /// The same adjustments with these set.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with(mut self, values: &[(Local, f32)]) -> Adjust {
        for &(l, v) in values {
            self.set(l, v);
        }
        self
    }

    pub fn sliders_are_zero(&self) -> bool {
        self.values.iter().all(|&v| v == 0.0)
    }

    pub fn is_zero(&self) -> bool {
        self.amount == 100 && self.sliders_are_zero() && self.point_colours.is_empty()
    }
}

/// How a component joins the ones before it in its mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Add,
    Subtract,
    Intersect,
}

impl Blend {
    pub const ALL: [Blend; 3] = [Blend::Add, Blend::Subtract, Blend::Intersect];

    pub fn id(self) -> &'static str {
        match self {
            Blend::Add => "add",
            Blend::Subtract => "subtract",
            Blend::Intersect => "intersect",
        }
    }

    pub fn from_id(id: &str) -> Option<Blend> {
        Blend::ALL.into_iter().find(|blend| blend.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Blend::Add => "Add",
            Blend::Subtract => "Subtract",
            Blend::Intersect => "Intersect",
        }
    }
}

/// One touch of the brush.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dab {
    pub x: f32,
    pub y: f32,
    /// Auto mask: paint only pixels like this colour (the source's colour under the brush centre).
    pub like: Option<[u8; 3]>,
}

/// One drag of the brush: its dabs share a size, a softness and a strength.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// The brush's radius, as a fraction of the image width.
    pub radius: f32,
    /// The share of the radius the soft edge takes, 0 to 1.
    pub feather: f32,
    /// How much of the way to `density` one dab goes at its centre, 0 to 1.
    pub flow: f32,
    /// The most coverage the stroke builds up to, 0 to 1.
    pub density: f32,
    /// Take coverage away instead of adding it.
    pub erase: bool,
    pub dabs: Vec<Dab>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Full effect at `from` and behind it, none at `to` and beyond, a smooth fall between.
    Linear { from: [f32; 2], to: [f32; 2] },
    /// An ellipse: full inside, falling to nothing at its edge over the outer `feather` share of its radius.
    Radial { centre: [f32; 2], radius: [f32; 2], angle: f32, feather: f32 },
    Brush { strokes: Vec<Arc<Stroke>> },
    /// Something found in the photo. `map` is where it is, once it has been found for the
    /// photo `of` (the source's stamp: whatever the app gives, only stored and compared
    /// here). Without a map it weighs nothing.
    Detected { what: Detect, map: Option<MapId>, of: String },
    /// A range of the photo's own brightness or colour, or of its depth map (`map`, needed
    /// only for [`Range::Depth`]; a depth range without one weighs nothing). `of` as above.
    Range { range: Range, map: Option<MapId>, of: String },
}

/// A stored coverage map, by a hash of its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MapId(u64);

impl MapId {
    /// The id as it is written in stored masks: sixteen hex digits.
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    /// The id a stored name stands for. (Whether such a map is to be had is [`map`]'s to say.)
    pub fn from_hex(id: &str) -> Option<MapId> {
        u64::from_str_radix(id, 16).ok().map(MapId)
    }
}

/// A part of the photo picked out by what its pixels are, not where they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    /// Pixels whose brightness (of the source, 0..1 in display terms) is between `low` and
    /// `high`, falling off over `feather` (0..1, in brightness) on both sides.
    Luminance { low: f32, high: f32, feather: f32 },
    /// Pixels whose source colour is like `like`: `tolerance` 0 is that colour only, 1 is everything.
    Colour { like: [u8; 3], tolerance: f32 },
    /// Pixels whose depth (0 nearest, 1 farthest, from the component's depth map) is between
    /// `near` and `far`, falling off over `feather`.
    Depth { near: f32, far: f32, feather: f32 },
}

impl Range {
    /// The stable name used when masks are stored.
    pub fn kind(&self) -> &'static str {
        match self {
            Range::Luminance { .. } => "luminance",
            Range::Colour { .. } => "colour",
            Range::Depth { .. } => "depth",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Range::Luminance { .. } => "Luminance range",
            Range::Colour { .. } => "Colour range",
            Range::Depth { .. } => "Depth range",
        }
    }

    /// The range with its shares held to 0..1.
    fn canonical(self) -> Range {
        match self {
            Range::Luminance { low, high, feather } => Range::Luminance { low: share(low), high: share(high), feather: share(feather) },
            Range::Colour { like, tolerance } => Range::Colour { like, tolerance: share(tolerance) },
            Range::Depth { near, far, feather } => Range::Depth { near: share(near), far: share(far), feather: share(feather) },
        }
    }

    fn hash(&self, hash: &mut Fnv) {
        match *self {
            Range::Luminance { low, high, feather } => {
                hash.bytes(&[0]);
                for v in [low, high, feather] {
                    hash.real(v);
                }
            }
            Range::Colour { like, tolerance } => {
                hash.bytes(&[1, like[0], like[1], like[2]]);
                hash.real(tolerance);
            }
            Range::Depth { near, far, feather } => {
                hash.bytes(&[2]);
                for v in [near, far, feather] {
                    hash.real(v);
                }
            }
        }
    }
}

/// How much of a band from `low` to `high` a value is in: all of it inside, falling to
/// nothing over `feather` beyond either end.
#[inline]
fn band(v: f32, low: f32, high: f32, feather: f32) -> f32 {
    let side = |beyond: f32| if beyond <= 0.0 { 1.0 } else if feather <= 0.0 { 0.0 } else { smooth(1.0 - beyond / feather) };
    side(low - v).min(side(v - high))
}

impl Shape {
    /// The stable name used when masks are stored.
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Linear { .. } => "linear",
            Shape::Radial { .. } => "radial",
            Shape::Brush { .. } => "brush",
            Shape::Detected { .. } => "detected",
            Shape::Range { .. } => "range",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Shape::Linear { .. } => "Linear gradient",
            Shape::Radial { .. } => "Radial gradient",
            Shape::Brush { .. } => "Brush",
            Shape::Detected { what, .. } => what.label(),
            Shape::Range { range, .. } => range.label(),
        }
    }
}

/// One shape in a mask, and how it joins the shapes before it.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub shape: Shape,
    pub blend: Blend,
    pub invert: bool,
}

/// A mask: where (its components, in order) and what (its adjustments).
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub name: String,
    pub(crate) preset: Option<String>,
    /// Off: the mask changes nothing, but stays in the list (and can still be shown).
    pub on: bool,
    pub invert: bool,
    pub components: Vec<Component>,
    pub adjust: Adjust,
}

/// A photo's masks, in the order the panel lists them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Masks {
    pub masks: Vec<Mask>,
}

/// Dab positions are kept in steps of one part in this many of the image.
const GRID: f32 = 65535.0;

/// A number that can be stored and compared: finite, and never negative zero.
fn tidy(v: f32) -> f32 {
    if v.is_finite() { v + 0.0 } else { 0.0 }
}

/// A share: `tidy`, from 0 to 1.
fn share(v: f32) -> f32 {
    tidy(v).clamp(0.0, 1.0)
}

/// A dab coordinate on the grid it is stored on. Dabs may sit a little outside the image.
fn snapped(v: f32) -> f32 {
    (tidy(v).clamp(-1.0, 2.0) * GRID).round() / GRID + 0.0
}

impl Stroke {
    /// The stroke as it is kept: see [`Masks::canonical`].
    fn canonical(stroke: &Arc<Stroke>) -> Arc<Stroke> {
        let s = &**stroke;
        let same = |a: f32, b: f32| a.to_bits() == b.to_bits();
        let fine = same(s.radius, tidy(s.radius).max(0.0))
            && same(s.feather, share(s.feather))
            && same(s.flow, share(s.flow))
            && same(s.density, share(s.density))
            && s.dabs.iter().all(|dab| same(dab.x, snapped(dab.x)) && same(dab.y, snapped(dab.y)));
        if fine {
            return stroke.clone();
        }
        Arc::new(Stroke {
            radius: tidy(s.radius).max(0.0),
            feather: share(s.feather),
            flow: share(s.flow),
            density: share(s.density),
            erase: s.erase,
            dabs: s.dabs.iter().map(|dab| Dab { x: snapped(dab.x), y: snapped(dab.y), like: dab.like }).collect(),
        })
    }

    fn hash(&self) -> u64 {
        let mut hash = Fnv(self.brush_hash());
        hash.word(self.dabs.len() as u64);
        hash.word(self.dabs_hash(self.dabs.len()));
        hash.0
    }

    /// A hash of the brush the stroke was painted with: everything but its dabs.
    fn brush_hash(&self) -> u64 {
        let mut hash = Fnv::new();
        for v in [self.radius, self.feather, self.flow, self.density] {
            hash.real(v);
        }
        hash.bytes(&[self.erase as u8]);
        hash.0
    }

    /// A hash of the first `count` dabs.
    fn dabs_hash(&self, count: usize) -> u64 {
        let mut hash = Fnv::new();
        for dab in &self.dabs[..count] {
            hash.real(dab.x);
            hash.real(dab.y);
            match dab.like {
                Some(colour) => hash.bytes(&[1, colour[0], colour[1], colour[2]]),
                None => hash.bytes(&[0]),
            }
        }
        hash.0
    }

    fn auto(&self) -> bool {
        self.dabs.iter().any(|dab| dab.like.is_some())
    }
}

impl Masks {
    pub fn is_empty(&self) -> bool {
        self.masks.is_empty()
    }

    /// The masks as they are kept and stored: every number finite, shares held to 0..1, and
    /// dab positions on a grid of 1/65535 of the image. [`MaskSet::of`] does this, so what
    /// [`MaskSet::get`] gives back can differ from what went in by that much.
    pub fn canonical(mut self) -> Masks {
        for mask in &mut self.masks {
            for component in &mut mask.components {
                match &mut component.shape {
                    Shape::Linear { from, to } => {
                        *from = from.map(tidy);
                        *to = to.map(tidy);
                    }
                    Shape::Radial { centre, radius, angle, feather } => {
                        *centre = centre.map(tidy);
                        *radius = radius.map(|r| tidy(r).max(0.0));
                        *angle = tidy(*angle);
                        *feather = share(*feather);
                    }
                    Shape::Brush { strokes } => {
                        for stroke in strokes {
                            *stroke = Stroke::canonical(stroke);
                        }
                    }
                    // An object's box is kept as finely as its key says it.
                    Shape::Detected { what, .. } => *what = Detect::from_key(&what.key()).unwrap_or(*what),
                    Shape::Range { range, .. } => *range = range.canonical(),
                }
            }
        }
        self
    }

    /// The coverage maps these masks refer to.
    pub fn maps(&self) -> Vec<MapId> {
        let shapes = self.masks.iter().flat_map(|mask| &mask.components).map(|component| &component.shape);
        shapes.filter_map(|shape| if let Shape::Detected { map, .. } | Shape::Range { map, .. } = shape { *map } else { None }).collect()
    }

    /// A hash of the content, the same in every run of the app.
    fn hash(&self) -> u64 {
        let mut hash = Fnv::new();
        hash.word(self.masks.len() as u64);
        for mask in &self.masks {
            hash.word(mask.name.len() as u64);
            hash.bytes(mask.name.as_bytes());
            hash.bytes(&[mask.on as u8, mask.invert as u8]);
            for v in mask.adjust.values {
                hash.real(v);
            }
            if !mask.adjust.point_colours.is_empty() {
                // Discriminator before the component count. Existing mask IDs stay stable.
                hash.word(u64::MAX);
                let swatches = mask.adjust.point_colours.get();
                hash.word(swatches.len() as u64);
                for swatch in swatches.iter() {
                    for value in swatch.numbers().into_iter().chain([swatch.variance]) {
                        hash.real(value + 0.0);
                    }
                }
            }
            if mask.adjust.amount != 100 {
                hash.word(u64::MAX - 1);
                hash.bytes(&[mask.adjust.amount]);
            }
            if let Some(preset) = &mask.preset {
                hash.word(u64::MAX - 2);
                hash.word(preset.len() as u64);
                hash.bytes(preset.as_bytes());
            }
            hash.word(mask.components.len() as u64);
            for component in &mask.components {
                hash.bytes(&[component.blend as u8, component.invert as u8]);
                match &component.shape {
                    Shape::Linear { from, to } => {
                        hash.bytes(&[0]);
                        for v in [from[0], from[1], to[0], to[1]] {
                            hash.real(v);
                        }
                    }
                    Shape::Radial { centre, radius, angle, feather } => {
                        hash.bytes(&[1]);
                        for v in [centre[0], centre[1], radius[0], radius[1], *angle, *feather] {
                            hash.real(v);
                        }
                    }
                    Shape::Brush { strokes } => {
                        hash.bytes(&[2]);
                        hash.word(strokes.len() as u64);
                        for stroke in strokes {
                            hash.word(stroke.hash());
                        }
                    }
                    Shape::Detected { what, map, of } => {
                        hash.bytes(&[3]);
                        hash.text(&what.key());
                        hash.map(*map);
                        hash.text(of);
                    }
                    Shape::Range { range, map, of } => {
                        hash.bytes(&[4]);
                        range.hash(&mut hash);
                        hash.map(*map);
                        hash.text(of);
                    }
                }
            }
        }
        hash.0
    }

    /// The masks as JSON that stands on its own (brush strokes written in place). Positions
    /// and shares are written as they are; dabs as whole steps of 1/65535. The catalog
    /// stores masks another way ([`stored`]); this is for anything else that wants them as text.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_json(&self) -> Value {
        json!({ "masks": self.masks.iter().map(|mask| mask_to_json(mask, &mut |stroke| stroke_to_json(stroke))).collect::<Vec<_>>() })
    }

    /// Read what [`Masks::to_json`] wrote. Anything malformed is dropped, never a panic.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_json(v: &Value) -> Masks {
        masks_from_json(v.get("masks").unwrap_or(v), &|stroke| stroke_from_json(stroke).map(Arc::new))
    }
}

/// FNV-1a, 64 bits.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn word(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    fn real(&mut self, v: f32) {
        self.bytes(&v.to_bits().to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.word(text.len() as u64);
        self.bytes(text.as_bytes());
    }

    fn map(&mut self, map: Option<MapId>) {
        match map {
            Some(id) => {
                self.bytes(&[1]);
                self.word(id.0);
            }
            None => self.bytes(&[0]),
        }
    }
}

// ---------------------------------------------------------------------------------------
// JSON

/// A JSON object's fields.
type Fields = serde_json::Map<String, Value>;

/// A number as JSON, written as shortly as reads back to the same `f32`.
fn number(v: f32) -> Value {
    format!("{v}").parse::<f64>().map_or(Value::Null, Value::from)
}

fn real(v: Option<&Value>) -> Option<f32> {
    v.and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite())
}

fn pair(v: Option<&Value>) -> Option<[f32; 2]> {
    let v = v?.as_array()?;
    (v.len() == 2).then_some(())?;
    Some([real(v.first())?, real(v.get(1))?])
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The coverage map a stored component names, if it names one.
fn map_id(v: &Value) -> Option<MapId> {
    v.get("map").and_then(Value::as_str).and_then(MapId::from_hex)
}

fn stroke_to_json(stroke: &Stroke) -> Value {
    let mut map = Fields::new();
    map.insert("radius".into(), number(stroke.radius));
    map.insert("feather".into(), number(stroke.feather));
    map.insert("flow".into(), number(stroke.flow));
    map.insert("density".into(), number(stroke.density));
    if stroke.erase {
        map.insert("erase".into(), json!(true));
    }
    // x, y, x, y: whole steps of the grid.
    let step = |v: f32| (v * GRID).round() as i64;
    map.insert("dabs".into(), Value::Array(stroke.dabs.iter().flat_map(|dab| [json!(step(dab.x)), json!(step(dab.y))]).collect()));
    if stroke.auto() {
        // One number a dab: the colour as 0xRRGGBB, or -1 for a dab without auto mask.
        let colour = |dab: &Dab| dab.like.map_or(-1, |c| (c[0] as i64) << 16 | (c[1] as i64) << 8 | c[2] as i64);
        map.insert("like".into(), Value::Array(stroke.dabs.iter().map(|dab| json!(colour(dab))).collect()));
    }
    Value::Object(map)
}

fn stroke_from_json(v: &Value) -> Option<Stroke> {
    let places = v.get("dabs")?.as_array()?;
    let like = v.get("like").and_then(Value::as_array);
    let at = |v: &Value| v.as_f64().filter(|v| v.is_finite()).map(|v| (v.clamp(-GRID as f64, 2.0 * GRID as f64) as f32).round() / GRID + 0.0);
    let dabs = places
        .chunks_exact(2)
        .enumerate()
        .filter_map(|(i, place)| {
            let colour = like.and_then(|like| like.get(i)).and_then(Value::as_i64).filter(|c| (0..=0xff_ffff).contains(c));
            Some(Dab { x: at(&place[0])?, y: at(&place[1])?, like: colour.map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]) })
        })
        .collect();
    Some(Stroke {
        radius: real(v.get("radius"))?.max(0.0),
        feather: share(real(v.get("feather")).unwrap_or(0.0)),
        flow: share(real(v.get("flow")).unwrap_or(1.0)),
        density: share(real(v.get("density")).unwrap_or(1.0)),
        erase: v.get("erase").and_then(Value::as_bool).unwrap_or(false),
        dabs,
    })
}

/// One mask as JSON. `stroke` says how a brush stroke is written: in place, or by reference.
fn mask_to_json(mask: &Mask, stroke: &mut dyn FnMut(&Arc<Stroke>) -> Value) -> Value {
    let mut map = Fields::new();
    map.insert("name".into(), json!(mask.name));
    if let Some(preset) = &mask.preset {
        map.insert("preset".into(), json!(preset));
    }
    if !mask.on {
        map.insert("off".into(), json!(true));
    }
    if mask.invert {
        map.insert("invert".into(), json!(true));
    }
    if mask.adjust.amount != 100 {
        map.insert("amount".into(), json!(mask.adjust.amount));
    }
    let adjust: Fields = Local::ALL.into_iter().filter(|&l| mask.adjust.get(l) != 0.0).map(|l| (l.id().to_string(), number(mask.adjust.get(l)))).collect();
    if !adjust.is_empty() {
        map.insert("adjust".into(), Value::Object(adjust));
    }
    if !mask.adjust.point_colours.is_empty() {
        map.insert("point_colours".into(), mask.adjust.point_colours.to_json());
    }
    let components = mask.components.iter().map(|component| {
        let mut map = Fields::new();
        map.insert("kind".into(), json!(component.shape.kind()));
        if component.blend != Blend::Add {
            map.insert("blend".into(), json!(component.blend.id()));
        }
        if component.invert {
            map.insert("invert".into(), json!(true));
        }
        let two = |v: &[f32; 2]| json!([number(v[0]), number(v[1])]);
        match &component.shape {
            Shape::Linear { from, to } => {
                map.insert("from".into(), two(from));
                map.insert("to".into(), two(to));
            }
            Shape::Radial { centre, radius, angle, feather } => {
                map.insert("centre".into(), two(centre));
                map.insert("radius".into(), two(radius));
                map.insert("angle".into(), number(*angle));
                map.insert("feather".into(), number(*feather));
            }
            Shape::Brush { strokes } => {
                map.insert("strokes".into(), Value::Array(strokes.iter().map(&mut *stroke).collect()));
            }
            Shape::Detected { what, .. } => {
                map.insert("what".into(), json!(what.key()));
            }
            Shape::Range { range, .. } => {
                map.insert("range".into(), json!(range.kind()));
                match *range {
                    Range::Luminance { low, high, feather } => {
                        map.insert("low".into(), number(low));
                        map.insert("high".into(), number(high));
                        map.insert("feather".into(), number(feather));
                    }
                    Range::Colour { like, tolerance } => {
                        map.insert("like".into(), json!(like));
                        map.insert("tolerance".into(), number(tolerance));
                    }
                    Range::Depth { near, far, feather } => {
                        map.insert("near".into(), number(near));
                        map.insert("far".into(), number(far));
                        map.insert("feather".into(), number(feather));
                    }
                }
            }
        }
        // A coverage map is named by its id; the map itself is kept by the catalog.
        if let Shape::Detected { map: id, of, .. } | Shape::Range { map: id, of, .. } = &component.shape {
            if let Some(id) = id {
                map.insert("map".into(), json!(id.to_hex()));
            }
            if !of.is_empty() {
                map.insert("of".into(), json!(of));
            }
        }
        Value::Object(map)
    });
    map.insert("components".into(), Value::Array(components.collect()));
    Value::Object(map)
}

/// A list of masks from JSON. `stroke` reads a brush stroke as it was written.
fn masks_from_json(v: &Value, stroke: &dyn Fn(&Value) -> Option<Arc<Stroke>>) -> Masks {
    let component = |v: &Value| {
        let shape = match v.get("kind")?.as_str()? {
            "linear" => Shape::Linear { from: pair(v.get("from"))?, to: pair(v.get("to"))? },
            "radial" => Shape::Radial {
                centre: pair(v.get("centre"))?,
                radius: pair(v.get("radius"))?,
                angle: real(v.get("angle")).unwrap_or(0.0),
                feather: real(v.get("feather")).unwrap_or(0.0),
            },
            "brush" => Shape::Brush { strokes: v.get("strokes")?.as_array()?.iter().filter_map(stroke).collect() },
            "detected" => Shape::Detected { what: Detect::from_key(v.get("what")?.as_str()?)?, map: map_id(v), of: text(v.get("of")) },
            "range" => {
                let range = match v.get("range")?.as_str()? {
                    "luminance" => Range::Luminance { low: real(v.get("low"))?, high: real(v.get("high"))?, feather: real(v.get("feather")).unwrap_or(0.0) },
                    "colour" => {
                        let like = v.get("like")?.as_array()?;
                        (like.len() == 3).then_some(())?;
                        let channel = |i: usize| like[i].as_u64().filter(|&c| c <= 255).map(|c| c as u8);
                        Range::Colour { like: [channel(0)?, channel(1)?, channel(2)?], tolerance: real(v.get("tolerance"))? }
                    }
                    "depth" => Range::Depth { near: real(v.get("near"))?, far: real(v.get("far"))?, feather: real(v.get("feather")).unwrap_or(0.0) },
                    _ => return None,
                };
                Shape::Range { range, map: map_id(v), of: text(v.get("of")) }
            }
            _ => return None,
        };
        let blend = match v.get("blend") {
            Some(blend) => Blend::from_id(blend.as_str()?)?,
            None => Blend::Add,
        };
        Some(Component { shape, blend, invert: v.get("invert").and_then(Value::as_bool).unwrap_or(false) })
    };
    let mask = |v: &Value| {
        let map = v.as_object()?;
        let mut adjust = Adjust::default();
        if let Some(amount) = real(map.get("amount")) {
            adjust.set_amount(amount);
        }
        for (id, value) in map.get("adjust").and_then(Value::as_object).into_iter().flatten() {
            if let (Some(local), Some(value)) = (Local::from_id(id), real(Some(value))) {
                adjust.set(local, value);
            }
        }
        adjust.point_colours = super::point_colour::PointColours::from_json(&v["point_colours"]);
        Some(Mask {
            preset: map.get("preset").and_then(Value::as_str).map(str::to_string),
            name: map.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            on: !map.get("off").and_then(Value::as_bool).unwrap_or(false),
            invert: map.get("invert").and_then(Value::as_bool).unwrap_or(false),
            components: map.get("components").and_then(Value::as_array).into_iter().flatten().filter_map(component).collect(),
            adjust,
        })
    };
    Masks { masks: v.as_array().into_iter().flatten().filter_map(mask).collect() }.canonical()
}

/// What a photo's row keeps so that the mask sets its settings, history and snapshots refer
/// to can be found again: every set once, by its id, and every brush stroke once, the sets
/// referring to strokes by their place in the list. `None` when there is nothing to keep.
///
/// ```json
/// { "strokes": [ { "radius": 0.05, "feather": 0.5, "flow": 1, "density": 1, "dabs": [x, y, x, y] } ],
///   "sets": { "9f3a…": [ { "name": "Sky", "adjust": { "exposure": -1 },
///                           "components": [ { "kind": "brush", "strokes": [0] } ] } ] } }
/// ```
pub fn stored(sets: impl IntoIterator<Item = MaskSet>) -> Option<Value> {
    let mut strokes: Vec<Value> = Vec::new();
    // A stroke's place in the list, by its address (history steps share their strokes) and
    // by its content.
    let (mut by_address, mut by_content) = (HashMap::<*const Stroke, usize>::new(), HashMap::<u64, usize>::new());
    let mut out = BTreeMap::new();
    for set in sets {
        if set.is_none() || out.contains_key(&set.0) {
            continue;
        }
        let masks = set.get();
        if masks.is_empty() {
            // A transient set that was let go: there is nothing left to keep.
            continue;
        }
        let list: Vec<Value> = masks
            .masks
            .iter()
            .map(|mask| {
                mask_to_json(mask, &mut |stroke| {
                    let place = *by_address.entry(Arc::as_ptr(stroke)).or_insert_with(|| {
                        *by_content.entry(stroke.hash()).or_insert_with(|| {
                            strokes.push(stroke_to_json(stroke));
                            strokes.len() - 1
                        })
                    });
                    json!(place)
                })
            })
            .collect();
        out.insert(set.0, Value::Array(list));
    }
    if out.is_empty() {
        return None;
    }
    let sets: Fields = out.into_iter().map(|(id, list)| (format!("{id:016x}"), list)).collect();
    Some(json!({ "strokes": strokes, "sets": sets }))
}

/// Take in what [`stored`] wrote, so the ids in the row's settings resolve
/// ([`MaskSet::from_hex`]). Anything malformed is dropped.
pub fn restore(v: &Value) {
    let strokes: Vec<Option<Arc<Stroke>>> =
        v.get("strokes").and_then(Value::as_array).into_iter().flatten().map(|stroke| stroke_from_json(stroke).map(|s| Stroke::canonical(&Arc::new(s)))).collect();
    let stroke = |v: &Value| strokes.get(v.as_u64()? as usize)?.clone();
    for (id, list) in v.get("sets").and_then(Value::as_object).into_iter().flatten() {
        let set = MaskSet::of(masks_from_json(list, &stroke));
        // Should this build ever hash a set differently from the one that wrote it, the id
        // the settings use still leads to it.
        if let Ok(id) = u64::from_str_radix(id, 16)
            && id != set.0
            && id != 0
            && !set.is_none()
        {
            table().lock().unwrap_or_else(|e| e.into_inner()).renamed.insert(id, set.0);
        }
    }
}

// ---------------------------------------------------------------------------------------
// The table of sets

/// A handle to an interned [`Masks`]. `NONE` (the default) is "no masks".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct MaskSet(u64);

#[derive(Default)]
struct Table {
    /// Every set, and whether it is kept for good.
    sets: HashMap<u64, (Arc<Masks>, bool)>,
    /// The transient sets, oldest first.
    recent: VecDeque<u64>,
    /// Ids read from a catalog that this build hashes differently.
    renamed: HashMap<u64, u64>,
}

fn table() -> &'static Mutex<Table> {
    static TABLE: OnceLock<Mutex<Table>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

impl Table {
    /// Take in a set (not an empty one), for good or as the newest transient one; its id.
    fn intern(&mut self, masks: Masks, keep: bool) -> u64 {
        let masks = masks.canonical();
        // 0 is `NONE`.
        let id = masks.hash().max(1);
        let entry = self.sets.entry(id).or_insert_with(|| (Arc::new(masks), false));
        if keep {
            // Kept for good: it is no longer one of the transient sets.
            entry.1 = true;
            self.recent.retain(|&other| other != id);
        } else if !entry.1 {
            // The newest transient set; the oldest beyond the limit are let go.
            self.recent.retain(|&other| other != id);
            self.recent.push_back(id);
            while self.recent.len() > TRANSIENT {
                if let Some(old) = self.recent.pop_front()
                    && self.sets.get(&old).is_some_and(|(_, kept)| !kept)
                {
                    self.sets.remove(&old);
                }
            }
        }
        id
    }

    fn get(&self, id: u64) -> Option<Arc<Masks>> {
        self.sets.get(&id).map(|(masks, _)| masks.clone())
    }
}

/// How many transient sets are kept.
const TRANSIENT: usize = 16;

impl MaskSet {
    pub const NONE: MaskSet = MaskSet(0);

    /// Intern for good. Empty `Masks` is `NONE`. The id is a hash of the content (FNV-1a
    /// over a fixed encoding of the canonical masks, numbers by their bits), the same in
    /// every run of the app.
    pub fn of(masks: Masks) -> MaskSet {
        Self::intern(masks, true)
    }

    /// Intern for a moment: kept only until 16 newer transient sets have been made (unless
    /// the same content is also interned with [`MaskSet::of`]). For the states a brush
    /// stroke passes through while the pointer is down; the app commits the final state
    /// with `of`.
    pub fn transient(masks: Masks) -> MaskSet {
        Self::intern(masks, false)
    }

    fn intern(masks: Masks, keep: bool) -> MaskSet {
        if masks.is_empty() {
            return MaskSet::NONE;
        }
        MaskSet(table().lock().unwrap_or_else(|e| e.into_inner()).intern(masks, keep))
    }

    /// The masks (empty for `NONE`, and for a transient set that has been let go).
    pub fn get(self) -> Arc<Masks> {
        static EMPTY: OnceLock<Arc<Masks>> = OnceLock::new();
        let found = if self.0 == 0 { None } else { table().lock().unwrap_or_else(|e| e.into_inner()).get(self.0) };
        found.unwrap_or_else(|| EMPTY.get_or_init(Default::default).clone())
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    /// The id as it is written in stored settings: sixteen hex digits.
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    /// The set a stored id names, if it is known (see [`restore`]); `NONE` otherwise.
    pub fn from_hex(id: &str) -> MaskSet {
        let Ok(id) = u64::from_str_radix(id, 16) else { return MaskSet::NONE };
        let table = table().lock().unwrap_or_else(|e| e.into_inner());
        let id = table.renamed.get(&id).copied().unwrap_or(id);
        if table.sets.contains_key(&id) { MaskSet(id) } else { MaskSet::NONE }
    }
}

// ---------------------------------------------------------------------------------------
// Coverage maps

/// A coverage map as it is kept and stored: its size, and its bytes as a greyscale PNG.
#[derive(Clone)]
pub(crate) struct Packed {
    pub width: u32,
    pub height: u32,
    pub png: Arc<Vec<u8>>,
}

/// Reads one map from a catalog that is open.
pub(crate) type Loader = Arc<dyn Fn(MapId) -> Option<Packed> + Send + Sync>;

/// How many maps are kept unpacked (about 0.7 MB each).
const MAPS_OPEN: usize = 16;

/// The map store.
#[derive(Default)]
struct Maps {
    /// Every map put in this run, packed, and the order they were put in.
    held: HashMap<u64, Packed>,
    order: Vec<u64>,
    /// The maps last used, unpacked, most recent last.
    open: Vec<(u64, Arc<Map>)>,
    /// What has been found: (source, thing) to map.
    known: HashMap<(String, String), u64>,
    /// What was found in this run, and what was forgotten (no map), in order.
    learned: Vec<(String, String, Option<u64>)>,
    /// The catalogs that are open, by a number each was given.
    loaders: Vec<(u64, Loader)>,
    next_loader: u64,
}

fn maps() -> std::sync::MutexGuard<'static, Maps> {
    static MAPS: OnceLock<Mutex<Maps>> = OnceLock::new();
    #[cfg(test)]
    if let Some(own) = OWN.get() {
        return own.lock().unwrap_or_else(|e| e.into_inner());
    }
    MAPS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
thread_local! {
    /// A map store of this thread's own (see [`alone`]).
    static OWN: std::cell::Cell<Option<&'static Mutex<Maps>>> = const { std::cell::Cell::new(None) };
}

/// Give the test on this thread a map store of its own, until what is returned is dropped.
///
/// The app has one store because it has one catalog open, and a catalog takes down every
/// map and finding the store has been given since the catalog was opened, and teaches them
/// back when it is loaded. Tests run side by side, each with catalogs of its own, so one
/// test's catalog takes down another test's findings and teaches them back whenever it
/// happens to load. A test that says what the store holds or doesn't, or what a catalog
/// wrote, can't share the store with tests that are saving and loading beside it.
#[cfg(test)]
pub(crate) fn alone() -> impl Drop {
    struct Own;
    impl Drop for Own {
        fn drop(&mut self) {
            OWN.set(None);
        }
    }
    OWN.set(Some(Box::leak(Box::default())));
    Own
}

impl Maps {
    fn opened(&mut self, id: u64) -> Option<Arc<Map>> {
        let at = self.open.iter().position(|(k, _)| *k == id)?;
        let entry = self.open.remove(at);
        self.open.push(entry);
        self.open.last().map(|(_, map)| map.clone())
    }

    fn keep_open(&mut self, id: u64, map: Arc<Map>) {
        self.open.retain(|(k, _)| *k != id);
        self.open.push((id, map));
        if self.open.len() > MAPS_OPEN {
            self.open.remove(0);
        }
    }
}

fn pack(map: &Map) -> Vec<u8> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut png = Vec::new();
    // The slower of the encoder's two usual settings: it halves a soft mask and takes a
    // depth map's ramps to almost nothing, and a map is packed once.
    let encoder = PngEncoder::new_with_quality(&mut png, CompressionType::Default, FilterType::Adaptive);
    if map.width == 0 || map.height == 0 || encoder.write_image(&map.data, map.width, map.height, image::ExtendedColorType::L8).is_err() {
        png.clear();
    }
    png
}

fn unpack(packed: &Packed) -> Option<Map> {
    let image = image::load_from_memory_with_format(&packed.png, image::ImageFormat::Png).ok()?.into_luma8();
    (image.width() == packed.width && image.height() == packed.height).then(|| Map { width: packed.width, height: packed.height, data: image.into_raw() })
}

/// Take a map into the store: the same content is the same id, however often it is put.
/// It is held in memory (packed) for the rest of the run, and written to the open catalog
/// the next time that is saved.
pub fn put_map(mut map: Map) -> MapId {
    map.data.resize(map.width as usize * map.height as usize, 0);
    let mut hash = Fnv::new();
    hash.word(map.width as u64);
    hash.word(map.height as u64);
    hash.bytes(&map.data);
    let id = MapId(hash.0);
    if maps().held.contains_key(&id.0) {
        return id;
    }
    let packed = Packed { width: map.width, height: map.height, png: Arc::new(pack(&map)) };
    let mut maps = maps();
    if let std::collections::hash_map::Entry::Vacant(place) = maps.held.entry(id.0) {
        place.insert(packed);
        maps.order.push(id.0);
        maps.keep_open(id.0, Arc::new(map));
    }
    id
}

/// The map with this id: from memory, or else from a catalog that is open.
pub fn map(id: MapId) -> Option<Arc<Map>> {
    if let Some(found) = maps().opened(id.0) {
        return Some(found);
    }
    let map = Arc::new(unpack(&packed(id)?)?);
    maps().keep_open(id.0, map.clone());
    Some(map)
}

/// The map with this id as it is stored: from memory, or else from a catalog that is open.
fn packed(id: MapId) -> Option<Packed> {
    packed_outside(id, None)
}

/// [`packed`], without asking the catalog whose reader has the number `not` (the one that
/// is asking, which knows it has no such map).
pub(crate) fn packed_outside(id: MapId, not: Option<u64>) -> Option<Packed> {
    let (held, loaders) = {
        let maps = maps();
        (maps.held.get(&id.0).cloned(), maps.loaders.iter().rev().filter(|(number, _)| Some(*number) != not).map(|(_, loader)| loader.clone()).collect::<Vec<_>>())
    };
    // Read outside the lock: a catalog may take its time.
    held.or_else(|| loaders.iter().find_map(|load| load(id)))
}

/// What has already been found: for the source `of` and the thing `key` (a
/// [`Detect::key`], or "depth"), the map.
pub fn known_map(of: &str, key: &str) -> Option<MapId> {
    maps().known.get(&(of.to_string(), key.to_string())).map(|&id| MapId(id))
}

/// Remember that `key` was found in the source `of`, and where. Written to the open
/// catalog the next time that is saved.
pub fn learn_map(of: &str, key: &str, id: MapId) {
    let mut maps = maps();
    if maps.known.insert((of.to_string(), key.to_string()), id.0) != Some(id.0) {
        maps.learned.push((of.to_string(), key.to_string(), Some(id.0)));
    }
}

/// Forget that `key` was found in the source `of`, so that it is looked for afresh: here
/// at once, and in the open catalog the next time that is saved. The map itself stays.
pub fn forget_map(of: &str, key: &str) {
    let mut maps = maps();
    maps.known.remove(&(of.to_string(), key.to_string()));
    // Also when nothing was known here: the catalog may still hold it.
    maps.learned.push((of.to_string(), key.to_string(), None));
}

/// What a catalog remembers having been found. What this run has found itself stands.
pub(crate) fn recall_map(of: &str, key: &str, id: MapId) {
    maps().known.entry((of.to_string(), key.to_string())).or_insert(id.0);
}

/// How many maps have been put and how many things found in this run: where a catalog
/// opened now starts counting from.
pub(crate) fn mark() -> (usize, usize) {
    let maps = maps();
    (maps.order.len(), maps.learned.len())
}

/// The maps put since `from` were put, and how many have been put by now.
pub(crate) fn put_since(from: usize) -> (Vec<(MapId, Packed)>, usize) {
    let maps = maps();
    (maps.order.iter().skip(from).filter_map(|id| Some((MapId(*id), maps.held.get(id)?.clone()))).collect(), maps.order.len())
}

/// The things found since `from` were found, in order (source, thing, and the map, or none
/// for a finding that was forgotten), and how many there have been by now.
pub(crate) fn learned_since(from: usize) -> (Vec<(String, String, Option<MapId>)>, usize) {
    let maps = maps();
    (maps.learned.iter().skip(from).map(|(of, key, id)| (of.clone(), key.clone(), id.map(MapId))).collect(), maps.learned.len())
}

/// A catalog has been opened: `loader` reads a map from it. The number is for [`close_loader`].
pub(crate) fn open_loader(loader: Loader) -> u64 {
    let mut maps = maps();
    maps.next_loader += 1;
    let number = maps.next_loader;
    maps.loaders.push((number, loader));
    number
}

pub(crate) fn close_loader(number: u64) {
    maps().loaders.retain(|(n, _)| *n != number);
}

/// Lose a map and a finding from memory alone, as a new run of the app would have.
#[cfg(test)]
pub(crate) fn lose_from_memory(id: MapId, of: &str, key: &str) {
    let mut maps = maps();
    maps.held.remove(&id.0);
    maps.open.retain(|(k, _)| *k != id.0);
    maps.known.remove(&(of.to_string(), key.to_string()));
}

/// A map's coverage (0..1) at a point given as fractions of the image, between its pixels.
#[inline]
fn sample_map(map: &Map, x: f32, y: f32) -> f32 {
    let (w, h) = (map.width as usize, map.height as usize);
    let (u, v) = ((x * w as f32 - 0.5).clamp(0.0, (w - 1) as f32), (y * h as f32 - 0.5).clamp(0.0, (h - 1) as f32));
    let (x0, y0) = (u as usize, v as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (u - x0 as f32, v - y0 as f32);
    let at = |x: usize, y: usize| map.data[y * w + x] as f32;
    let (top, bottom) = (at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx, at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx);
    (top * (1.0 - fy) + bottom * fy) * (1.0 / 255.0)
}

/// A map that can be sampled: with a size, and all its bytes.
fn whole(map: Arc<Map>) -> Option<Arc<Map>> {
    (map.width > 0 && map.height > 0 && map.data.len() == map.width as usize * map.height as usize).then_some(map)
}

// ---------------------------------------------------------------------------------------
// Brush coverage

/// The long edge of a brush component's coverage map, in pixels.
pub const RASTER_EDGE: usize = 1024;
/// How many coverage maps are kept (about 2.8 MB each for a 3:2 photo).
const RASTERS_KEPT: usize = 8;
/// Auto mask: a pixel whose colour is within `ALIKE` of the dab's (the distance between the
/// two sRGB colours, each channel 0 to 255) is painted in full, one beyond `UNLIKE` not at
/// all, with a smooth step between.
const ALIKE: f32 = 28.0;
const UNLIKE: f32 = 56.0;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The size of the coverage map for an image of this shape.
fn raster_size(aspect: f32) -> (usize, usize) {
    let short = |ratio: f32| ((RASTER_EDGE as f32 * ratio).round() as usize).clamp(1, RASTER_EDGE);
    if aspect >= 1.0 { (RASTER_EDGE, short(1.0 / aspect)) } else { (short(aspect), RASTER_EDGE) }
}

/// A brush component's coverage over the whole image, 0 to 1.
#[derive(Clone)]
struct Raster {
    w: usize,
    h: usize,
    cover: Vec<f32>,
    /// The part of the image (left, top, right, bottom, as fractions) outside which there
    /// is no coverage to sample: most of a photo is nowhere near the brush.
    reach: [f32; 4],
}

impl Raster {
    fn blank(w: usize, h: usize) -> Raster {
        Raster { w, h, cover: vec![0.0; w * h], reach: [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY] }
    }

    /// Work out `reach` from the coverage as painted.
    fn bounded(mut self) -> Raster {
        let (w, h) = (self.w, self.h);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (y, row) in self.cover.chunks_exact(w).enumerate() {
            let Some(first) = row.iter().position(|&c| c > 0.0) else { continue };
            let last = row.iter().rposition(|&c| c > 0.0).unwrap_or(first);
            (x0, x1) = (x0.min(first), x1.max(last));
            (y0, y1) = (y0.min(y), y1.max(y));
        }
        // A sample between two pixels reads both, and one beyond the image reads the edge.
        let low = |first: usize, size: usize| if first == 0 { f32::NEG_INFINITY } else { (first as f32 - 0.5) / size as f32 };
        let high = |last: usize, size: usize| if last + 1 >= size { f32::INFINITY } else { (last as f32 + 1.5) / size as f32 };
        self.reach = if x0 > x1 { Raster::blank(0, 0).reach } else { [low(x0, w), low(y0, h), high(x1, w), high(y1, h)] };
        self
    }

    /// The coverage at a point given as fractions of the image, between the map's pixels.
    #[inline]
    fn sample(&self, x: f32, y: f32) -> f32 {
        if !(x > self.reach[0] && y > self.reach[1] && x < self.reach[2] && y < self.reach[3]) {
            return 0.0;
        }
        let (u, v) = ((x * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32), (y * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32));
        let (x0, y0) = (u as usize, v as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let top = self.cover[y0 * self.w + x0] * (1.0 - fx) + self.cover[y0 * self.w + x1] * fx;
        let bottom = self.cover[y1 * self.w + x0] * (1.0 - fx) + self.cover[y1 * self.w + x1] * fx;
        top * (1.0 - fy) + bottom * fy
    }

    /// Paint one stroke's dabs, in order.
    fn paint(&mut self, stroke: &Stroke, aspect: f32, guide: Option<&Guide>) {
        self.paint_from(stroke, 0, aspect, guide);
    }

    /// Paint a stroke's dabs from the one at `first` on: the rest are already there.
    fn paint_from(&mut self, stroke: &Stroke, first: usize, aspect: f32, guide: Option<&Guide>) {
        let (w, h) = (self.w, self.h);
        let r = stroke.radius;
        if r <= 0.0 || stroke.flow <= 0.0 {
            return;
        }
        // A hard edge is still a pixel and a half of the map wide, so it isn't jagged.
        let edge = stroke.feather.max(1.5 / (r * w as f32)).min(1.0);
        // How far a dab reaches in the map's pixels, across and down.
        let (reach_x, reach_y) = (r * w as f32, r * aspect * h as f32);
        for dab in &stroke.dabs[first.min(stroke.dabs.len())..] {
            let (cx, cy) = (dab.x * w as f32 - 0.5, dab.y * h as f32 - 0.5);
            if cx + reach_x < 0.0 || cy + reach_y < 0.0 {
                continue;
            }
            let (x0, x1) = ((cx - reach_x).floor().max(0.0) as usize, ((cx + reach_x).ceil() as usize).min(w - 1));
            let (y0, y1) = ((cy - reach_y).floor().max(0.0) as usize, ((cy + reach_y).ceil() as usize).min(h - 1));
            let like = dab.like.zip(guide);
            for y in y0..=y1 {
                let dy = ((y as f32 + 0.5) / h as f32 - dab.y) / aspect;
                for x in x0..=x1.max(x0).min(w - 1) {
                    let dx = (x as f32 + 0.5) / w as f32 - dab.x;
                    let d2 = (dx * dx + dy * dy) / (r * r);
                    if d2 >= 1.0 {
                        continue;
                    }
                    let mut fall = smooth((1.0 - d2.sqrt()) / edge);
                    if let Some((colour, guide)) = like {
                        fall *= guide.alike(y * w + x, colour);
                    }
                    let cover = &mut self.cover[y * w + x];
                    if stroke.erase {
                        *cover -= *cover * stroke.flow * fall;
                    } else if *cover < stroke.density {
                        *cover += (stroke.density - *cover) * stroke.flow * fall;
                    }
                }
            }
        }
    }
}

/// The photo at the coverage map's size, for auto mask: each pixel the average of the source
/// pixels it stands for, so a preview and the full-size file give nearly the same guide.
struct Guide {
    rgb: Vec<u8>,
}

impl Guide {
    fn new(source: &SourceImage, w: usize, h: usize) -> Guide {
        let (sw, sh) = (source.width as usize, source.height as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        if sw == 0 || sh == 0 || source.rgb.len() < sw * sh * 3 {
            return Guide { rgb: vec![0; w * h * 3] };
        }
        for y in 0..h {
            let y0 = (y * sh / h).min(sh - 1);
            let y1 = ((y + 1) * sh / h).clamp(y0 + 1, sh);
            for x in 0..w {
                let x0 = (x * sw / w).min(sw - 1);
                let x1 = ((x + 1) * sw / w).clamp(x0 + 1, sw);
                let mut sum = [0u32; 3];
                for sy in y0..y1 {
                    for pixel in source.rgb[(sy * sw + x0) * 3..(sy * sw + x1) * 3].chunks_exact(3) {
                        for c in 0..3 {
                            sum[c] += pixel[c] as u32;
                        }
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)) as u32;
                rgb.extend(sum.map(|s| ((s + count / 2) / count) as u8));
            }
        }
        Guide { rgb }
    }

    /// How alike the photo at map pixel `i` and `colour` are: 1 the same, 0 different.
    #[inline]
    fn alike(&self, i: usize, colour: [u8; 3]) -> f32 {
        let p = &self.rgb[i * 3..i * 3 + 3];
        let apart = (0..3).map(|c| (p[c] as f32 - colour[c] as f32).powi(2)).sum::<f32>().sqrt();
        1.0 - smooth((apart - ALIKE) / (UNLIKE - ALIKE))
    }
}

/// Colour range: how far apart two colours are. Both are taken to Oklab (lightness `L`,
/// green to red `a`, blue to yellow `b`), where equal steps look about equally large, and
/// the distance is `√((0.3·ΔL)² + Δa² + Δb²)`: lightness counts for less than hue and
/// strength, so a colour's shaded and sunlit sides go together. The two most different sRGB
/// colours (green and magenta) are 0.62 apart.
fn oklab(rgb: [u8; 3], to_linear: &[f32]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|c| to_linear[c as usize]);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.3 * (0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s),
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Colour range: the distances a tolerance stands for. Colours nearer than the first are
/// taken in full, colours beyond the second not at all, with a smooth step between. The
/// first is `0.15·t + 0.5·t²`: 0 at a tolerance of 0 (that colour only), 0.02 at 0.1 (a
/// narrow band of one hue), 0.2 at 0.5 (a broad family: every blue, say), 0.65 at 1
/// (everything). The second is half as far again, and 0.02.
fn colour_reach(tolerance: f32) -> (f32, f32) {
    let full = 0.15 * tolerance + 0.5 * tolerance * tolerance;
    (full, full * 1.5 + 0.02)
}

/// A source image's identity for the caches: its size and a sample of its pixels.
fn fingerprint(source: &SourceImage) -> u64 {
    let (w, h) = (source.width as usize, source.height as usize);
    let mut hash = Fnv::new();
    hash.word(w as u64);
    hash.word(h as u64);
    if w > 0 && h > 0 && source.rgb.len() >= w * h * 3 {
        for y in 0..48 {
            for x in 0..48 {
                let at = ((y * h / 48) * w + x * w / 48) * 3;
                hash.bytes(&source.rgb[at..at + 3]);
            }
        }
    }
    hash.0
}

/// The coverage maps and guides last used, most recent last.
#[derive(Default)]
struct Rasters {
    maps: Vec<(u64, Arc<Raster>)>,
    guides: Vec<(u64, Arc<Guide>)>,
    /// The stroke painted last, so that the same stroke with more dabs only paints those.
    growing: Option<Growing>,
    /// How many strokes and how many dabs have been painted, for the tests.
    painted: usize,
    dabbed: usize,
}

/// The last stroke of the map made last: what came before it (the key of the strokes
/// before, which also says which image and guide), its brush, and its dabs so far.
struct Growing {
    before: u64,
    brush: u64,
    count: usize,
    dabs: u64,
    raster: Arc<Raster>,
}

impl Rasters {
    fn kept(&mut self, key: u64) -> Option<Arc<Raster>> {
        let at = self.maps.iter().position(|(k, _)| *k == key)?;
        let entry = self.maps.remove(at);
        self.maps.push(entry);
        self.maps.last().map(|(_, raster)| raster.clone())
    }

    fn keep(&mut self, key: u64, raster: Arc<Raster>) {
        self.maps.retain(|(k, _)| *k != key);
        self.maps.push((key, raster));
        if self.maps.len() > RASTERS_KEPT {
            self.maps.remove(0);
        }
    }

    fn guide(&mut self, source: &SourceImage, mark: u64, w: usize, h: usize) -> Arc<Guide> {
        let key = mark ^ ((w as u64) << 32 | h as u64);
        if let Some(at) = self.guides.iter().position(|(k, _)| *k == key) {
            let entry = self.guides.remove(at);
            self.guides.push(entry);
        } else {
            self.guides.push((key, Arc::new(Guide::new(source, w, h))));
            if self.guides.len() > 3 {
                self.guides.remove(0);
            }
        }
        self.guides[self.guides.len() - 1].1.clone()
    }

    /// The coverage of a brightness or colour range of `source`, worked out on the photo
    /// brought to the map's size, and kept by the photo and the range.
    fn range(&mut self, range: &Range, aspect: f32, source: &SourceImage) -> Arc<Raster> {
        let (w, h) = raster_size(aspect);
        let mark = fingerprint(source);
        let mut hash = Fnv::new();
        hash.bytes(b"range");
        for v in [w as u64, h as u64, aspect.to_bits() as u64, mark] {
            hash.word(v);
        }
        range.hash(&mut hash);
        if let Some(raster) = self.kept(hash.0) {
            return raster;
        }
        let guide = self.guide(source, mark, w, h);
        let mut raster = Raster::blank(w, h);
        let pixels = guide.rgb.chunks_exact(3).map(|p| [p[0], p[1], p[2]]);
        match *range {
            Range::Luminance { low, high, feather } => {
                for (cover, p) in raster.cover.iter_mut().zip(pixels) {
                    *cover = band(super::luma(p.map(|c| c as f32 / 255.0)), low, high, feather);
                }
            }
            Range::Colour { like, tolerance } => {
                let to_linear: Vec<f32> = (0..256).map(|i| super::develop::srgb_to_linear(i as f32 / 255.0)).collect();
                let wanted = oklab(like, &to_linear);
                let (full, none) = colour_reach(tolerance);
                for (cover, p) in raster.cover.iter_mut().zip(pixels) {
                    let colour = oklab(p, &to_linear);
                    let apart = (0..3).map(|c| (colour[c] - wanted[c]).powi(2)).sum::<f32>().sqrt();
                    *cover = 1.0 - smooth((apart - full) / (none - full));
                }
            }
            // Depth is read from its own map, not from the photo.
            Range::Depth { .. } => {}
        }
        let raster = Arc::new(raster.bounded());
        self.keep(hash.0, raster.clone());
        raster
    }

    /// The coverage of `strokes`, from the kept maps where it can be: the whole, or all the
    /// strokes but the last with the last painted on.
    fn raster(&mut self, strokes: &[Arc<Stroke>], aspect: f32, source: Option<&SourceImage>) -> Arc<Raster> {
        let (w, h) = raster_size(aspect);
        // Auto mask reads the photo, so its maps belong to that photo.
        let source = source.filter(|_| strokes.iter().any(|stroke| stroke.auto()));
        let mark = source.map(fingerprint);
        let mut hash = Fnv::new();
        for v in [w as u64, h as u64, aspect.to_bits() as u64, mark.unwrap_or(0), mark.is_some() as u64] {
            hash.word(v);
        }
        let blank = hash.0;
        // The key of the first n strokes, for every n.
        let keys: Vec<u64> = strokes
            .iter()
            .map(|stroke| {
                hash.word(stroke.hash());
                hash.0
            })
            .collect();
        let Some((&whole, before)) = keys.split_last() else { return Arc::new(Raster::blank(w, h)) };
        if let Some(raster) = self.kept(whole) {
            return raster;
        }
        let guide = source.zip(mark).map(|(source, mark)| self.guide(source, mark, w, h));
        let last = strokes.len() - 1;
        let stroke = &strokes[last];
        let (before_key, brush) = (before.last().copied().unwrap_or(blank), stroke.brush_hash());
        // The stroke being painted, with more dabs than a moment ago: only those are new.
        let grown = self.growing.as_ref().filter(|g| g.before == before_key && g.brush == brush && g.count <= stroke.dabs.len() && g.dabs == stroke.dabs_hash(g.count));
        let raster = if let Some(growing) = grown {
            let (mut raster, from) = ((*growing.raster).clone(), growing.count);
            raster.paint_from(stroke, from, aspect, guide.as_deref());
            self.dabbed += stroke.dabs.len() - from;
            raster
        } else {
            let mut raster = match before.last() {
                None => Raster::blank(w, h),
                Some(&key) => match self.kept(key) {
                    Some(raster) => (*raster).clone(),
                    None => {
                        let mut raster = Raster::blank(w, h);
                        for stroke in &strokes[..last] {
                            raster.paint(stroke, aspect, guide.as_deref());
                            self.dabbed += stroke.dabs.len();
                        }
                        self.painted += last;
                        self.keep(key, Arc::new(raster.clone().bounded()));
                        raster
                    }
                },
            };
            raster.paint(stroke, aspect, guide.as_deref());
            self.painted += 1;
            self.dabbed += stroke.dabs.len();
            raster
        };
        let raster = Arc::new(raster.bounded());
        self.growing = Some(Growing { before: before_key, brush, count: stroke.dabs.len(), dabs: stroke.dabs_hash(stroke.dabs.len()), raster: raster.clone() });
        self.keep(whole, raster.clone());
        raster
    }
}

fn rasters() -> &'static Mutex<Rasters> {
    static RASTERS: OnceLock<Mutex<Rasters>> = OnceLock::new();
    RASTERS.get_or_init(Default::default)
}

// ---------------------------------------------------------------------------------------
// Weights

/// One component's shape, ready to be weighed at a point.
enum Weigh {
    /// `along` is the direction from `from` to `to` in width units, over its length squared.
    Linear { from: [f32; 2], along: [f32; 2] },
    /// `across` is one over each radius.
    Radial { centre: [f32; 2], cos: f32, sin: f32, across: [f32; 2], feather: f32 },
    /// Brush strokes, or a range of the photo's brightness or colour: a map worked out here.
    Raster(Arc<Raster>),
    /// Something found in the photo: its map.
    Map(Arc<Map>),
    /// A range of the depth map.
    Depth { map: Arc<Map>, near: f32, far: f32, feather: f32 },
    Nothing,
}

struct Part {
    weigh: Weigh,
    blend: Blend,
    invert: bool,
}

struct Layer {
    parts: Vec<Part>,
    invert: bool,
}

/// The weight of every mask at a point, for one develop.
pub struct Field {
    layers: Vec<Layer>,
    aspect: f32,
}

impl Field {
    /// `aspect` is the source image's width over height. `guide` is the source image itself
    /// (for auto-mask dabs).
    pub fn new(masks: &Masks, aspect: f32, guide: Option<&SourceImage>) -> Field {
        let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.0 };
        let part = |component: &Component| {
            let weigh = match &component.shape {
                Shape::Linear { from, to } => {
                    let (dx, dy) = (to[0] - from[0], (to[1] - from[1]) / aspect);
                    let length = dx * dx + dy * dy;
                    if length > 1e-12 { Weigh::Linear { from: *from, along: [dx / length, dy / length] } } else { Weigh::Nothing }
                }
                Shape::Radial { centre, radius, angle, feather } => {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    if radius[0] > 1e-6 && radius[1] > 1e-6 {
                        Weigh::Radial { centre: *centre, cos, sin, across: [1.0 / radius[0], 1.0 / radius[1]], feather: feather.clamp(0.0, 1.0) }
                    } else {
                        Weigh::Nothing
                    }
                }
                Shape::Brush { strokes } if strokes.is_empty() => Weigh::Nothing,
                Shape::Brush { strokes } => Weigh::Raster(rasters().lock().unwrap_or_else(|e| e.into_inner()).raster(strokes, aspect, guide)),
                Shape::Detected { map: id, .. } => id.and_then(map).and_then(whole).map_or(Weigh::Nothing, Weigh::Map),
                Shape::Range { range: Range::Depth { near, far, feather }, map: id, .. } => {
                    id.and_then(map).and_then(whole).map_or(Weigh::Nothing, |map| Weigh::Depth { map, near: *near, far: *far, feather: *feather })
                }
                // A range of the photo itself: without the photo there is nothing to go by.
                Shape::Range { range, .. } => guide.map_or(Weigh::Nothing, |source| Weigh::Raster(rasters().lock().unwrap_or_else(|e| e.into_inner()).range(range, aspect, source))),
            };
            Part { weigh, blend: component.blend, invert: component.invert }
        };
        Field { layers: masks.masks.iter().map(|mask| Layer { parts: mask.components.iter().map(part).collect(), invert: mask.invert }).collect(), aspect }
    }

    /// How many masks there are.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.layers.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Mask `index`'s weight (0..1) at a point given as fractions of the source image. This
    /// is where the mask is, whether or not it is switched on.
    #[inline]
    pub fn weight(&self, index: usize, x: f32, y: f32) -> f32 {
        let Some(layer) = self.layers.get(index) else { return 0.0 };
        let mut weight = 0.0f32;
        for part in &layer.parts {
            let c = match &part.weigh {
                Weigh::Linear { from, along } => 1.0 - smooth((x - from[0]) * along[0] + (y - from[1]) / self.aspect * along[1]),
                Weigh::Radial { centre, cos, sin, across, feather } => {
                    let (dx, dy) = (x - centre[0], (y - centre[1]) / self.aspect);
                    let (u, v) = ((dx * cos + dy * sin) * across[0], (dy * cos - dx * sin) * across[1]);
                    let d2 = u * u + v * v;
                    if d2 >= 1.0 {
                        // The edge itself is inside a hard ellipse.
                        if d2 == 1.0 && *feather <= 0.0 { 1.0 } else { 0.0 }
                    } else if *feather <= 0.0 {
                        1.0
                    } else {
                        smooth((1.0 - d2.sqrt()) / feather)
                    }
                }
                Weigh::Raster(raster) => raster.sample(x, y),
                Weigh::Map(map) => sample_map(map, x, y),
                Weigh::Depth { map, near, far, feather } => band(sample_map(map, x, y), *near, *far, *feather),
                Weigh::Nothing => 0.0,
            };
            let c = if part.invert { 1.0 - c } else { c };
            weight = match part.blend {
                Blend::Add => 1.0 - (1.0 - weight) * (1.0 - c),
                Blend::Subtract => weight * (1.0 - c),
                Blend::Intersect => weight * c,
            };
        }
        if layer.invert { 1.0 - weight } else { weight }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn radial(centre: [f32; 2], radius: [f32; 2], angle: f32, feather: f32) -> Component {
        Component { shape: Shape::Radial { centre, radius, angle, feather }, blend: Blend::Add, invert: false }
    }

    pub(crate) fn linear(from: [f32; 2], to: [f32; 2]) -> Component {
        Component { shape: Shape::Linear { from, to }, blend: Blend::Add, invert: false }
    }

    /// A stroke of `count` evenly spaced dabs from `from` to `to`, at full flow and density.
    pub(crate) fn stroke(radius: f32, feather: f32, from: [f32; 2], to: [f32; 2], count: usize) -> Stroke {
        let at = |i: usize| i as f32 / (count.max(2) - 1) as f32;
        let dabs = (0..count).map(|i| Dab { x: from[0] + (to[0] - from[0]) * at(i), y: from[1] + (to[1] - from[1]) * at(i), like: None }).collect();
        Stroke { radius, feather, flow: 1.0, density: 1.0, erase: false, dabs }
    }

    pub(crate) fn brush(strokes: Vec<Stroke>) -> Component {
        Component { shape: Shape::Brush { strokes: strokes.into_iter().map(Arc::new).collect() }, blend: Blend::Add, invert: false }
    }

    pub(crate) fn mask(name: &str, components: Vec<Component>, adjust: &[(Local, f32)]) -> Mask {
        Mask { name: name.into(), preset: None, on: true, invert: false, components, adjust: Adjust::default().with(adjust) }
    }

    /// The backlog's three: a radial on a "face" (a stop brighter), a linear gradient over
    /// the "sky" (a stop darker and bluer) and a brushed line (more saturated) that runs
    /// through the face.
    pub(crate) fn three() -> Masks {
        Masks {
            masks: vec![
                mask("Face", vec![radial([0.3, 0.7], [0.15, 0.15], 0.0, 0.4)], &[(Local::Exposure, 1.0)]),
                mask("Sky", vec![linear([0.5, 0.15], [0.5, 0.4])], &[(Local::Exposure, -1.0), (Local::Temp, -40.0)]),
                mask("Brushed", vec![brush(vec![stroke(0.04, 0.5, [0.35, 0.7], [0.85, 0.7], 40)])], &[(Local::Saturation, 60.0)]),
            ],
        }
    }

    /// The weight of a mask made of `components` at a point of a 3:2 image.
    fn weigh(components: Vec<Component>, x: f32, y: f32) -> f32 {
        Field::new(&Masks { masks: vec![mask("m", components, &[])] }, 1.5, None).weight(0, x, y)
    }

    fn close(a: f32, b: f32, within: f32) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn local_sliders_have_names_ranges_and_hold_their_values_in_range() {
        for local in Local::ALL {
            assert_eq!(Local::from_id(local.id()), Some(local));
            assert!(!local.label().is_empty());
        }
        assert_eq!(Local::from_id("vibrance"), None);
        assert_eq!(Local::Exposure.range(), (-4.0, 4.0, 0.01));
        assert_eq!(Local::Noise.range(), (0.0, 100.0, 1.0));
        assert_eq!(Local::Clarity.range(), (-100.0, 100.0, 1.0));
        let mut adjust = Adjust::default();
        assert!(adjust.is_zero());
        adjust.set(Local::Exposure, 9.0);
        adjust.set(Local::Noise, -5.0);
        adjust.set(Local::Tint, f32::NAN);
        assert_eq!((adjust.get(Local::Exposure), adjust.get(Local::Noise), adjust.get(Local::Tint)), (4.0, 0.0, 0.0));
        assert!(!adjust.is_zero());
        for blend in Blend::ALL {
            assert_eq!(Blend::from_id(blend.id()), Some(blend));
        }
        assert_eq!((Blend::Intersect.label(), linear([0.0; 2], [1.0; 2]).shape.label(), radial([0.0; 2], [1.0; 2], 0.0, 0.0).shape.kind()), ("Intersect", "Linear gradient", "radial"));
    }

    /// Add, Subtract and Intersect, and both inverts, as the module's first page states them.
    #[test]
    fn components_combine_by_add_subtract_and_intersect_and_both_inverts() {
        let a = || radial([0.4, 0.5], [0.2, 0.2], 0.0, 1.0);
        let b = || radial([0.55, 0.5], [0.2, 0.2], 0.0, 1.0);
        let with = |blend: Blend, invert: bool| Component { blend, invert, ..b() };
        for (x, y) in [(0.45, 0.5), (0.5, 0.45), (0.3, 0.5), (0.7, 0.55), (0.9, 0.9)] {
            let (wa, wb) = (weigh(vec![a()], x, y), weigh(vec![b()], x, y));
            assert!(close(weigh(vec![a(), with(Blend::Add, false)], x, y), 1.0 - (1.0 - wa) * (1.0 - wb), 1e-6));
            assert!(close(weigh(vec![a(), with(Blend::Subtract, false)], x, y), wa * (1.0 - wb), 1e-6));
            assert!(close(weigh(vec![a(), with(Blend::Intersect, false)], x, y), wa * wb, 1e-6));
            // A component turned over, then the mask turned over.
            assert!(close(weigh(vec![a(), with(Blend::Intersect, true)], x, y), wa * (1.0 - wb), 1e-6));
            let mut turned = mask("m", vec![a(), with(Blend::Add, false)], &[]);
            turned.invert = true;
            assert!(close(Field::new(&Masks { masks: vec![turned] }, 1.5, None).weight(0, x, y), (1.0 - wa) * (1.0 - wb), 1e-6));
        }
        // The overlap really is partial somewhere, so the products above mean something.
        let (wa, wb) = (weigh(vec![a()], 0.45, 0.5), weigh(vec![b()], 0.45, 0.5));
        assert!(wa > 0.1 && wa < 0.95 && wb > 0.1 && wb < 0.95, "{wa} {wb}");
        // A mask with no components covers nothing, and everything once inverted; a mask that
        // isn't there weighs nothing.
        assert_eq!(weigh(vec![], 0.5, 0.5), 0.0);
        let mut all = mask("all", vec![], &[]);
        all.invert = true;
        let field = Field::new(&Masks { masks: vec![all] }, 1.5, None);
        assert_eq!((field.len(), field.is_empty(), field.weight(0, 0.2, 0.9), field.weight(1, 0.2, 0.9)), (1, false, 1.0, 0.0));
    }

    /// The convention the on-photo handles rely on: a positive angle turns the ellipse's
    /// first axis from +x towards +y (clockwise on screen), in width units.
    #[test]
    fn a_radial_turns_clockwise_with_its_angle() {
        let (aspect, centre, radius) = (1.5f32, [0.5f32, 0.5], [0.3f32, 0.1]);
        let turned = || vec![radial(centre, radius, 30.0, 0.0)];
        let (sin, cos) = 30f32.to_radians().sin_cos();
        // Just inside the end of the first radius, along the turned axis: in.
        let along = |r: f32, side: f32| (centre[0] + r * cos, centre[1] + side * r * sin * aspect);
        let (x, y) = along(0.29, 1.0);
        assert_eq!(weigh(turned(), x, y), 1.0);
        let (x, y) = along(0.31, 1.0);
        assert_eq!(weigh(turned(), x, y), 0.0);
        // The same point mirrored across the x axis is well outside the narrow ellipse.
        let (x, y) = along(0.29, -1.0);
        assert_eq!(weigh(turned(), x, y), 0.0);
        // Along the second axis (a quarter turn on) the ellipse is a third as long.
        let across = |r: f32| (centre[0] - r * sin, centre[1] + r * cos * aspect);
        let ((ix, iy), (ox, oy)) = (across(0.09), across(0.11));
        assert_eq!((weigh(turned(), ix, iy), weigh(turned(), ox, oy)), (1.0, 0.0));
        // Unturned, the first axis lies along x.
        assert_eq!((weigh(vec![radial(centre, radius, 0.0, 0.0)], 0.79, 0.5), weigh(vec![radial(centre, radius, 0.0, 0.0)], 0.5, 0.5 + 0.11 * aspect)), (1.0, 0.0));
    }

    #[test]
    fn a_radial_feathers_over_the_outer_share_of_its_radius() {
        let at = |feather: f32, share: f32| weigh(vec![radial([0.5, 0.5], [0.2, 0.2], 0.0, feather)], 0.5 + 0.2 * share, 0.5);
        // No feather: a hard edge.
        assert_eq!((at(0.0, 0.0), at(0.0, 0.99), at(0.0, 1.01)), (1.0, 1.0, 0.0));
        // Half: full to half the radius, half-way down at three quarters, nothing at the edge.
        assert_eq!(at(0.5, 0.5), 1.0);
        assert!(close(at(0.5, 0.75), 0.5, 1e-4) && close(at(0.5, 1.0), 0.0, 1e-4));
        assert!(at(0.5, 0.6) > at(0.5, 0.7) && at(0.5, 0.7) > at(0.5, 0.9));
        // Full: falling all the way from the centre.
        assert!(close(at(1.0, 0.0), 1.0, 1e-6) && close(at(1.0, 0.5), 0.5, 1e-4) && at(1.0, 0.1) < 1.0);
        // An ellipse with no size weighs nothing.
        assert_eq!(weigh(vec![radial([0.5, 0.5], [0.0, 0.2], 0.0, 0.5)], 0.5, 0.5), 0.0);
    }

    #[test]
    fn a_linear_gradient_is_full_behind_its_start_and_gone_beyond_its_end() {
        let across = |x: f32| weigh(vec![linear([0.2, 0.5], [0.6, 0.5])], x, 0.3);
        assert_eq!((across(0.1), across(0.2), across(0.6), across(0.9)), (1.0, 1.0, 0.0, 0.0));
        assert!(close(across(0.4), 0.5, 1e-5) && across(0.3) > across(0.5));
        // Drawn the other way, it falls the other way.
        let back = |x: f32| weigh(vec![linear([0.6, 0.5], [0.2, 0.5])], x, 0.3);
        assert_eq!((back(0.1), back(0.9)), (0.0, 1.0));
        // Downwards: half-way at the middle, whatever the image's shape.
        assert!(close(weigh(vec![linear([0.5, 0.2], [0.5, 0.8])], 0.1, 0.5), 0.5, 1e-5));
        // On a slant, the lines of equal weight are square to the gradient as seen on the
        // 3:2 image: moving along (−0.4, 0.6) width units from a point changes nothing.
        let slant = || vec![linear([0.2, 0.2], [0.8, 0.8])];
        let (a, b) = (weigh(slant(), 0.5, 0.5), weigh(slant(), 0.5 - 0.4 * 0.2, 0.5 + 0.6 * 0.2 * 1.5));
        assert!(close(a, b, 1e-5) && a > 0.1 && a < 0.9, "{a} {b}");
        // A gradient with no length weighs nothing.
        assert_eq!(weigh(vec![linear([0.5, 0.5], [0.5, 0.5])], 0.2, 0.2), 0.0);
    }

    /// Lengths are fractions of the width, down as well as across: on a 300 × 200 image a
    /// radius of 0.2 is 60 pixels both ways.
    #[test]
    fn circles_stay_circles_on_a_three_by_two_image() {
        let circle = || vec![radial([0.5, 0.5], [0.2, 0.2], 0.0, 0.0)];
        let (w, h) = (300.0, 200.0);
        let at = |px: f32, py: f32| weigh(circle(), 0.5 + px / w, 0.5 + py / h);
        assert_eq!((at(58.0, 0.0), at(62.0, 0.0)), (1.0, 0.0));
        assert_eq!((at(0.0, 58.0), at(0.0, 62.0)), (1.0, 0.0));
        assert_eq!((at(41.0, 41.0), at(44.0, 44.0)), (1.0, 0.0));
        // A brush dab is as round.
        let dab = || vec![brush(vec![stroke(0.2, 0.0, [0.5, 0.5], [0.5, 0.5], 1)])];
        let at = |px: f32, py: f32| weigh(dab(), 0.5 + px / w, 0.5 + py / h);
        assert!(at(56.0, 0.0) > 0.99 && at(62.0, 0.0) < 0.01 && at(0.0, 56.0) > 0.99 && at(0.0, 62.0) < 0.01);
    }

    #[test]
    fn a_brush_dab_is_a_disc_with_a_soft_edge_over_its_feather() {
        let at = |feather: f32, share: f32| weigh(vec![brush(vec![stroke(0.1, feather, [0.5, 0.5], [0.5, 0.5], 1)])], 0.5 + 0.1 * share, 0.5);
        // No feather: full nearly to the edge, nothing beyond it.
        assert!(at(0.0, 0.0) > 0.999 && at(0.0, 0.9) > 0.99 && at(0.0, 1.05) < 0.01);
        // Half: full inside half the radius, about half-way down at three quarters.
        assert!(at(0.5, 0.45) > 0.99 && close(at(0.5, 0.75), 0.5, 0.03) && at(0.5, 1.0) < 0.01);
        // Full: falling from the centre.
        assert!(close(at(1.0, 0.5), 0.5, 0.03) && at(1.0, 0.25) > at(1.0, 0.5) && at(1.0, 0.5) > at(1.0, 0.75));
    }

    #[test]
    fn flow_builds_up_to_the_density_and_no_further() {
        let (w, h) = raster_size(1.5);
        let centre = (h / 2) * w + w / 2;
        let dabs = |count: usize| Stroke { flow: 0.25, density: 0.6, ..stroke(0.1, 0.0, [0.5, 0.5], [0.5, 0.5], count) };
        let cover = |strokes: &[Stroke]| {
            let mut raster = Raster::blank(w, h);
            for stroke in strokes {
                raster.paint(stroke, 1.5, None);
            }
            raster
        };
        // One dab goes a quarter of the way to the density, the next a quarter of the rest.
        assert!(close(cover(&[dabs(1)]).cover[centre], 0.15, 1e-6));
        assert!(close(cover(&[dabs(2)]).cover[centre], 0.2625, 1e-6));
        let mut last = 0.0;
        for count in 1..40 {
            let now = cover(&[dabs(count)]).cover[centre];
            assert!(now > last && now <= 0.6, "{count} dabs: {now} after {last}");
            last = now;
        }
        let built = cover(&[dabs(60)]);
        assert!(close(built.cover[centre], 0.6, 1e-4) && built.cover.iter().all(|&c| (0.0..=0.6).contains(&c)));
        // A stroke of lower density over it takes nothing away, and one of higher adds.
        let lower = Stroke { density: 0.3, ..stroke(0.1, 0.0, [0.5, 0.5], [0.5, 0.5], 5) };
        assert_eq!(cover(&[dabs(60), lower]).cover[centre], built.cover[centre]);
        assert!(close(cover(&[dabs(60), stroke(0.1, 0.0, [0.5, 0.5], [0.5, 0.5], 1)]).cover[centre], 1.0, 1e-6));
    }

    #[test]
    fn an_erasing_stroke_takes_coverage_away() {
        let painted = stroke(0.05, 0.3, [0.2, 0.5], [0.8, 0.5], 60);
        let erase = Stroke { erase: true, ..stroke(0.05, 0.0, [0.6, 0.5], [0.8, 0.5], 30) };
        let before = |x: f32| weigh(vec![brush(vec![painted.clone()])], x, 0.5);
        let after = |x: f32| weigh(vec![brush(vec![painted.clone(), erase.clone()])], x, 0.5);
        assert!(before(0.3) > 0.99 && before(0.7) > 0.99);
        assert_eq!(after(0.3), before(0.3));
        assert!(after(0.7) < 0.001, "{}", after(0.7));
        // Half the flow takes half of what is there with each dab.
        let (w, h) = raster_size(1.5);
        let mut raster = Raster::blank(w, h);
        raster.paint(&stroke(0.1, 0.0, [0.5, 0.5], [0.5, 0.5], 1), 1.5, None);
        raster.paint(&Stroke { erase: true, flow: 0.5, ..stroke(0.1, 0.0, [0.5, 0.5], [0.5, 0.5], 2) }, 1.5, None);
        assert!(close(raster.cover[(h / 2) * w + w / 2], 0.25, 1e-6));
        // Erasing where nothing is painted leaves nothing.
        assert_eq!(weigh(vec![brush(vec![erase.clone()])], 0.7, 0.5), 0.0);
    }

    /// Sampling stops at the edge of what was painted without changing any weight.
    #[test]
    fn a_coverage_map_is_only_sampled_where_something_was_painted() {
        let (w, h) = raster_size(1.5);
        for (from, to) in [([0.3, 0.4], [0.6, 0.5]), ([0.0, 0.0], [0.02, 0.01]), ([0.99, 0.2], [1.0, 1.0]), ([0.5, 0.5], [0.5, 0.5])] {
            let mut open = Raster::blank(w, h);
            open.paint(&stroke(0.03, 0.7, from, to, 30), 1.5, None);
            let bounded = open.clone().bounded();
            open.reach = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY];
            let mut covered = 0;
            for y in -8..=208 {
                for x in -8..=308 {
                    let (fx, fy) = (x as f32 / 300.0, y as f32 / 200.0);
                    assert_eq!(bounded.sample(fx, fy), open.sample(fx, fy), "at {fx}, {fy}");
                    covered += (open.sample(fx, fy) > 0.0) as usize;
                }
            }
            assert!(covered > 20);
        }
        // Nothing painted: nothing anywhere.
        let blank = Raster::blank(w, h).bounded();
        assert_eq!((blank.sample(0.5, 0.5), blank.sample(-1.0, 3.0)), (0.0, 0.0));
    }

    /// A stroke lifted and carried on with the same brush paints what one stroke would.
    #[test]
    fn a_stroke_painted_in_two_halves_equals_one_painted_whole() {
        let whole = Stroke { flow: 0.4, density: 0.8, ..stroke(0.06, 0.6, [0.2, 0.3], [0.8, 0.7], 50) };
        let halves = [Stroke { dabs: whole.dabs[..23].to_vec(), ..whole.clone() }, Stroke { dabs: whole.dabs[23..].to_vec(), ..whole.clone() }];
        let mut rasters = Rasters::default();
        let one = rasters.raster(&[Arc::new(whole)], 1.5, None);
        let two = rasters.raster(&halves.map(Arc::new), 1.5, None);
        assert!(one.cover == two.cover);
        assert!(one.cover.iter().any(|&c| c > 0.5));
    }

    /// While a stroke grows, only its new dabs are painted: the strokes before it come from
    /// the kept map of all the strokes but the last, the stroke so far from the map made a
    /// moment ago, and the result is what painting everything afresh gives.
    #[test]
    fn the_kept_map_of_all_strokes_but_the_last_gives_the_same_coverage() {
        let a = Arc::new(stroke(0.05, 0.5, [0.1, 0.2], [0.9, 0.3], 40));
        let b = Arc::new(Stroke { flow: 0.3, ..stroke(0.08, 0.8, [0.5, 0.1], [0.4, 0.9], 40) });
        let c = Arc::new(Stroke { erase: true, ..stroke(0.03, 0.2, [0.3, 0.2], [0.6, 0.6], 40) });
        let grown = |count: usize| Arc::new(Stroke { dabs: c.dabs[..count].to_vec(), ..(*c).clone() });
        let afresh = |strokes: &[Arc<Stroke>]| {
            let (w, h) = raster_size(1.5);
            let mut raster = Raster::blank(w, h);
            for stroke in strokes {
                raster.paint(stroke, 1.5, None);
            }
            raster
        };
        let mut rasters = Rasters::default();
        let two = rasters.raster(&[a.clone(), b.clone()], 1.5, None);
        assert_eq!((rasters.painted, rasters.dabbed), (2, 80));
        assert!(two.cover == afresh(&[a.clone(), b.clone()]).cover);
        // The third stroke begins on the kept map of the first two, and as it grows only its
        // new dabs are painted.
        for (count, painted, dabbed) in [(5, 3, 85), (10, 3, 90), (25, 3, 105), (40, 3, 120)] {
            let strokes = [a.clone(), b.clone(), grown(count)];
            let raster = rasters.raster(&strokes, 1.5, None);
            assert_eq!((rasters.painted, rasters.dabbed), (painted, dabbed), "after {count} dabs");
            assert!(raster.cover == afresh(&strokes).cover, "after {count} dabs");
            for (x, y) in [(0.31, 0.21), (0.45, 0.4), (0.5, 0.5), (0.9, 0.9), (0.02, 0.6)] {
                assert_eq!(raster.sample(x, y), afresh(&strokes).bounded().sample(x, y));
            }
        }
        // Asked for again, nothing is painted at all.
        let again = rasters.raster(&[a.clone(), b.clone(), c.clone()], 1.5, None);
        assert_eq!((rasters.painted, rasters.dabbed), (3, 120));
        assert!(again.cover == afresh(&[a.clone(), b.clone(), c.clone()]).cover);
        // With the map of the stroke so far gone (another stroke was painted since) and only
        // the map of the strokes before left, the last stroke is painted whole: one stroke.
        let other = Arc::new(stroke(0.02, 0.0, [0.7, 0.7], [0.8, 0.8], 5));
        rasters.raster(&[a.clone(), b.clone(), other], 1.5, None);
        rasters.maps.retain(|(_, raster)| raster.cover != again.cover);
        let whole = rasters.raster(&[a.clone(), b.clone(), c.clone()], 1.5, None);
        assert_eq!((rasters.painted, rasters.dabbed), (5, 165));
        assert!(whole.cover == again.cover);
        // A stroke that is not the last one with more dabs (here one of its dabs has moved)
        // is painted from its start.
        let mut nudged = (*c).clone();
        nudged.dabs[3].x += 0.01;
        let strokes = [a.clone(), b.clone(), Arc::new(nudged)];
        let raster = rasters.raster(&strokes, 1.5, None);
        assert_eq!((rasters.painted, rasters.dabbed), (6, 205));
        assert!(raster.cover == afresh(&strokes).cover);
        // The very first stroke grows the same way.
        let mut rasters = Rasters::default();
        for (count, dabbed) in [(1, 1), (2, 2), (30, 30)] {
            let first = [Arc::new(Stroke { dabs: a.dabs[..count].to_vec(), ..(*a).clone() })];
            assert!(rasters.raster(&first, 1.5, None).cover == afresh(&first).cover);
            assert_eq!(rasters.dabbed, dabbed);
        }
        // The same strokes on an image of another shape are another map.
        assert_eq!(raster_size(1.5), (1024, 683));
        assert_eq!(raster_size(2.0 / 3.0), (683, 1024));
        assert!(rasters.maps.len() <= RASTERS_KEPT);
    }

    /// A photo of two flat colours meeting half-way across.
    fn two_colours(w: u32, h: u32) -> SourceImage {
        let rgb = (0..w * h).flat_map(|i| if i % w < w / 2 { [200u8, 60, 50] } else { [40, 90, 210] }).collect();
        SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
    }

    #[test]
    fn auto_mask_does_not_spill_over_an_edge() {
        let photo = two_colours(400, 200);
        // Down the left side of the edge, the brush reaching well across it.
        let plain = stroke(0.06, 0.2, [0.48, 0.2], [0.48, 0.8], 30);
        let auto = Stroke { dabs: plain.dabs.iter().map(|dab| Dab { like: Some([200, 60, 50]), ..*dab }).collect(), ..plain.clone() };
        let weight = |stroke: &Stroke, guide: Option<&SourceImage>, x: f32| Field::new(&Masks { masks: vec![mask("m", vec![brush(vec![stroke.clone()])], &[])] }, 2.0, guide).weight(0, x, 0.5);
        assert!(weight(&plain, Some(&photo), 0.46) > 0.99 && weight(&plain, Some(&photo), 0.52) > 0.99);
        assert!(weight(&auto, Some(&photo), 0.46) > 0.99, "{}", weight(&auto, Some(&photo), 0.46));
        assert!(weight(&auto, Some(&photo), 0.497) > 0.99);
        assert!(weight(&auto, Some(&photo), 0.503) < 0.01 && weight(&auto, Some(&photo), 0.52) == 0.0);
        // The same photo at another size gives the same mask.
        let small = two_colours(100, 50);
        for x in [0.44, 0.47, 0.497, 0.503, 0.53] {
            assert!(close(weight(&auto, Some(&photo), x), weight(&auto, Some(&small), x), 0.01), "at {x}");
        }
        // Another photo gives another: here one that is the dab's colour all over.
        let flat = SourceImage { rgb: [200u8, 60, 50].repeat(400 * 200), ..two_colours(400, 200) };
        assert!(weight(&auto, Some(&flat), 0.52) > 0.99);
        // Without a photo to go by, auto mask paints like any brush.
        assert!(weight(&auto, None, 0.52) > 0.99);
        // Colours close to the dab's are painted, far ones not, with a step between.
        let guide = Guide { rgb: vec![200, 60, 50, 210, 70, 60, 230, 85, 75, 40, 90, 210] };
        let alike: Vec<f32> = (0..4).map(|i| guide.alike(i, [200, 60, 50])).collect();
        assert!(alike[0] == 1.0 && alike[1] == 1.0 && alike[2] > 0.0 && alike[2] < 1.0 && alike[3] == 0.0, "{alike:?}");
    }

    #[test]
    fn an_empty_set_is_none_and_equal_masks_share_a_handle() {
        assert_eq!(MaskSet::of(Masks::default()), MaskSet::NONE);
        assert_eq!(MaskSet::transient(Masks::default()), MaskSet::NONE);
        assert_eq!(MaskSet::default(), MaskSet::NONE);
        assert!(MaskSet::NONE.is_none() && MaskSet::NONE.get().is_empty());
        // Built twice from scratch (so no stroke is shared), the content is the same set.
        let (a, b) = (MaskSet::of(three()), MaskSet::of(three()));
        assert_eq!(a, b);
        assert!(!a.is_none());
        assert_eq!(*a.get(), three().canonical());
        assert!(Arc::ptr_eq(&a.get(), &b.get()));
        // Any change is another set.
        let mut other = three();
        other.masks[0].adjust.set(Local::Exposure, 1.01);
        let mut renamed = three();
        renamed.masks[1].name = "Clouds".into();
        let mut moved = three();
        if let Shape::Brush { strokes } = &mut moved.masks[2].components[0].shape {
            Arc::make_mut(&mut strokes[0]).dabs[7].y += 0.001;
        }
        let ids = [a, MaskSet::of(other), MaskSet::of(renamed), MaskSet::of(moved)];
        for (i, one) in ids.iter().enumerate() {
            assert!(ids[i + 1..].iter().all(|another| another != one));
        }
        // The id is a hash of the content alone: this one is the same in every run.
        let fixed = Masks { masks: vec![mask("Sky", vec![linear([0.5, 0.25], [0.5, 0.5])], &[(Local::Exposure, -1.0)])] };
        assert_eq!(MaskSet::of(fixed.clone()).to_hex(), format!("{:016x}", fixed.hash()));
        assert_eq!(MaskSet::of(fixed).to_hex(), "d0c475dfdf14a228");
        // A handle reads back from its id, and an id nobody has seen is no masks.
        assert_eq!(MaskSet::from_hex(&a.to_hex()), a);
        assert_eq!(MaskSet::from_hex("0123456789abcdef"), MaskSet::NONE);
        assert_eq!(MaskSet::from_hex("not an id"), MaskSet::NONE);
    }

    /// Dab positions are kept on the grid they are stored on, and odd numbers are put right.
    #[test]
    fn a_set_is_kept_in_its_canonical_form() {
        let odd = Stroke { feather: 1.7, flow: f32::NAN, density: -0.5, radius: -1.0, ..stroke(0.05, 0.5, [0.123_456_7, 0.5], [0.3, 0.987_654_3], 4) };
        let masks = Masks { masks: vec![mask("m", vec![brush(vec![odd]), radial([0.5, f32::INFINITY], [-0.2, 0.2], 10.0, 3.0)], &[])] };
        let kept = MaskSet::of(masks.clone()).get();
        let Shape::Brush { strokes } = &kept.masks[0].components[0].shape else { panic!() };
        assert_eq!((strokes[0].feather, strokes[0].flow, strokes[0].density, strokes[0].radius), (1.0, 0.0, 0.0, 0.0));
        for dab in &strokes[0].dabs {
            assert_eq!(((dab.x * GRID).round() / GRID, (dab.y * GRID).round() / GRID), (dab.x, dab.y));
        }
        assert!((strokes[0].dabs[0].x - 0.123_456_7).abs() < 1.0 / GRID);
        assert_eq!(kept.masks[0].components[1].shape, Shape::Radial { centre: [0.5, 0.0], radius: [0.0, 0.2], angle: 10.0, feather: 1.0 });
        // Canonical masks stay as they are, strokes and all.
        let again = (*kept).clone().canonical();
        assert_eq!(again, *kept);
        let Shape::Brush { strokes: same } = &again.masks[0].components[0].shape else { panic!() };
        assert!(Arc::ptr_eq(&same[0], &strokes[0]));
        assert_eq!(MaskSet::of(masks), MaskSet::of(again));
    }

    #[test]
    fn transient_sets_are_let_go_after_sixteen_newer_ones_unless_kept_for_good() {
        let one = |i: usize| Masks { masks: vec![mask("m", vec![linear([0.0, 0.0], [0.001 * (i + 1) as f32, 1.0])], &[])] };
        // A table of its own, so other tests' sets don't count.
        let mut table = Table::default();
        let first = table.intern(one(0), false);
        let kept = table.intern(one(1), false);
        assert_eq!(table.intern(one(1), true), kept);
        for i in 2..17 {
            table.intern(one(i), false);
        }
        // Fifteen newer than the first: still there. One more, and it is let go.
        assert_eq!(table.get(first).as_deref(), Some(&one(0)));
        table.intern(one(17), false);
        assert!(table.get(first).is_none());
        for i in 18..60 {
            table.intern(one(i), false);
        }
        // The one also interned for good outlives them all; so does one made transient
        // after it was kept.
        assert_eq!(table.get(kept).as_deref(), Some(&one(1)));
        assert_eq!(table.intern(one(1), false), kept);
        for i in 60..90 {
            table.intern(one(i), false);
        }
        assert!(table.get(kept).is_some());
        assert_eq!(table.sets.len(), 1 + TRANSIENT);
        // Making a transient set again makes it the newest.
        let again = table.intern(one(74), false);
        for i in 100..115 {
            table.intern(one(i), false);
        }
        assert!(table.get(again).is_some());

        // Through the handles: a set that was let go reads as empty, and doesn't panic.
        let handle = MaskSet::transient(one(1000));
        assert!(!handle.is_none());
        for i in 1001..1020 {
            MaskSet::transient(one(i));
        }
        assert!(handle.get().is_empty());
        assert_eq!(MaskSet::from_hex(&handle.to_hex()), MaskSet::NONE);
        // Committed, it is there again under the same handle.
        assert_eq!(MaskSet::of(one(1000)), handle);
        assert_eq!(*handle.get(), one(1000));
    }

    #[test]
    fn masks_round_trip_through_json() {
        let mut masks = three();
        masks.masks[0].on = false;
        masks.masks[1].invert = true;
        masks.masks[1].components.push(Component { blend: Blend::Subtract, invert: true, ..radial([0.2, 0.3], [0.1, 0.25], -32.5, 0.35) });
        masks.masks[1].components.push(Component { blend: Blend::Intersect, ..linear([0.1, 0.9], [0.7, 0.2]) });
        let auto = Stroke { erase: true, flow: 0.35, density: 0.8, dabs: vec![Dab { x: 0.25, y: 0.5, like: Some([1, 2, 255]) }, Dab { x: 1.02, y: -0.01, like: None }], ..stroke(0.031, 0.45, [0.0; 2], [0.0; 2], 0) };
        if let Shape::Brush { strokes } = &mut masks.masks[2].components[0].shape {
            strokes.push(Arc::new(auto));
        }
        for local in Local::ALL {
            masks.masks[2].adjust.set(local, if local == Local::Exposure { 0.37 } else { 13.0 });
        }
        let masks = masks.canonical();
        let json = masks.to_json();
        assert_eq!(Masks::from_json(&json), masks);
        // As text too, and with the list on its own.
        let text = json.to_string();
        assert_eq!(Masks::from_json(&serde_json::from_str(&text).unwrap()), masks);
        assert_eq!(Masks::from_json(&json["masks"]), masks);
        assert_eq!(MaskSet::of(Masks::from_json(&json)), MaskSet::of(masks));
        // Numbers are written shortly, dabs as whole steps.
        assert!(text.contains("\"radius\":0.031") && text.contains("\"angle\":-32.5") && text.contains("\"exposure\":0.37"), "{text}");
        assert!(text.contains("\"like\":[66303,-1]") && text.contains("\"off\":true"), "{text}");
        assert_eq!(Masks::default().to_json(), json!({ "masks": [] }));
    }

    #[test]
    fn malformed_json_is_dropped_without_a_panic() {
        for junk in [json!(null), json!(7), json!("masks"), json!({}), json!({ "masks": 5 }), json!({ "masks": [1, "two", null, [], {}] })] {
            let masks = Masks::from_json(&junk);
            // An object is a mask, if an empty one; nothing else is.
            assert!(masks.masks.iter().all(|mask| mask.components.is_empty() && mask.adjust.is_zero()), "{junk}");
            assert!(masks.masks.len() <= 1);
        }
        let masks = Masks::from_json(&json!({ "masks": [{
            "name": 12, "off": "yes", "adjust": { "exposure": 99, "vibrance": 5, "tint": "pink", "noise": 20 },
            "components": [
                { "kind": "ellipse" },
                { "kind": "linear", "from": [0.1, 0.2] },
                { "kind": "linear", "from": [0.1, 0.2], "to": [0.3, "x"] },
                { "kind": "radial", "centre": [0.5, 0.5], "radius": [0.1, 0.2, 0.3] },
                { "kind": "radial", "centre": [0.5, 0.5], "radius": [0.1, 0.2], "blend": "multiply" },
                { "kind": "brush", "strokes": "none" },
                { "kind": "linear", "from": [0.1, 0.2], "to": [0.3, 0.4], "blend": "subtract" },
                { "kind": "brush", "strokes": [
                    7, { "dabs": [1, 2] }, { "radius": "wide", "dabs": [] },
                    { "radius": 0.1, "feather": 5, "dabs": [100, 200, "x", 5, 300, 1e30, 7], "like": [-1, "red", 99999999] }
                ] }
            ]
        }] }));
        assert_eq!(masks.masks.len(), 1);
        let mask = &masks.masks[0];
        assert!(mask.name.is_empty() && mask.on && !mask.invert);
        assert_eq!((mask.adjust.get(Local::Exposure), mask.adjust.get(Local::Noise), mask.adjust.get(Local::Tint)), (4.0, 20.0, 0.0));
        assert_eq!(mask.components.len(), 2);
        assert_eq!(mask.components[0], Component { blend: Blend::Subtract, ..linear([0.1, 0.2], [0.3, 0.4]) });
        let Shape::Brush { strokes } = &mask.components[1].shape else { panic!() };
        assert_eq!(strokes.len(), 1);
        assert_eq!((strokes[0].radius, strokes[0].feather, strokes[0].flow, strokes[0].density), (0.1, 1.0, 1.0, 1.0));
        // The pair with a word in it is dropped; the one off the scale is held to it; the odd
        // number at the end has no partner.
        assert_eq!(strokes[0].dabs, [Dab { x: 100.0 / GRID, y: 200.0 / GRID, like: None }, Dab { x: 300.0 / GRID, y: 2.0, like: None }]);
        // What was kept can be weighed.
        let field = Field::new(&masks, 1.5, None);
        assert!(field.weight(0, 0.0, 0.0).is_finite());
    }

    /// The form a photo's row keeps: each set once, each stroke once.
    #[test]
    fn stored_sets_hold_each_stroke_once_and_come_back_by_their_ids() {
        let strokes: Vec<Arc<Stroke>> = (0..4).map(|i| Arc::new(stroke(0.03, 0.5, [0.1, 0.11 + 0.2 * i as f32], [0.9, 0.11 + 0.2 * i as f32], 25))).collect();
        let upto = |count: usize| {
            let mut masks = three();
            masks.masks[2].components[0].shape = Shape::Brush { strokes: strokes[..count].to_vec() };
            MaskSet::of(masks)
        };
        let sets: Vec<MaskSet> = (1..=4).map(upto).collect();
        // Sets named twice, no masks, and a set that was let go add nothing.
        let gone = MaskSet(0x1234);
        let stored = stored(sets.iter().copied().chain([MaskSet::NONE, sets[0], gone])).unwrap();
        assert_eq!(stored["strokes"].as_array().unwrap().len(), 4);
        assert_eq!(stored["sets"].as_object().unwrap().len(), 4);
        assert_eq!(stored["sets"][sets[3].to_hex()][2]["components"][0]["strokes"], json!([0, 1, 2, 3]));
        assert!(super::stored([MaskSet::NONE, gone]).is_none());
        // Read back (here under ids another build might have given them), the ids resolve
        // to the same sets.
        let mut renamed = stored.clone();
        let table = renamed["sets"].as_object_mut().unwrap();
        let list = table.remove(&sets[1].to_hex()).unwrap();
        table.insert("00000000deadbeef".into(), list);
        restore(&renamed);
        assert_eq!(MaskSet::from_hex("00000000deadbeef"), sets[1]);
        assert_eq!(MaskSet::from_hex(&sets[3].to_hex()), sets[3]);
        // Junk in a row is dropped.
        restore(&json!({ "strokes": 4, "sets": { "zz": [], "12": "x", "0000000000000abc": [{ "components": [{ "kind": "brush", "strokes": [9, "a"] }] }] } }));
        let odd = MaskSet::from_hex("0000000000000abc");
        assert_eq!(odd.get().masks[0].components[0].shape, Shape::Brush { strokes: vec![] });
        restore(&json!([1, 2, 3]));
    }

    // --- Found things and ranges (L27) ---------------------------------------------------

    /// A map `w` × `h` whose bytes are `value(x, y)`.
    pub(crate) fn map_of(w: u32, h: u32, value: impl Fn(u32, u32) -> u8) -> Map {
        Map { width: w, height: h, data: (0..w * h).map(|i| value(i % w, i / w)).collect() }
    }

    /// The left half of the photo, as something found in it.
    pub(crate) fn left_half(w: u32, h: u32) -> Component {
        let map = put_map(map_of(w, h, |x, _| if x < w / 2 { 255 } else { 0 }));
        Component { shape: Shape::Detected { what: Detect::Subject, map: Some(map), of: "a photo".into() }, blend: Blend::Add, invert: false }
    }

    pub(crate) fn range(range: Range) -> Component {
        Component { shape: Shape::Range { range, map: None, of: String::new() }, blend: Blend::Add, invert: false }
    }

    /// A photo `w` × `h` whose pixels are `colour(x, y)`.
    pub(crate) fn photo_of(w: u32, h: u32, colour: impl Fn(u32, u32) -> [u8; 3]) -> SourceImage {
        let rgb = (0..w * h).flat_map(|i| colour(i % w, i / w)).collect();
        SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
    }

    fn weigh_on(components: Vec<Component>, photo: Option<&SourceImage>, x: f32, y: f32) -> f32 {
        let aspect = photo.map_or(1.5, |photo| photo.width as f32 / photo.height as f32);
        Field::new(&Masks { masks: vec![mask("m", components, &[])] }, aspect, photo).weight(0, x, y)
    }

    #[test]
    fn a_found_thing_weighs_what_its_map_says() {
        let found = || left_half(64, 48);
        // All of it on the left, none on the right, half on the seam between two map pixels.
        assert_eq!((weigh(vec![found()], 0.2, 0.5), weigh(vec![found()], 0.8, 0.5)), (1.0, 0.0));
        assert_eq!((weigh(vec![found()], 0.0, 0.0), weigh(vec![found()], 1.0, 1.0)), (1.0, 0.0));
        assert!(close(weigh(vec![found()], 0.5, 0.3), 0.5, 1e-5));
        assert!(close(weigh(vec![found()], 0.5 - 0.25 / 64.0, 0.3), 0.75, 1e-4));
        // A soft map is read between its pixels.
        let ramp = put_map(map_of(3, 1, |x, _| [0, 100, 250][x as usize]));
        let soft = |x: f32| weigh(vec![Component { shape: Shape::Detected { what: Detect::Sky, map: Some(ramp), of: String::new() }, ..found() }], x, 0.5);
        assert!(close(soft(0.5), 100.0 / 255.0, 1e-5) && close(soft(1.0 / 3.0), 50.0 / 255.0, 1e-4) && close(soft(0.99), 250.0 / 255.0, 1e-5));
        // Not found yet, or a map nobody has: nothing.
        let without = |map: Option<MapId>| Component { shape: Shape::Detected { what: Detect::Subject, map, of: "a photo".into() }, ..found() };
        assert_eq!(weigh(vec![without(None)], 0.2, 0.5), 0.0);
        assert_eq!(weigh(vec![without(Some(MapId(0x0bad_0bad_0bad)))], 0.2, 0.5), 0.0);
        // It joins the other kinds as they join each other.
        let circle = || radial([0.5, 0.5], [0.3, 0.3], 0.0, 1.0);
        let line = || brush(vec![stroke(0.05, 0.5, [0.1, 0.5], [0.9, 0.5], 60)]);
        let as_blend = |component: Component, blend: Blend, invert: bool| Component { blend, invert, ..component };
        for (x, y) in [(0.3, 0.5), (0.7, 0.5), (0.4, 0.4), (0.6, 0.62), (0.1, 0.1), (0.5, 0.52)] {
            let (f, c, l) = (weigh(vec![found()], x, y), weigh(vec![circle()], x, y), weigh(vec![line()], x, y));
            assert!(close(weigh(vec![circle(), as_blend(found(), Blend::Add, false)], x, y), 1.0 - (1.0 - c) * (1.0 - f), 1e-6));
            assert!(close(weigh(vec![circle(), as_blend(found(), Blend::Subtract, false)], x, y), c * (1.0 - f), 1e-6));
            assert!(close(weigh(vec![circle(), as_blend(found(), Blend::Intersect, false)], x, y), c * f, 1e-6));
            assert!(close(weigh(vec![found(), as_blend(line(), Blend::Subtract, false)], x, y), f * (1.0 - l), 1e-6));
            assert!(close(weigh(vec![found(), as_blend(line(), Blend::Intersect, true)], x, y), f * (1.0 - l), 1e-6));
            assert!(close(weigh(vec![as_blend(found(), Blend::Add, true)], x, y), 1.0 - f, 1e-6));
            let mut turned = mask("m", vec![found(), as_blend(circle(), Blend::Intersect, false)], &[]);
            turned.invert = true;
            assert!(close(Field::new(&Masks { masks: vec![turned] }, 1.5, None).weight(0, x, y), 1.0 - f * c, 1e-6));
        }
        // Names for the panel and the catalog.
        let hair = Shape::Detected { what: Detect::Person(crate::imaging::detect::Part::Hair), map: None, of: String::new() };
        assert_eq!((found().shape.kind(), found().shape.label(), hair.label()), ("detected", "Subject", "Hair"));
    }

    /// Three flat greys side by side: 0.2, 0.5 and 0.7 of full brightness.
    fn three_greys() -> SourceImage {
        photo_of(300, 200, |x, _| [[51, 128, 179][(x / 100) as usize]; 3])
    }

    #[test]
    fn a_luminance_range_picks_by_brightness_and_feathers_in_brightness() {
        // A dark half and a bright half: the bright half is picked, whole.
        let halves = photo_of(300, 200, |x, _| if x < 150 { [40, 44, 38] } else { [215, 210, 200] });
        let bright = || vec![range(Range::Luminance { low: 0.6, high: 1.0, feather: 0.0 })];
        for (x, y) in [(0.05, 0.1), (0.3, 0.9), (0.49, 0.5)] {
            assert_eq!(weigh_on(bright(), Some(&halves), x, y), 0.0);
            assert_eq!(weigh_on(bright(), Some(&halves), 1.0 - x, y), 1.0);
        }
        // The dark half, and nothing when the band is between the two.
        assert_eq!(weigh_on(vec![range(Range::Luminance { low: 0.0, high: 0.3, feather: 0.0 })], Some(&halves), 0.2, 0.5), 1.0);
        assert_eq!(weigh_on(vec![range(Range::Luminance { low: 0.4, high: 0.6, feather: 0.0 })], Some(&halves), 0.2, 0.5), 0.0);
        assert_eq!(weigh_on(vec![range(Range::Luminance { low: 0.4, high: 0.6, feather: 0.0 })], Some(&halves), 0.8, 0.5), 0.0);
        // Feather is a fall in brightness: 0.2 below a band that starts at 0.7, with a
        // feather of 0.4, is half-way down; 0.5 below is gone. In space the edge stays where
        // the photo has it: each grey weighs the same right up to its border.
        let greys = three_greys();
        let soft = |x: f32| weigh_on(vec![range(Range::Luminance { low: 0.7, high: 1.0, feather: 0.4 })], Some(&greys), x, 0.5);
        assert_eq!((soft(0.1), soft(0.9)), (0.0, 1.0));
        assert!(close(soft(0.5), 0.5, 0.02), "{}", soft(0.5));
        for (inside, edge) in [(0.1, 0.33), (0.5, 0.337), (0.5, 0.663), (0.9, 0.67), (0.9, 0.999)] {
            assert_eq!(soft(edge), soft(inside), "at {edge}");
        }
        // Falling off above the band as well as below it: the grey 0.15 above is nearer
        // than the one 0.25 below.
        let middle = |x: f32| weigh_on(vec![range(Range::Luminance { low: 0.45, high: 0.55, feather: 0.4 })], Some(&greys), x, 0.5);
        assert!(middle(0.5) == 1.0 && middle(0.1) > 0.1 && middle(0.1) < middle(0.9) && middle(0.9) < 0.9, "{} {}", middle(0.1), middle(0.9));
        // The same photo at another size gives the same mask; without a photo, nothing.
        let small = photo_of(90, 60, |x, _| [[51, 128, 179][(x / 30) as usize]; 3]);
        for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
            assert_eq!(weigh_on(vec![range(Range::Luminance { low: 0.7, high: 1.0, feather: 0.4 })], Some(&small), x, 0.5), soft(x));
        }
        assert_eq!(weigh_on(bright(), None, 0.8, 0.5), 0.0);
        assert_eq!(range(Range::Luminance { low: 0.0, high: 1.0, feather: 0.0 }).shape.label(), "Luminance range");
    }

    #[test]
    fn a_colour_range_picks_colours_like_the_one_given_and_tolerance_widens_it() {
        // Four stripes: a blue, a paler and greener blue, an orange, and the first blue a
        // little darker.
        let (blue, sky, orange, shaded) = ([40u8, 90, 210], [90u8, 160, 220], [230u8, 140, 40], [37u8, 84, 195]);
        let photo = photo_of(400, 200, |x, _| [blue, sky, orange, shaded][(x / 100) as usize]);
        let like = |tolerance: f32, stripe: usize| weigh_on(vec![range(Range::Colour { like: blue, tolerance })], Some(&photo), 0.125 + 0.25 * stripe as f32, 0.5);
        // A narrow band of one hue: the blue and its darker side, not the paler blue.
        assert_eq!((like(0.1, 0), like(0.1, 3), like(0.1, 1), like(0.1, 2)), (1.0, 1.0, 0.0, 0.0));
        // A broad family: every blue, and still no orange.
        assert_eq!((like(0.5, 0), like(0.5, 1), like(0.5, 3), like(0.5, 2)), (1.0, 1.0, 1.0, 0.0));
        // Wider and wider, never narrower.
        let mut last = [0.0f32; 4];
        for step in 0..=20 {
            let now = [0, 1, 2, 3].map(|stripe| like(step as f32 / 20.0, stripe));
            assert!((0..4).all(|i| now[i] >= last[i]), "{now:?} after {last:?}");
            last = now;
        }
        assert_eq!(last, [1.0; 4], "a tolerance of 1 is everything");
        // None at all: that colour only. A few levels off is already partly out.
        let near = photo_of(40, 20, |x, _| if x < 20 { blue } else { [48, 98, 200] });
        let exact = |x: f32| weigh_on(vec![range(Range::Colour { like: blue, tolerance: 0.0 })], Some(&near), x, 0.5);
        assert!(exact(0.25) == 1.0 && exact(0.75) < 0.6, "{}", exact(0.75));
        // The distances behind it: no two colours are further apart than a tolerance of 1
        // reaches, and the stripes are as far from the blue as the docs say tolerances reach.
        let to_linear: Vec<f32> = (0..256).map(|i| crate::imaging::develop::srgb_to_linear(i as f32 / 255.0)).collect();
        let apart = |a: [u8; 3], b: [u8; 3]| (0..3).map(|c| (oklab(a, &to_linear)[c] - oklab(b, &to_linear)[c]).powi(2)).sum::<f32>().sqrt();
        let corners: Vec<[u8; 3]> = (0..8).map(|i| [(i & 1) * 255, (i >> 1 & 1) * 255, (i >> 2 & 1) * 255].map(|c| c as u8)).collect();
        let furthest = corners.iter().flat_map(|a| corners.iter().map(|b| apart(*a, *b))).fold(0.0, f32::max);
        assert!(furthest > 0.6 && furthest < colour_reach(1.0).0, "{furthest}");
        assert!(apart(blue, shaded) < colour_reach(0.1).0 && apart(blue, sky) > colour_reach(0.1).1 && apart(blue, sky) < colour_reach(0.5).0 && apart(blue, orange) > colour_reach(0.5).1);
        assert_eq!(weigh_on(vec![range(Range::Colour { like: blue, tolerance: 0.5 })], None, 0.1, 0.5), 0.0);
    }

    #[test]
    fn a_depth_range_picks_a_band_of_its_depth_map() {
        // Nearest at the left, farthest at the right.
        let ramp = put_map(map_of(256, 4, |x, _| x as u8));
        let depth = |near: f32, far: f32, feather: f32, map: Option<MapId>| vec![Component { shape: Shape::Range { range: Range::Depth { near, far, feather }, map, of: "a photo".into() }, blend: Blend::Add, invert: false }];
        let near = |x: f32| weigh(depth(0.0, 0.3, 0.1, Some(ramp)), x, 0.5);
        assert_eq!((near(0.02), near(0.15), near(0.29), near(0.45), near(0.9)), (1.0, 1.0, 1.0, 0.0, 0.0));
        // Half-way through the feather beyond the far end.
        assert!(close(near(0.35 + 0.5 / 256.0), 0.5, 0.03), "{}", near(0.35));
        // A band in the middle falls off on both sides; a hard one doesn't fall at all.
        let middle = |x: f32| weigh(depth(0.4, 0.6, 0.2, Some(ramp)), x, 0.5);
        assert!(middle(0.5) == 1.0 && middle(0.1) == 0.0 && middle(0.9) == 0.0 && middle(0.3) > 0.2 && middle(0.3) < 0.8 && close(middle(0.3), middle(0.7 + 1.0 / 256.0), 0.03));
        assert_eq!((weigh(depth(0.4, 0.6, 0.0, Some(ramp)), 0.38, 0.5), weigh(depth(0.4, 0.6, 0.0, Some(ramp)), 0.42, 0.5)), (0.0, 1.0));
        // Without its depth map a depth range weighs nothing, with or without the photo.
        assert_eq!(weigh(depth(0.0, 1.0, 0.0, None), 0.2, 0.5), 0.0);
        assert_eq!(weigh_on(depth(0.0, 1.0, 0.0, None), Some(&three_greys()), 0.2, 0.5), 0.0);
        assert_eq!((depth(0.0, 1.0, 0.0, None)[0].shape.kind(), depth(0.0, 1.0, 0.0, None)[0].shape.label()), ("range", "Depth range"));
    }

    #[test]
    fn maps_are_kept_by_their_content_and_findings_by_source_and_thing() {
        let _alone = alone();
        let blob = || map_of(40, 30, |x, y| ((x * 7 + y * 13) % 256) as u8);
        let (a, b) = (put_map(blob()), put_map(blob()));
        assert_eq!(a, b);
        assert_eq!(*map(a).unwrap(), blob());
        // Another map, or the same bytes in another shape, is another id.
        let other = put_map(map_of(40, 30, |x, y| ((x * 7 + y * 13 + 1) % 256) as u8));
        let turned = put_map(Map { width: 30, height: 40, data: blob().data });
        assert!(a != other && a != turned && other != turned);
        // The id is a hash of the content, the same in every run.
        assert_eq!(put_map(map_of(2, 2, |x, y| (x + 2 * y) as u8 * 80)).to_hex(), "14a82b7f48b30835");
        assert_eq!(MapId::from_hex(&a.to_hex()), Some(a));
        assert_eq!((MapId::from_hex("not an id"), MapId::from_hex("")), (None, None));
        // A map that isn't whole is made whole; one with no size can't be sampled.
        let short = put_map(Map { width: 4, height: 2, data: vec![9, 9, 9] });
        assert_eq!(map(short).unwrap().data, [9, 9, 9, 0, 0, 0, 0, 0]);
        let empty = put_map(Map { width: 0, height: 5, data: vec![1, 2, 3] });
        assert_eq!(weigh(vec![Component { shape: Shape::Detected { what: Detect::Sky, map: Some(empty), of: String::new() }, blend: Blend::Add, invert: false }], 0.5, 0.5), 0.0);
        // A map nobody put is not to be had.
        assert!(map(MapId(0x0bad_0bad_0bad_0001)).is_none());
        // More maps than are kept unpacked: the first still comes back, from its packed form.
        for i in 0..MAPS_OPEN as u32 + 4 {
            put_map(map_of(16, 16, |x, y| (x * y + i * 3 + 100) as u8));
        }
        assert_eq!(*map(a).unwrap(), blob());

        // Findings: by the source and the thing.
        let (photo, sky) = ("findings test: IMG_1.jpg|12|34", Detect::Sky.key());
        assert_eq!(known_map(photo, &sky), None);
        learn_map(photo, &sky, a);
        learn_map(photo, "depth", other);
        assert_eq!((known_map(photo, &sky), known_map(photo, "depth")), (Some(a), Some(other)));
        assert_eq!((known_map(photo, &Detect::Subject.key()), known_map("findings test: another photo", &sky)), (None, None));
        // Found again, the newer map stands; what a catalog remembers doesn't replace it.
        learn_map(photo, &sky, turned);
        recall_map(photo, &sky, a);
        assert_eq!(known_map(photo, &sky), Some(turned));
        recall_map("findings test: from a catalog", &sky, a);
        assert_eq!(known_map("findings test: from a catalog", &sky), Some(a));
        // Forgotten, it is to be looked for afresh; the map itself stays, and so do the others.
        forget_map(photo, &sky);
        assert_eq!((known_map(photo, &sky), known_map(photo, "depth")), (None, Some(other)));
        assert_eq!(*map(turned).unwrap(), Map { width: 30, height: 40, data: blob().data });
        forget_map(photo, &sky);
        forget_map("findings test: never seen", &sky);
        learn_map(photo, &sky, a);
        assert_eq!(known_map(photo, &sky), Some(a));
        // The catalog is told all of it, in order.
        let (log, upto) = learned_since(0);
        assert_eq!(upto, log.len());
        let mine: Vec<_> = log.into_iter().filter(|(of, _, _)| of == photo).map(|(_, key, id)| (key, id)).collect();
        assert_eq!(mine, [(sky.clone(), Some(a)), ("depth".into(), Some(other)), (sky.clone(), Some(turned)), (sky.clone(), None), (sky.clone(), None), (sky, Some(a))]);
    }

    /// What a stored map takes: a hard-edged half and a soft blob, at the size maps are.
    #[test]
    fn a_stored_map_is_a_small_png() {
        let half = map_of(1024, 683, |x, _| if x < 512 { 255 } else { 0 });
        let blob = map_of(1024, 683, |x, y| {
            let (dx, dy) = ((x as f32 - 500.0) / 260.0, (y as f32 - 340.0) / 200.0);
            (255.0 * smooth(1.6 - 1.6 * (dx * dx + dy * dy).sqrt())) as u8
        });
        let ramp = map_of(1024, 683, |x, y| ((x + y) / 7) as u8);
        for (name, map, most) in [("a hard-edged half", &half, 6_000), ("a soft blob", &blob, 60_000), ("a ramp, as depth is", &ramp, 10_000)] {
            let packed = Packed { width: map.width, height: map.height, png: Arc::new(pack(map)) };
            println!("{name}: {} bytes as PNG ({} unpacked)", packed.png.len(), map.data.len());
            assert!(!packed.png.is_empty() && packed.png.len() < most, "{name}: {} bytes", packed.png.len());
            assert_eq!(unpack(&packed).as_ref(), Some(map));
        }
        // Bytes that aren't the map they claim to be are no map.
        let wrong = Packed { width: 5, height: 5, png: Arc::new(pack(&map_of(4, 4, |_, _| 7))) };
        assert!(unpack(&wrong).is_none() && unpack(&Packed { width: 4, height: 4, png: Arc::new(vec![1, 2, 3]) }).is_none());
    }

    /// The new kinds are part of a set's content and of its JSON; sets of the old kinds keep
    /// the ids they have in existing catalogs.
    #[test]
    fn found_things_and_ranges_round_trip_through_json_and_old_ids_stand() {
        let map = put_map(map_of(8, 6, |x, y| (x * 30 + y) as u8));
        let found = |what: Detect, map: Option<MapId>, of: &str| Component { shape: Shape::Detected { what, map, of: of.into() }, blend: Blend::Add, invert: false };
        let masks = Masks {
            masks: vec![
                mask("Sky", vec![found(Detect::Sky, Some(map), "IMG_1.jpg|100|200"), Component { blend: Blend::Subtract, invert: true, ..found(Detect::Person(crate::imaging::detect::Part::Hair), None, "") }], &[(Local::Exposure, -0.5)]),
                mask("Thing", vec![found(Detect::Object { rect: [0.1, 0.2, 0.55, 0.9] }, Some(map), "s"), linear([0.1, 0.1], [0.4, 0.8])], &[]),
                mask(
                    "Ranges",
                    vec![
                        range(Range::Luminance { low: 0.25, high: 0.75, feather: 0.1 }),
                        Component { blend: Blend::Intersect, ..range(Range::Colour { like: [12, 200, 255], tolerance: 0.35 }) },
                        Component { shape: Shape::Range { range: Range::Depth { near: 0.0, far: 0.4, feather: 0.05 }, map: Some(map), of: "IMG_1.jpg|100|200".into() }, blend: Blend::Subtract, invert: false },
                    ],
                    &[(Local::Saturation, 20.0)],
                ),
            ],
        }
        .canonical();
        let json = masks.to_json();
        let text = json.to_string();
        assert_eq!(Masks::from_json(&serde_json::from_str(&text).unwrap()), masks);
        assert_eq!(MaskSet::of(Masks::from_json(&json)), MaskSet::of(masks.clone()));
        assert!(text.contains(&format!("\"map\":\"{}\"", map.to_hex())) && text.contains("\"what\":\"person-hair\"") && text.contains("\"of\":\"IMG_1.jpg|100|200\""), "{text}");
        assert!(text.contains("\"range\":\"colour\"") && text.contains("\"like\":[12,200,255]") && text.contains("\"tolerance\":0.35") && text.contains("\"far\":0.4"), "{text}");
        assert_eq!(masks.maps(), [map, map, map]);
        // The catalog's form of a row carries them too.
        let set = MaskSet::of(masks.clone());
        let row = stored([set]).unwrap();
        assert_eq!(row["sets"][set.to_hex()][0]["components"][0]["map"], json!(map.to_hex()));
        // The map, the source and the thing are each part of the content.
        let changed = |change: &dyn Fn(&mut Masks)| {
            let mut other = masks.clone();
            change(&mut other);
            MaskSet::of(other)
        };
        let ids = [
            set,
            changed(&|m| m.masks[0].components[0].shape = found(Detect::Sky, None, "IMG_1.jpg|100|200").shape),
            changed(&|m| m.masks[0].components[0].shape = found(Detect::Sky, Some(map), "IMG_2.jpg|100|200").shape),
            changed(&|m| m.masks[0].components[0].shape = found(Detect::Subject, Some(map), "IMG_1.jpg|100|200").shape),
            changed(&|m| m.masks[2].components[0].shape = range(Range::Luminance { low: 0.25, high: 0.75, feather: 0.2 }).shape),
            changed(&|m| m.masks[2].components[1].shape = range(Range::Colour { like: [12, 200, 254], tolerance: 0.35 }).shape),
            changed(&|m| m.masks[2].components[0].shape = range(Range::Depth { near: 0.25, far: 0.75, feather: 0.1 }).shape),
        ];
        for (i, one) in ids.iter().enumerate() {
            assert!(ids[i + 1..].iter().all(|another| another != one), "{i}");
        }
        // Canonical: shares held to 0..1, an object's box as finely as its key.
        let odd = Masks { masks: vec![mask("m", vec![range(Range::Luminance { low: -1.0, high: 7.0, feather: f32::NAN }), found(Detect::Object { rect: [0.123_456, 0.2, 1.5, 0.9] }, None, "")], &[])] }.canonical();
        assert_eq!(odd.masks[0].components[0].shape, range(Range::Luminance { low: 0.0, high: 1.0, feather: 0.0 }).shape);
        assert_eq!(odd.masks[0].components[1].shape, found(Detect::Object { rect: [0.1235, 0.2, 1.0, 0.9] }, None, "").shape);
        assert_eq!(Masks::from_json(&odd.to_json()), odd);

        // Sets of the old three kinds have the ids they always had.
        let old = Masks { masks: vec![mask("Sky", vec![linear([0.5, 0.25], [0.5, 0.5])], &[(Local::Exposure, -1.0)])] };
        assert_eq!(MaskSet::of(old).to_hex(), "d0c475dfdf14a228");
        // A radial, a linear and four brush strokes: the set, and the id it was stored under
        // by the build before found things and ranges existed.
        let mut before = three();
        before.masks[0].adjust.set(Local::Exposure, 1.0);
        before.masks[2].components[0] = brush((0..4).map(|i| stroke(0.03, 0.5, [0.35, 0.55 + 0.07 * i as f32], [0.85, 0.57 + 0.07 * i as f32], 40)).collect());
        assert_eq!(MaskSet::of(before).to_hex(), "0c7bb2d7605fb86e");

        // Malformed: the component is dropped, the rest of the mask stays.
        let read = Masks::from_json(&json!({ "masks": [{ "name": "m", "components": [
            { "kind": "detected" },
            { "kind": "detected", "what": "the moon" },
            { "kind": "detected", "what": 7, "map": "abc" },
            { "kind": "range" },
            { "kind": "range", "range": "hue", "low": 0.1, "high": 0.2 },
            { "kind": "range", "range": "luminance", "low": "dark", "high": 0.2 },
            { "kind": "range", "range": "colour", "like": [1, 2], "tolerance": 0.2 },
            { "kind": "range", "range": "colour", "like": [1, 2, 300], "tolerance": 0.2 },
            { "kind": "range", "range": "colour", "like": [1, 2, 3] },
            { "kind": "range", "range": "depth", "near": 0.1 },
            { "kind": "detected", "what": "sky", "map": "not hex", "of": 12 },
            { "kind": "range", "range": "luminance", "low": 0.5, "high": 3, "map": 5 },
            { "kind": "range", "range": "depth", "near": 0.1, "far": 0.2, "feather": "soft", "map": "00000000000000ff" }
        ] }] }));
        let kept: Vec<&Shape> = read.masks[0].components.iter().map(|c| &c.shape).collect();
        assert_eq!(kept.len(), 3);
        assert_eq!(*kept[0], found(Detect::Sky, None, "").shape);
        assert_eq!(*kept[1], range(Range::Luminance { low: 0.5, high: 1.0, feather: 0.0 }).shape);
        assert_eq!(*kept[2], Shape::Range { range: Range::Depth { near: 0.1, far: 0.2, feather: 0.0 }, map: Some(MapId(0xff)), of: String::new() });
        assert!(Field::new(&read, 1.5, None).weight(0, 0.5, 0.5).is_finite());
    }
}
