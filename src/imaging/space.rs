//! The colour spaces developed pixels are written in.
//!
//! The pipeline's own values follow the sRGB tone curve but are not held to 0..1: a colour
//! outside sRGB has a channel below 0 or above 1 (extended sRGB, as scRGB and macOS's
//! "extended" spaces have it), so the working space has no gamut of its own to clip to. A
//! [`Target`] is where finished pixels go: sRGB (they are clamped, as they always were), or a
//! space given by its primaries and tone curves: an export's colour space, the display the
//! window is on, the space soft proofing starts from.
//!
//! The window's layer is told that its pixels are in the display's own colour space
//! (`crate::display`), so what is painted goes to the display as it is, and photos are
//! written for the display here: [`display`] is the target for the one the window is on.

use std::sync::{Arc, OnceLock};
#[cfg(not(test))]
use std::sync::RwLock;

use super::output::ColorSpace;
use super::par_lines;

/// Steps in a tone curve's table.
pub const STEPS: usize = 4096;

struct Wide {
    name: String,
    /// What tells one space from another: a hash of what it was made from.
    key: u64,
    /// Linear sRGB, in any range, to the target's linear light.
    matrix: [[f32; 3]; 3],
    /// For each channel, the target's code value (0 to 1) for linear light, at `STEPS + 1`
    /// evenly spaced square roots of it.
    curves: [Vec<f32>; 3],
    /// A soft proof the pixels go through on their way, in place of the matrix and curves:
    /// its table takes the pipeline's values to the display. With `true`, what comes out is
    /// not the proof but whether the destination can hold the colour (white where it can't).
    proof: Option<(Arc<super::proof::Proof>, bool)>,
}

/// Where developed pixels are going: the colour space their bytes are written in.
#[derive(Clone)]
pub struct Target(Option<Arc<Wide>>);

impl Default for Target {
    fn default() -> Target {
        Target::SRGB
    }
}

impl PartialEq for Target {
    fn eq(&self, other: &Target) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => a.key == b.key,
            _ => false,
        }
    }
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Target({})", self.name())
    }
}

fn hash(bytes: &[u8]) -> u64 {
    // FNV-1a: only to tell profiles apart.
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The sRGB tone curve's table: linear light for 0 to 1 in `STEPS` steps.
fn decode_table() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| (0..=STEPS + 1).map(|i| super::develop::srgb_to_linear(i as f32 / STEPS as f32)).collect())
}

/// An sRGB-encoded value in any range to linear light: the curve mirrored below zero.
#[inline]
pub fn decode(v: f32) -> f32 {
    let a = v.abs();
    let light = if a < 1.0 {
        let place = a * STEPS as f32;
        let i = place as usize;
        let table = decode_table();
        table[i] + (table[i + 1] - table[i]) * (place - i as f32)
    } else if a.is_finite() {
        super::develop::srgb_to_linear(a)
    } else {
        0.0
    };
    if v < 0.0 { -light } else { light }
}

// Linear-light matrices formed from sRGB and ROMM RGB primaries with a common D50 white.
pub(super) const TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529277, 0.33015444, 0.14056857],
    [0.09836588, 0.8734708, 0.02816338],
    [0.01687532, 0.11765937, 0.86546525],
];
pub(super) const FROM_PROPHOTO: [[f32; 3]; 3] = [
    [2.034381, -0.72763556, -0.30674523],
    [-0.22882578, 1.2317424, -0.00291672],
    [-0.00855879, -0.15326664, 1.1618255],
];

pub(super) fn matrix_rgb(m: [[f32; 3]; 3], [r, g, b]: [f32; 3]) -> [f32; 3] {
    m.map(|[x, y, z]| x * r + y * g + z * b)
}

impl Target {
    /// sRGB: the pipeline's own encoding, clamped to what sRGB holds.
    pub const SRGB: Target = Target(None);

