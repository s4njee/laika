//! Effects (L22): the post-crop vignette's shape and style, and film grain.
//!
//! - **The vignette** darkens (or lightens) towards the edges of the crop. Midpoint says how
//!   far in it reaches, Feather how gradually it comes on, Roundness whether it follows the
//!   frame (negative: nearer a rectangle), an oval, or a circle (positive). Its style says how:
//!   *Paint overlay* mixes in black or white; *Color priority* dims or brightens the colours
//!   as they are; *Highlight priority* works on the light itself, as a change of exposure, so
//!   bright areas keep their strength longest. Highlights (for a darkening vignette in the last
//!   two styles) lets bright areas through.
//! - **Grain** is noise in the photo's brightness, strongest in the midtones. Its Size is in
//!   pixels of the original, so a preview a third the size shows it a third the size too, and
//!   weaker, as the export looks when it is shrunk; at 1:1 the preview and the export carry
//!   the same grain, pixel for pixel.
//!
//! The shapes and strengths are Laika's own, not Lightroom's.

use super::develop::{Developed, Developed16, Param, Settings};
use super::{noise, par_rows};

/// How the vignette changes a pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VignetteStyle {
    HighlightPriority,
    ColorPriority,
    /// What the vignette was before it had styles, and so the one a photo starts with.
    #[default]
    PaintOverlay,
}

impl VignetteStyle {
    pub const ALL: [VignetteStyle; 3] = [VignetteStyle::HighlightPriority, VignetteStyle::ColorPriority, VignetteStyle::PaintOverlay];

    pub fn id(self) -> &'static str {
        match self {
            VignetteStyle::HighlightPriority => "highlight",
            VignetteStyle::ColorPriority => "color",
            VignetteStyle::PaintOverlay => "paint",
        }
    }

    pub fn from_id(id: &str) -> Option<VignetteStyle> {
        VignetteStyle::ALL.into_iter().find(|style| style.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            VignetteStyle::HighlightPriority => "Highlight priority",
            VignetteStyle::ColorPriority => "Color priority",
            VignetteStyle::PaintOverlay => "Paint overlay",
        }
    }

    /// Camera Raw's `PostCropVignetteStyle` number.
    pub fn crs(self) -> u8 {
        match self {
            VignetteStyle::HighlightPriority => 1,
            VignetteStyle::ColorPriority => 2,
            VignetteStyle::PaintOverlay => 3,
        }
    }

    pub fn from_crs(value: u8) -> Option<VignetteStyle> {
        VignetteStyle::ALL.into_iter().find(|style| style.crs() == value)
    }
}

/// The Effects panel's settings that aren't sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectsSettings {
    /// The panel's switch: off leaves the vignette and the grain as set but applies neither.
    pub on: bool,
    pub style: VignetteStyle,
}

impl Default for EffectsSettings {
    fn default() -> Self {
        EffectsSettings { on: true, style: VignetteStyle::default() }
    }
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The post-crop vignette for one develop.
#[derive(Clone, Copy, Debug)]
pub struct Vignette {
    /// -1 (darkest) to 1 (lightest).
    pub(crate) amount: f32,
    /// Where it starts and where it is at full strength, as a distance from the crop's centre
    /// (1 at the middle of an edge).
    pub(crate) from: f32,
    pub(crate) to: f32,
    pub(crate) roundness: f32,
    pub(crate) highlights: f32,
    pub(crate) style: VignetteStyle,
}

impl Vignette {
    pub fn new(settings: &Settings) -> Option<Vignette> {
        let get = |p: Param| settings.get(p) / 100.0;
        let amount = get(Param::Vignette);
        if amount == 0.0 || !settings.effects.on {
            return None;
        }
        // At rest (Midpoint 50, Feather 50) it runs from half way out to well past the corner.
        let centre = 0.94 + (get(Param::VignetteMidpoint) - 0.5);
        let half = (0.88 * get(Param::VignetteFeather)).max(0.01);
        Some(Vignette {
            amount,
            from: centre - half,
            to: centre + half,
            roundness: get(Param::VignetteRoundness),
            highlights: get(Param::VignetteHighlights),
            style: settings.effects.style,
        })
    }