    fn new(name: String, key: u64, matrix: [[f64; 3]; 3], curves: [Vec<f32>; 3]) -> Target {
        Target(Some(Arc::new(Wide { name, key, matrix: matrix.map(|row| row.map(|v| v as f32)), curves, proof: None })))
    }

    /// The display, by way of a soft proof: finished pixels are what `proof` shows for them.
    /// The proof is read from the pipeline's own values, before anything is rounded. (The
    /// GPU pipeline has no such table and leaves these to the CPU.)
    pub fn proofed(proof: Arc<super::proof::Proof>) -> Target {
        Target::through(proof, false, "Proof")
    }

    /// A map of what a soft proof's destination can't hold: white there, black elsewhere.
    pub fn gamut_of(proof: Arc<super::proof::Proof>) -> Target {
        Target::through(proof, true, "Gamut")
    }

    fn through(proof: Arc<super::proof::Proof>, map: bool, name: &str) -> Target {
        let curve = srgb_curve().to_vec();
        let same = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        // (The proof lives as long as the target, so its address tells it from any other.)
        let key = (hash(&(Arc::as_ptr(&proof) as usize).to_le_bytes()) & !1) | map as u64;
        Target(Some(Arc::new(Wide { name: name.to_string(), key, matrix: same, curves: [curve.clone(), curve.clone(), curve], proof: Some((proof, map)) })))
    }

    /// Whether pixels go through a soft proof's table on their way ([`Self::proofed`]).
    pub fn through_table(&self) -> bool {
        self.0.as_ref().is_some_and(|wide| wide.proof.is_some())
    }

    /// The space an ICC profile describes, when it is a matrix of primaries and three tone
    /// curves (displays' and working spaces' profiles are). `None` for one built on tables.
    pub fn from_icc(icc: &[u8]) -> Option<Target> {
        let (name, matrix, curves) = super::proof::matrix_profile(icc, STEPS)?;
        Some(Target::new(name, hash(icc), matrix, curves))
    }

    /// An export's colour space, by the profile macOS embeds for it.
    pub fn of(space: ColorSpace) -> Target {
        static SPACES: OnceLock<Vec<(ColorSpace, Target)>> = OnceLock::new();
        if space == ColorSpace::Srgb {
            return Target::SRGB;
        }
        let spaces = SPACES.get_or_init(|| {
            ColorSpace::ALL.iter().filter(|s| **s != ColorSpace::Srgb).filter_map(|&s| Some((s, Target::from_icc(&named_icc(s)?)?))).collect()
        });
        spaces.iter().find(|(s, _)| *s == space).map(|(_, target)| target.clone()).unwrap_or(Target::SRGB)
    }

    /// A wide space for tests to develop into: Rec. 2020's primaries under the sRGB tone
    /// curve.
    #[cfg(test)]
    pub fn proofing() -> Target {
        static SPACE: OnceLock<Target> = OnceLock::new();
        SPACE
            .get_or_init(|| {
                let curve = srgb_curve().to_vec();
                Target::new("Proofing".to_string(), 1, super::proof::proofing_matrix(), [curve.clone(), curve.clone(), curve])
            })
            .clone()
    }

    /// Point Colour reads ROMM primaries with an sRGB transfer curve for sampling.
    pub(crate) fn point_colour_reference() -> Target {
        static REFERENCE: OnceLock<Target> = OnceLock::new();
        REFERENCE.get_or_init(|| {
            let matrix = TO_PROPHOTO.map(|row| row.map(f64::from));
            let curve = srgb_curve().to_vec();
            Target::new("Point Colour input".into(), 2, matrix, [curve.clone(), curve.clone(), curve])
        }).clone()
    }

    pub fn is_srgb(&self) -> bool {
        self.0.is_none()
    }

    pub fn name(&self) -> &str {
        self.0.as_ref().map_or("sRGB", |wide| wide.name.as_str())
    }

    /// The matrix from linear sRGB to this target's linear light; `None` for sRGB.
    pub fn matrix(&self) -> Option<&[[f32; 3]; 3]> {
        self.0.as_ref().map(|wide| &wide.matrix)
    }