    /// How strongly the vignette acts (0 to 1) at a point of the crop: `(nx, ny)` run -1 to 1
    /// across and down it, and `aspect` is the crop's width over its height.
    #[inline]
    pub fn strength(&self, nx: f32, ny: f32, aspect: f32) -> f32 {
        let oval = (nx * nx + ny * ny).sqrt();
        let distance = if self.roundness > 0.0 {
            // Towards a circle: both directions measured with the same ruler.
            let (x, y) = (nx * aspect.sqrt(), ny / aspect.sqrt());
            oval + ((x * x + y * y).sqrt() - oval) * self.roundness
        } else if self.roundness < 0.0 {
            // Towards the frame's own rectangle.
            let power = 2.0 - self.roundness * 6.0;
            (nx.abs().powf(power) + ny.abs().powf(power)).powf(1.0 / power)
        } else {
            oval
        };
        smooth(self.from, self.to, distance) * self.amount.abs() * 0.9
    }

    /// A pixel's display colour with the vignette at strength `m` on it. Every style scales
    /// or mixes the channels as they are, below zero too, so a colour outside sRGB is dimmed
    /// or lightened without being pulled into it.
    #[inline]
    pub fn apply(&self, v: [f32; 3], m: f32) -> [f32; 3] {
        if m <= 0.0 {
            return v;
        }
        let darken = self.amount < 0.0;
        match self.style {
            VignetteStyle::PaintOverlay => v.map(|c| if darken { c * (1.0 - m) } else { c + (1.0 - c) * m }),
            style => {
                // Bright areas hold out against a darkening vignette as Highlights rises.
                let m = if darken { m * (1.0 - self.highlights * smooth(0.45, 0.95, super::develop::luma_in_range(v))) } else { m };
                if style == VignetteStyle::ColorPriority {
                    let k = if darken { 1.0 - m } else { 1.0 + m * 1.2 };
                    v.map(|c| c * k)
                } else {
                    // A change of exposure, in linear light: up to three stops down, two up.
                    let k = if darken { (-3.0 * m * std::f32::consts::LN_2).exp() } else { (2.0 * m * std::f32::consts::LN_2).exp() };
                    // Light below zero is scaled like the rest: through the curve mirrored.
                    let exposed = |c: f32| super::develop::encode_srgb(super::develop::srgb_to_linear(c) * k);
                    v.map(|c| if c < 0.0 { -exposed(-c) } else { exposed(c.max(0.0)) })
                }
            }
        }
    }
}

/// Film grain for one develop.
#[derive(Clone, Copy, Debug)]
pub struct Grain {
    pub(crate) amount: f32,
    /// The grain's size, in pixels of the original.
    pub(crate) size: f32,
    pub(crate) roughness: f32,
}

impl Grain {
    pub fn new(settings: &Settings) -> Option<Grain> {
        let get = |p: Param| settings.get(p) / 100.0;
        let amount = get(Param::GrainAmount);
        if amount <= 0.0 || !settings.effects.on {
            return None;
        }
        // Size 0 is a pixel's worth, 25 (where it rests) about two, 100 five.
        Some(Grain { amount, size: 1.0 + get(Param::GrainSize) * 4.0, roughness: get(Param::GrainRoughness) })
    }

    /// The grain at `(u, v)`, in pixels of the original from the corner of the output: what is
    /// added to a mid-grey pixel's brightness (display values, 0 to 1). `footprint` is how
    /// many pixels of the original one pixel being drawn covers: grain finer than that
    /// averages out, as it does when the full-size photo is shrunk.
    #[inline]
    pub fn at(&self, u: f32, v: f32, footprint: f32) -> f32 {
        let (x, y) = (u / self.size, v / self.size);
        // Clumps the grain's own size, and a finer, sharper layer that Roughness brings up.
        let soft = noise::value(x, y) - 0.5;
        let fine = noise::value(x * 2.9 + 31.7, y * 2.9 + 11.3) - 0.5;
        let coarse = noise::value(x * 0.37 + 5.1, y * 0.37 + 77.9) - 0.5;
        let grain = soft * (1.0 - 0.5 * self.roughness) + fine * (0.25 + self.roughness) + coarse * 0.5 * self.roughness;
        let seen = (self.size / footprint.max(1e-3)).min(1.0);
        grain * self.amount * 0.5 * seen
    }