    /// The tone curves' tables (see [`STEPS`]): for channel `c`, the code value for linear
    /// light `x` is read at `sqrt(x) * STEPS`, between the two entries around it. `None` for
    /// sRGB.
    pub fn curves(&self) -> Option<&[Vec<f32>; 3]> {
        self.0.as_ref().map(|wide| &wide.curves)
    }

    /// One finished pixel, from the pipeline's values (sRGB-encoded, any range) to this
    /// target's code values, held to 0..1. For sRGB this is the clamp alone.
    #[inline]
    pub(crate) fn from_srgb_codes(&self, rgb: [u8; 3]) -> [u8; 3] {
        self.encode(rgb.map(|value| f32::from(value) / 255.0))
            .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    pub fn encode(&self, v: [f32; 3]) -> [f32; 3] {
        match &self.0 {
            None => v.map(|c| c.clamp(0.0, 1.0)),
            Some(wide) => match &wide.proof {
                None => wide.encode(v.map(decode)),
                Some((proof, false)) => proof.shown(v),
                Some((proof, true)) => [if proof.outside(v) { 1.0 } else { 0.0 }; 3],
            },
        }
    }

    /// As [`Self::encode`], from linear sRGB light.
    #[inline]
    pub fn encode_linear(&self, light: [f32; 3]) -> [f32; 3] {
        match &self.0 {
            None => light.map(|c| super::develop::encode_srgb(c.clamp(0.0, 1.0))),
            Some(wide) if wide.proof.is_some() => self.encode(light.map(|c| if c < 0.0 { -super::develop::encode_srgb(-c) } else { super::develop::encode_srgb(c) })),
            Some(wide) => wide.encode(light),
        }
    }

    /// Linear sRGB light as this target's own linear light, not held to any range. With
    /// [`Self::code`] after it this is [`Self::encode_linear`]; apart, something can be done
    /// in between (a table of these can be read between its nodes, which a table of code
    /// values can't where the gamut ends).
    #[inline]
    pub fn light(&self, light: [f32; 3]) -> [f32; 3] {
        match &self.0 {
            None => light,
            Some(wide) => {
                let m = &wide.matrix;
                [0, 1, 2].map(|c| m[c][0] * light[0] + m[c][1] * light[1] + m[c][2] * light[2])
            }
        }
    }

    /// This target's own linear light as its code values, held to 0..1.
    #[inline]
    pub fn code(&self, own: [f32; 3]) -> [f32; 3] {
        match &self.0 {
            None => {
                let curve = srgb_curve();
                own.map(|x| read(curve, x))
            }
            Some(wide) => [0, 1, 2].map(|c| read(&wide.curves[c], own[c])),
        }
    }

    /// 8-bit sRGB pixels (blue, green, red and a fourth byte left alone) to this target, in
    /// place: for images that were developed for sRGB.
    pub fn convert_bgra(&self, bgra: &mut [u8], width: usize) {
        self.convert(bgra, width, 2);
    }

    /// As [`Self::convert_bgra`], for pixels with red first.
    pub fn convert_rgba(&self, rgba: &mut [u8], width: usize) {
        self.convert(rgba, width, 0);
    }

    fn convert(&self, pixels: &mut [u8], width: usize, red: usize) {
        let Some(wide) = &self.0 else { return };
        let light: Vec<f32> = (0..256).map(|i| super::develop::srgb_to_linear(i as f32 / 255.0)).collect();
        let blue = 2 - red;
        par_lines(pixels, width.max(1) * 4, |_, lines| {
            for pixel in lines.chunks_exact_mut(4) {
                let out = wide.encode([light[pixel[red] as usize], light[pixel[1] as usize], light[pixel[blue] as usize]]);
                pixel[red] = (out[0] * 255.0 + 0.5) as u8;
                pixel[1] = (out[1] * 255.0 + 0.5) as u8;
                pixel[blue] = (out[2] * 255.0 + 0.5) as u8;
            }
        });
    }
}

/// The other way round from a [`Target`]: a file's code values, in the colour space its
/// profile says they are in, as linear sRGB light. For reading a file that isn't sRGB's
/// (where ImageIO isn't there to do it).
// (On a Mac only the tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub struct Reader {
    /// For each channel, the space's own linear light at each 16-bit code value.
    light: [Vec<f32>; 3],
    /// The space's own linear light to linear sRGB.
    matrix: [[f32; 3]; 3],
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
impl Reader {
    /// For pixels in the space this ICC profile describes. `None` for a profile that is no
    /// matrix of primaries with tone curves (a printer's, say), and for one that is sRGB's
    /// to within what 16 bits can tell apart: those pixels are read as sRGB anyway.
    pub fn of(icc: &[u8]) -> Option<Reader> {
        let (_, matrix, curves) = super::proof::matrix_profile(icc, STEPS)?;
        let identity = (0..3).all(|r| (0..3).all(|c| (matrix[r][c] - f64::from(u8::from(r == c))).abs() < 2e-3));
        let srgb = srgb_curve();
        if identity && curves.iter().all(|curve| curve.iter().zip(srgb).all(|(a, b)| (a - b).abs() < 2e-3)) {
            return None;
        }
        let back = super::proof::inverse(&matrix)?;
        // A curve's table gives the code value at each square root of light, and rises
        // with it: where a code value falls between two entries is the root it came from.
        let light = curves.map(|curve| {
            let mut at = 0;
            (0..=u16::MAX)
                .map(|code| {
                    let code = f32::from(code) / 65535.0;
                    while at < STEPS && curve[at + 1] < code {
                        at += 1;
                    }
                    let (low, high) = (curve[at], curve[(at + 1).min(STEPS)]);
                    let between = if high > low { ((code - low) / (high - low)).clamp(0.0, 1.0) } else { 0.0 };
                    let root = (at as f32 + between) / STEPS as f32;
                    root * root
                })
                .collect()
        });
        Some(Reader { light, matrix: back.map(|row| row.map(|v| v as f32)) })
    }