    /// How much of the grain a pixel of this brightness shows: most in the midtones.
    #[inline]
    fn shows(l: f32) -> f32 {
        0.35 + 0.65 * 4.0 * l * (1.0 - l)
    }

    /// Lay the grain over a developed photo. `scale` is the photo's size over the original's,
    /// and `origin` where its first pixel sits in the output (the cropped photo), in its own
    /// pixels: a tile of a larger photo carries the grain of its own place in it.
    pub fn apply(&self, developed: &mut Developed, scale: f32, origin: (f32, f32)) {
        let (w, grain) = (developed.width as usize, *self);
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        par_rows(&mut developed.bgra, w * 4, |first, band| {
            for (r, row) in band.chunks_mut(w * 4).enumerate() {
                let v = ((first + r) as f32 + origin.1 + 0.5) / scale;
                for (x, p) in row.chunks_exact_mut(4).enumerate() {
                    let l = (0.0722 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.2126 * p[2] as f32) / 255.0;
                    let add = grain.at((x as f32 + origin.0 + 0.5) / scale, v, 1.0 / scale) * Grain::shows(l) * 255.0;
                    for c in &mut p[..3] {
                        *c = (*c as f32 + add + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        });
    }

    /// [`Self::apply`] for a 16-bit RGB photo (export).
    pub fn apply16(&self, developed: &mut Developed16, scale: f32) {
        self.apply16_at_range(developed, scale, false);
    }

    pub(crate) fn apply16_at_range(&self, developed: &mut Developed16, scale: f32, hdr: bool) {
        let (w, grain) = (developed.width as usize, *self);
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let threads = super::cores();
        let band = (developed.height as usize).div_ceil(threads).max(1);
        super::scope(|scope| {
            for (i, rows) in developed.rgb.chunks_mut(band * w * 3).enumerate() {
                scope.spawn(move || {
                    for (r, row) in rows.chunks_mut(w * 3).enumerate() {
                        let v = ((i * band + r) as f32 + 0.5) / scale;
                        for (x, p) in row.chunks_exact_mut(3).enumerate() {
                            let noise = grain.at((x as f32 + 0.5) / scale, v, 1.0 / scale);
                            if hdr {
                                let code = [p[0], p[1], p[2]].map(|c| super::develop::encode_srgb(super::hdr::unpack(c)));
                                let l = (0.2126 * code[0] + 0.7152 * code[1] + 0.0722 * code[2]).min(1.0);
                                let add = noise * Grain::shows(l);
                                for (c, before) in p.iter_mut().zip(code) {
                                    let light = super::develop::srgb_to_linear((before + add).max(0.0));
                                    *c = (super::hdr::pack(light) * 65535.0).round() as u16;
                                }
                            } else {
                                let l = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0;
                                let add = noise * Grain::shows(l) * 65535.0;
                                for c in p {
                                    *c = (*c as f32 + add + 0.5).clamp(0.0, 65535.0) as u16;
                                }
                            }
                        }
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::Histogram;

    fn with(values: &[(Param, f32)]) -> Vignette {
        Vignette::new(&Settings::default().with(values)).expect("a vignette")
    }

    /// At rest the vignette is what it was before it had a shape: the same falloff, mixed in
    /// as black or white.
    #[test]
    fn the_vignette_at_rest_is_the_one_photos_already_have() {
        assert!(Vignette::new(&Settings::default()).is_none());
        let dark = with(&[(Param::Vignette, -60.0)]);
        for (nx, ny) in [(0.0, 0.0), (0.4, 0.3), (0.8, 0.5), (1.0, 1.0), (0.2, 0.95)] {
            let before = smooth(0.5, 1.38, (nx * nx + ny * ny as f32).sqrt()) * 0.6 * 0.9;
            assert!((dark.strength(nx, ny, 1.5) - before).abs() < 1e-6);
        }
        assert_eq!(dark.apply([0.8, 0.5, 0.2], 0.25), [0.8 * 0.75, 0.5 * 0.75, 0.2 * 0.75]);
        let light = with(&[(Param::Vignette, 60.0)]);
        assert_eq!(light.apply([0.8, 0.5, 0.2], 0.5), [0.9, 0.75, 0.6]);
        // The Effects switch turns it off.
        let mut off = Settings::default().with(&[(Param::Vignette, -60.0)]);
        off.effects.on = false;
        assert!(Vignette::new(&off).is_none());
    }

    #[test]
    fn midpoint_feather_and_roundness_shape_it() {
        let at = |v: &Vignette, nx: f32, ny: f32| v.strength(nx, ny, 1.5);
        let rest = with(&[(Param::Vignette, -100.0)]);
        // A lower midpoint reaches further in; a higher one keeps to the corners.
        let (near, far) = (with(&[(Param::Vignette, -100.0), (Param::VignetteMidpoint, 10.0)]), with(&[(Param::Vignette, -100.0), (Param::VignetteMidpoint, 90.0)]));
        assert!(at(&near, 0.5, 0.0) > at(&rest, 0.5, 0.0) + 0.1 && at(&far, 1.0, 0.0) < at(&rest, 1.0, 0.0) - 0.1);
        // No feather is a hard edge: nothing just inside it, all of it just outside.
        let hard = with(&[(Param::Vignette, -100.0), (Param::VignetteFeather, 0.0)]);
        assert!(at(&hard, 0.9, 0.0) == 0.0 && (at(&hard, 0.99, 0.0) - 0.9).abs() < 1e-6);
        // Rounder: a circle on a wide crop reaches the short sides before the long ones.
        let round = with(&[(Param::Vignette, -100.0), (Param::VignetteRoundness, 100.0)]);
        assert!((at(&rest, 0.9, 0.0) - at(&rest, 0.0, 0.9)).abs() < 1e-6, "an oval treats both the same");
        assert!(at(&round, 0.9, 0.0) > at(&round, 0.0, 0.9) + 0.1);
        // Squarer: the corners are no further out than the middle of an edge.
        let square = with(&[(Param::Vignette, -100.0), (Param::VignetteRoundness, -100.0)]);
        assert!(at(&square, 0.9, 0.9) < at(&rest, 0.9, 0.9) - 0.1 && (at(&square, 0.9, 0.0) - at(&rest, 0.9, 0.0)).abs() < 1e-3);
    }

    #[test]
    fn the_styles_darken_differently() {
        let style = |style: VignetteStyle, highlights: f32| {
            let mut settings = Settings::default().with(&[(Param::Vignette, -80.0), (Param::VignetteHighlights, highlights)]);
            settings.effects.style = style;
            Vignette::new(&settings).unwrap()
        };
        let (bright, colour) = ([0.95, 0.93, 0.9], [0.7, 0.4, 0.2]);
        let paint = style(VignetteStyle::PaintOverlay, 100.0).apply(bright, 0.5);
        // Highlights lets a bright area through in the two styles that have it.
        for which in [VignetteStyle::ColorPriority, VignetteStyle::HighlightPriority] {
            let kept = style(which, 100.0).apply(bright, 0.5);
            let plain = style(which, 0.0).apply(bright, 0.5);
            assert!(kept[1] > plain[1] + 0.1 && kept[1] > paint[1] + 0.1, "{which:?}: {kept:?} against {plain:?}");
        }
        // Color priority keeps a colour's proportions; Highlight priority works on the light.
        let dimmed = style(VignetteStyle::ColorPriority, 0.0).apply(colour, 0.5);
        assert!((dimmed[0] / dimmed[2] - colour[0] / colour[2]).abs() < 1e-4);
        let exposed = style(VignetteStyle::HighlightPriority, 0.0).apply(colour, 0.5);
        assert!(exposed[1] < colour[1] && (exposed[0] / exposed[2] - colour[0] / colour[2]).abs() > 0.05);
        for which in VignetteStyle::ALL {
            assert_eq!((VignetteStyle::from_id(which.id()), VignetteStyle::from_crs(which.crs())), (Some(which), Some(which)));
        }
    }

    /// A colour outside sRGB (a channel below zero) is dimmed or lightened as it is, in every
    /// style: darkening scales it and leaves it outside, and Highlight priority's change of
    /// exposure treats light below zero as it treats the same light above.
    #[test]
    fn a_vignette_leaves_a_colour_outside_srgb_outside() {
        let style = |style: VignetteStyle, amount: f32| {
            let mut settings = Settings::default().with(&[(Param::Vignette, amount)]);
            settings.effects.style = style;
            Vignette::new(&settings).unwrap()
        };
        let wide = [0.9, -0.2, -0.1];
        for which in VignetteStyle::ALL {
            let dark = style(which, -80.0).apply(wide, 0.5);
            assert!(dark[0] < wide[0] && dark[1] < 0.0 && dark[1] > wide[1] && dark[2] < 0.0 && dark[2] > wide[2], "{which:?}: {dark:?}");
        }
        assert_eq!(style(VignetteStyle::PaintOverlay, -80.0).apply(wide, 0.5), [0.45, -0.1, -0.05]);
        assert_eq!(style(VignetteStyle::ColorPriority, 80.0).apply(wide, 0.5), wide.map(|c| c * 1.6));
        // Mixing white in is the one thing that brings such a colour inside, and it is not held back.
        let lighter = style(VignetteStyle::PaintOverlay, 80.0).apply(wide, 0.5);
        assert!((0..3).all(|c| (lighter[c] - [0.95, 0.4, 0.45][c]).abs() < 1e-6), "{lighter:?}");
        // Highlight priority: the same either side of zero, and unchanged from zero up.
        for amount in [-80.0, 80.0] {
            let exposure = style(VignetteStyle::HighlightPriority, amount);
            let (below, above) = (exposure.apply(wide, 0.5), exposure.apply([0.9, 0.2, 0.1], 0.5));
            assert_eq!(below, [above[0], -above[1], -above[2]]);
            assert!(exposure.apply([0.9, -1e-6, 0.1], 0.5)[1].abs() < 1e-4);
        }
    }

    fn grey(w: u32, h: u32) -> Developed {
        Developed { width: w, height: h, bgra: [128u8, 128, 128, 255].repeat((w * h) as usize), histogram: Histogram::empty() }
    }

    fn spread(d: &Developed) -> f32 {
        let values: Vec<f32> = d.bgra.chunks_exact(4).map(|p| p[1] as f32).collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32).sqrt()
    }

    /// How alike neighbouring pixels are: near 1 for soft clumps, near 0 for salt and pepper.
    fn alike(d: &Developed) -> f32 {
        let w = d.width as usize;
        let at = |i: usize| d.bgra[i * 4 + 1] as f32 - 128.0;
        let (mut both, mut own) = (0.0f32, 0.0f32);
        for i in 0..d.bgra.len() / 4 - 1 {
            if (i + 1) % w != 0 {
                both += at(i) * at(i + 1);
                own += at(i) * at(i);
            }
        }
        both / own.max(1e-6)
    }

    #[test]
    fn grain_follows_its_sliders() {
        assert!(Grain::new(&Settings::default()).is_none());
        let grained = |values: &[(Param, f32)]| {
            let mut d = grey(240, 160);
            Grain::new(&Settings::default().with(values)).expect("grain").apply(&mut d, 1.0, (0.0, 0.0));
            d
        };
        let (some, more) = (grained(&[(Param::GrainAmount, 30.0)]), grained(&[(Param::GrainAmount, 60.0)]));
        assert!(spread(&some) > 1.5 && (spread(&more) / spread(&some) - 2.0).abs() < 0.2, "{} and {}", spread(&some), spread(&more));
        // The same every time, and the photo stays as bright as it was.
        assert_eq!(some.bgra, grained(&[(Param::GrainAmount, 30.0)]).bgra);
        let mean = some.bgra.chunks_exact(4).map(|p| p[1] as f32).sum::<f32>() / (240.0 * 160.0);
        assert!((mean - 128.0).abs() < 1.0, "{mean}");
        // One grain for all three channels.
        assert!(some.bgra.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]));
        // Larger grain is clumps of pixels alike; rougher grain is less so.
        let (small, large) = (grained(&[(Param::GrainAmount, 50.0), (Param::GrainSize, 0.0)]), grained(&[(Param::GrainAmount, 50.0), (Param::GrainSize, 100.0)]));
        assert!(alike(&large) > alike(&small) + 0.3, "{} against {}", alike(&large), alike(&small));
        let (smooth, rough) =
            (grained(&[(Param::GrainAmount, 50.0), (Param::GrainSize, 60.0), (Param::GrainRoughness, 0.0)]), grained(&[(Param::GrainAmount, 50.0), (Param::GrainSize, 60.0), (Param::GrainRoughness, 100.0)]));
        assert!(alike(&rough) < alike(&smooth) - 0.1, "{} against {}", alike(&rough), alike(&smooth));
        // Black and white show less of it than a mid grey.
        let mut dark = Developed { bgra: [8u8, 8, 8, 255].repeat(240 * 160), ..grey(240, 160) };
        Grain::new(&Settings::default().with(&[(Param::GrainAmount, 30.0)])).unwrap().apply(&mut dark, 1.0, (0.0, 0.0));
        assert!(spread(&dark) < spread(&some) * 0.7);
    }

    /// The backlog's check: grain is in the original's pixels. A tile of the full-size photo
    /// carries the very grain the export has there, and a preview a quarter the size shows
    /// what the export shows when it is shrunk to a quarter.
    #[test]
    fn grain_is_the_same_at_every_size() {
        let grain = Grain::new(&Settings::default().with(&[(Param::GrainAmount, 60.0), (Param::GrainSize, 40.0)])).unwrap();
        let mut export = grey(800, 600);
        grain.apply(&mut export, 1.0, (0.0, 0.0));
        // A tile from the middle of it.
        let mut tile = grey(100, 80);
        grain.apply(&mut tile, 1.0, (320.0, 200.0));
        for y in 0..80usize {
            let row = &export.bgra[((200 + y) * 800 + 320) * 4..][..400];
            assert_eq!(&tile.bgra[y * 400..(y + 1) * 400], row, "row {y}");
        }
        // The 16-bit export has the same grain.
        let mut deep = Developed16 { width: 800, height: 600, rgb: vec![128 * 257; 800 * 600 * 3] };
        grain.apply16(&mut deep, 1.0);
        let off = (0..800 * 600).filter(|i| (deep.rgb[i * 3 + 1] as f32 / 257.0 - export.bgra[i * 4 + 1] as f32).abs() > 1.0).count();
        assert_eq!(off, 0);
        // A quarter-size preview against the export shrunk to a quarter.
        let mut preview = grey(200, 150);
        grain.apply(&mut preview, 0.25, (0.0, 0.0));
        let mut shrunk = grey(200, 150);
        for y in 0..150usize {
            for x in 0..200usize {
                let sum: u32 = (0..16).map(|k| export.bgra[((y * 4 + k / 4) * 800 + x * 4 + k % 4) * 4 + 1] as u32).sum();
                shrunk.bgra[(y * 200 + x) * 4 + 1] = (sum as f32 / 16.0 + 0.5) as u8;
            }
        }
        let ratio = spread(&preview) / spread(&shrunk);
        assert!(spread(&shrunk) > 1.0 && (0.65..1.5).contains(&ratio), "preview {} against shrunk export {}", spread(&preview), spread(&shrunk));
        assert!(spread(&preview) < spread(&export) * 0.75, "and weaker than at full size");
    }
}