    /// One pixel's 16-bit code values as linear sRGB light. Colours sRGB can't hold have a
    /// channel below 0 or above 1.
    #[inline]
    pub fn linear(&self, code: [u16; 3]) -> [f32; 3] {
        let own = [0, 1, 2].map(|c| self.light[c][usize::from(code[c])]);
        let m = &self.matrix;
        [0, 1, 2].map(|r| m[r][0] * own[0] + m[r][1] * own[1] + m[r][2] * own[2])
    }
}

/// A tone curve's table read at linear light `x`, held to 0..1.
#[inline]
pub(super) fn read(curve: &[f32], x: f32) -> f32 {
    // A NaN falls to 0 here, as a negative does.
    let place = if x > 0.0 { x.min(1.0).sqrt() * STEPS as f32 } else { 0.0 };
    let i = (place as usize).min(STEPS - 1);
    (curve[i] + (curve[i + 1] - curve[i]) * (place - i as f32)).clamp(0.0, 1.0)
}

/// The sRGB tone curve as a table of the kind every target has.
pub(super) fn srgb_curve() -> &'static [f32] {
    static CURVE: OnceLock<Vec<f32>> = OnceLock::new();
    CURVE.get_or_init(|| {
        (0..=STEPS)
            .map(|i| {
                let root = i as f32 / STEPS as f32;
                super::develop::encode_srgb(root * root)
            })
            .collect()
    })
}

impl Wide {
    #[inline]
    fn encode(&self, light: [f32; 3]) -> [f32; 3] {
        let m = &self.matrix;
        [0, 1, 2].map(|c| read(&self.curves[c], m[c][0] * light[0] + m[c][1] * light[1] + m[c][2] * light[2]))
    }
}

/// The display the window is on. sRGB until the app says otherwise.
#[cfg(not(test))]
static DISPLAY: RwLock<Target> = RwLock::new(Target::SRGB);

// Tests run side by side in one process: each has a display of its own (the test executor
// runs an app's background work on the test's thread), so one that changes it changes it
// for nobody else.
#[cfg(test)]
thread_local! {
    static DISPLAY: std::cell::RefCell<Target> = const { std::cell::RefCell::new(Target::SRGB) };
}

/// The target for what is painted in the window.
#[cfg(not(test))]
pub fn display() -> Target {
    DISPLAY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
pub fn display() -> Target {
    DISPLAY.with(|display| display.borrow().clone())
}

/// Paint for `target` from now on. Returns whether that is a change.
#[cfg(not(test))]
pub fn set_display(target: Target) -> bool {
    let mut display = DISPLAY.write().unwrap_or_else(|e| e.into_inner());
    let changed = *display != target;
    *display = target;
    changed
}

#[cfg(test)]
pub fn set_display(target: Target) -> bool {
    DISPLAY.with(|display| display.replace(target.clone()) != target)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    use core_foundation::base::TCFType;
    use core_foundation::data::{CFData, CFDataRef};
    use core_graphics::color_space::{CGColorSpace, kCGColorSpaceAdobeRGB1998, kCGColorSpaceDisplayP3, kCGColorSpaceROMMRGB, kCGColorSpaceSRGB};
    use foreign_types::ForeignType;

    use super::ColorSpace;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCopyICCData(space: *const c_void) -> CFDataRef;
        fn CGDisplayCopyColorSpace(display: u32) -> *const c_void;
        fn CGColorSpaceRelease(space: *const c_void);
    }

    fn icc_of(space: *const c_void) -> Option<Vec<u8>> {
        // SAFETY: `space` is a live colour space; the data follows the create rule.
        unsafe {
            let data = CGColorSpaceCopyICCData(space);
            (!data.is_null()).then(|| CFData::wrap_under_create_rule(data).bytes().to_vec())
        }
    }

    pub fn named_icc(space: ColorSpace) -> Option<Vec<u8>> {
        // SAFETY: framework constants.
        let name = unsafe {
            match space {
                ColorSpace::Srgb => kCGColorSpaceSRGB,
                ColorSpace::DisplayP3 => kCGColorSpaceDisplayP3,
                ColorSpace::AdobeRgb => kCGColorSpaceAdobeRGB1998,
                ColorSpace::ProPhoto => kCGColorSpaceROMMRGB,
            }
        };
        icc_of(CGColorSpace::create_with_name(name)?.as_ptr() as *const c_void)
    }

    pub fn display_icc(display: u32) -> Option<Vec<u8>> {
        // SAFETY: an unknown display gives null; a colour space returned is ours to release.
        unsafe {
            let space = CGDisplayCopyColorSpace(display);
            if space.is_null() {
                return None;
            }
            let icc = icc_of(space);
            CGColorSpaceRelease(space);
            icc
        }
    }
}

/// The ICC profile macOS embeds for an export colour space.
#[cfg(target_os = "macos")]
pub fn named_icc(space: ColorSpace) -> Option<Vec<u8>> {
    mac::named_icc(space)
}

/// Where the system has none to give: a profile made here, with the space's own primaries,
/// white and tone curve.
#[cfg(not(target_os = "macos"))]
pub fn named_icc(space: ColorSpace) -> Option<Vec<u8>> {
    made_icc(space)
}

// (On a Mac only the tests use it.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn made_icc(space: ColorSpace) -> Option<Vec<u8>> {
    use moxcms::ColorProfile;
    let profile = match space {
        ColorSpace::Srgb => ColorProfile::new_srgb(),
        ColorSpace::DisplayP3 => ColorProfile::new_display_p3(),
        ColorSpace::AdobeRgb => ColorProfile::new_adobe_rgb(),
        ColorSpace::ProPhoto => ColorProfile::new_pro_photo_rgb(),
    };
    profile.encode().ok()
}

/// The ICC profile of a display, by its Core Graphics id.
#[cfg(target_os = "macos")]
pub fn display_icc(display: u32) -> Option<Vec<u8>> {
    mac::display_icc(display)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(v: [f32; 3]) -> [i32; 3] {
        v.map(|c| (c * 255.0 + 0.5) as i32)
    }

    /// A file's code values read back through its profile are the light that was written:
    /// what [`Target`] wrote for a colour, [`Reader`] reads as that colour again. A space's
    /// own red, past sRGB's, reads as light sRGB can't hold. And sRGB's own profile needs
    /// no reader.
    #[test]
    fn a_profiles_pixels_read_back_as_the_light_written() {
        assert!(Reader::of(&made_icc(ColorSpace::Srgb).unwrap()).is_none());
        assert!(Reader::of(b"not a profile").is_none());
        for space in [ColorSpace::DisplayP3, ColorSpace::AdobeRgb, ColorSpace::ProPhoto] {
            let icc = made_icc(space).unwrap();
            let (target, reader) = (Target::from_icc(&icc).unwrap(), Reader::of(&icc).expect("a wide space"));
            let mut worst = 0.0f32;
            for light in [[0.5, 0.5, 0.5], [0.02, 0.01, 0.03], [0.9, 0.1, 0.05], [0.2, 0.7, 0.4], [1.0, 1.0, 1.0], [0.6, 0.03, 0.1]] {
                let code = target.encode_linear(light).map(|v| (v * 65535.0 + 0.5) as u16);
                let back = reader.linear(code);
                worst = (0..3).map(|c| (back[c] - light[c]).abs()).fold(worst, f32::max);
            }
            assert!(worst < 2e-3, "{space:?}: read back {worst} out");
        }
        // Display P3's own red is past sRGB's: negative green and blue as sRGB light.
        let red = Reader::of(&made_icc(ColorSpace::DisplayP3).unwrap()).unwrap().linear([65535, 0, 0]);
        assert!(red[0] > 1.1 && red[1] < -0.02 && red[2] < 0.0, "{red:?}");
    }

    /// The profiles made here, for where the system has none to give, are the spaces the
    /// system's are: a colour written through one is within a level of the same colour
    /// written through the other, inside sRGB and outside it.
    #[cfg(target_os = "macos")]
    #[test]
    fn profiles_made_here_are_the_systems_spaces() {
        for space in ColorSpace::ALL {
            let made = Target::from_icc(&made_icc(space).expect("a profile is made for every space")).expect("and read back");
            let system = Target::from_icc(&mac::named_icc(space).unwrap()).unwrap();
            let mut worst = 0.0f32;
            for i in 0..=1000 {
                // Light from a little below nothing to past white, each channel on its own walk.
                let t = i as f32 / 1000.0;
                let light = [t * 1.3 - 0.15, (t * 7.0).fract() * 1.2 - 0.1, (t * 13.0).fract() * 1.1 - 0.05];
                let (a, b) = (made.encode_linear(light), system.encode_linear(light));
                worst = (0..3).map(|c| (a[c] - b[c]).abs()).fold(worst, f32::max);
            }
            println!("{space:?}: made and system profiles differ by at most {:.2} of 255", worst * 255.0);
            assert!(worst * 255.0 < 1.0, "{space:?}: {} levels apart", worst * 255.0);
        }
    }

    /// sRGB's own profile is no change; Display P3 holds sRGB's red inside it and its own
    /// red at the corner, which sRGB could only write with channels out of range.
    #[test]
    fn spaces_come_from_their_profiles() {
        let srgb = Target::from_icc(&named_icc(ColorSpace::Srgb).unwrap()).unwrap();
        for v in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.5, 0.5, 0.5], [1.0, 0.0, 0.0], [0.2, 0.7, 0.4], [0.02, 0.01, 0.03]] {
            let (ours, plain) = (levels(srgb.encode(v)), levels(Target::SRGB.encode(v)));
            assert!((0..3).all(|c| (ours[c] - plain[c]).abs() <= 1), "{v:?}: {ours:?} for {plain:?}");
        }
        let p3 = Target::of(ColorSpace::DisplayP3);
        assert!(!p3.is_srgb() && p3.name().contains("P3"), "{}", p3.name());
        // sRGB red in Display P3, as ColorSync has it: (234, 51, 35).
        let red = levels(p3.encode([1.0, 0.0, 0.0]));
        assert!((red[0] - 234).abs() <= 1 && (red[1] - 51).abs() <= 1 && (red[2] - 35).abs() <= 1, "{red:?}");
        // Display P3's red is linear sRGB (1.2249, -0.0421, -0.0197).
        let corner = levels(p3.encode_linear([1.2249, -0.0421, -0.0197]));
        assert!(corner[0] >= 254 && corner[1] <= 2 && corner[2] <= 2, "{corner:?}");
        // Greys stay grey in every space, and the ends stay the ends.
        for space in ColorSpace::ALL {
            let target = Target::of(space);
            assert_eq!(levels(target.encode([0.0; 3])), [0; 3], "{space:?}");
            assert_eq!(levels(target.encode([1.0; 3])), [255; 3], "{space:?}");
            let grey = levels(target.encode([0.5; 3]));
            assert!(grey[0] == grey[1] && grey[1] == grey[2], "{space:?}: {grey:?}");
        }
        // Adobe RGB's curve is a 2.2 power, so sRGB's middle grey sits a little lower; ProPhoto's is 1.8.
        assert_eq!(levels(Target::of(ColorSpace::AdobeRgb).encode([0.5; 3]))[0], 127);
        assert!(levels(Target::of(ColorSpace::ProPhoto).encode([0.5; 3]))[0] < 115);
    }

    /// The decode table agrees with the curve it stands for, and mirrors below zero.
    #[test]
    fn decoding_is_the_srgb_curve_either_side_of_zero() {
        for v in [0.0f32, 0.001, 0.04, 0.2, 0.5, 0.9, 0.9999, 1.0, 1.4] {
            let exact = crate::imaging::develop::srgb_to_linear(v);
            assert!((decode(v) - exact).abs() < 2e-6, "{v}: {} for {exact}", decode(v));
            assert_eq!(decode(-v), -decode(v));
        }
        assert_eq!(decode(f32::NAN), 0.0);
    }

    /// Whole images go the same way one pixel does, whichever order their bytes are in.
    #[test]
    fn images_convert_as_pixels_do() {
        let p3 = Target::of(ColorSpace::DisplayP3);
        let mut bgra = vec![0u8, 0, 255, 255, 40, 200, 90, 7];
        p3.convert_bgra(&mut bgra, 2);
        assert!((bgra[2] as i32 - 234).abs() <= 1 && (bgra[1] as i32 - 51).abs() <= 1 && (bgra[0] as i32 - 35).abs() <= 1, "{bgra:?}");
        assert_eq!((bgra[3], bgra[7]), (255, 7));
        let one = levels(p3.encode([90.0 / 255.0, 200.0 / 255.0, 40.0 / 255.0]));
        assert!((bgra[6] as i32 - one[0]).abs() <= 1 && (bgra[5] as i32 - one[1]).abs() <= 1 && (bgra[4] as i32 - one[2]).abs() <= 1);
        let mut same = vec![1u8, 2, 3, 4];
        Target::SRGB.convert_bgra(&mut same, 1);
        assert_eq!(same, [1, 2, 3, 4]);
    }

    /// This Mac's display has a profile that can be read, and it is a matrix one.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_main_display_has_a_profile() {
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGMainDisplayID() -> u32;
        }
        let Some(icc) = display_icc(unsafe { CGMainDisplayID() }) else { return };
        let target = Target::from_icc(&icc).expect("a display profile of primaries and curves");
        assert_eq!(levels(target.encode([1.0; 3])), [255; 3]);
        assert!(!target.name().is_empty());
        eprintln!("main display: {} — sRGB red there is {:?}", target.name(), levels(target.encode([1.0, 0.0, 0.0])));
    }
}
