//! The colour mixer (L18): hue, saturation and luminance for eight colour bands, and the
//! black & white mix.
//!
//! Every band reaches half as far again as the distance to its neighbour, so neighbours overlap:
//! a pixel takes a share of the adjustment of each band whose reach its hue is in, the closer
//! the larger. The shares always add up to one and change smoothly with hue, so there is no
//! edge where one band stops and the next starts. At a band's own centre its share is two
//! thirds; the sliders are scaled so that one slider alone still has its full effect there.
//!
//! In colour, Hue turns the band towards its neighbours, Saturation scales its colourfulness and
//! Luminance brightens or darkens it. In black & white, the grey mix sets how light each colour
//! comes out. Greys have no hue and are left alone by Luminance and by the grey mix.

use super::develop::{Param, Settings, luma_in_range};
use super::luma;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Band {
    Red,
    Orange,
    Yellow,
    Green,
    Aqua,
    Blue,
    Purple,
    Magenta,
}

impl Band {
    pub const ALL: [Band; 8] =
        [Band::Red, Band::Orange, Band::Yellow, Band::Green, Band::Aqua, Band::Blue, Band::Purple, Band::Magenta];

    /// The band's centre on the colour wheel, in degrees.
    pub const fn hue(self) -> f32 {
        HUES[self as usize]
    }

    pub fn label(self) -> &'static str {
        match self {
            Band::Red => "Red",
            Band::Orange => "Orange",
            Band::Yellow => "Yellow",
            Band::Green => "Green",
            Band::Aqua => "Aqua",
            Band::Blue => "Blue",
            Band::Purple => "Purple",
            Band::Magenta => "Magenta",
        }
    }

    /// The bands before and after this one on the wheel.
    pub fn neighbours(self) -> (Band, Band) {
        let i = self as usize;
        (Band::ALL[(i + 7) % 8], Band::ALL[(i + 1) % 8])
    }
}

const HUES: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0];

/// What a mixer slider changes about its band.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mix {
    Hue,
    Saturation,
    Luminance,
    /// How light the band comes out in black & white.
    Grey,
}

impl Mix {
    pub const ALL: [Mix; 4] = [Mix::Hue, Mix::Saturation, Mix::Luminance, Mix::Grey];
    /// The three a colour photo uses.
    pub const COLOUR: [Mix; 3] = [Mix::Hue, Mix::Saturation, Mix::Luminance];

    pub fn label(self) -> &'static str {
        match self {
            Mix::Hue => "Hue",
            Mix::Saturation => "Saturation",
            Mix::Luminance => "Luminance",
            Mix::Grey => "B&W mix",
        }
    }
}

macro_rules! per_band {
    ($before:literal, $after:literal) => {
        [
            concat!($before, "Red", $after),
            concat!($before, "Orange", $after),
            concat!($before, "Yellow", $after),
            concat!($before, "Green", $after),
            concat!($before, "Aqua", $after),
            concat!($before, "Blue", $after),
            concat!($before, "Purple", $after),
            concat!($before, "Magenta", $after),
        ]
    };
}

macro_rules! per_band_key {
    ($before:literal) => {
        [
            concat!($before, "red"),
            concat!($before, "orange"),
            concat!($before, "yellow"),
            concat!($before, "green"),
            concat!($before, "aqua"),
            concat!($before, "blue"),
            concat!($before, "purple"),
            concat!($before, "magenta"),
        ]
    };
}

const KEYS: [[&str; 8]; 4] =
    [per_band_key!("hue_"), per_band_key!("saturation_"), per_band_key!("luminance_"), per_band_key!("grey_")];
const HISTORY: [[&str; 8]; 4] =
    [per_band!("", " hue"), per_band!("", " saturation"), per_band!("", " luminance"), per_band!("B&W ", "")];
/// Camera Raw's names.
const CRS: [[&str; 8]; 4] = [
    per_band!("crs:HueAdjustment", ""),
    per_band!("crs:SaturationAdjustment", ""),
    per_band!("crs:LuminanceAdjustment", ""),
    per_band!("crs:GrayMixer", ""),
];

/// The stable name a mixer value is stored under.
pub fn key(mix: Mix, band: Band) -> &'static str {
    KEYS[mix as usize][band as usize]
}

/// What a change to it is called in the History panel.
pub fn history_label(mix: Mix, band: Band) -> &'static str {
    HISTORY[mix as usize][band as usize]
}

pub fn crs_path(mix: Mix, band: Band) -> &'static str {
    CRS[mix as usize][band as usize]
}

/// A colour's hue in degrees and its chroma (the spread between its strongest and weakest
/// channel). A grey has no chroma and hue 0.
pub fn hue_chroma(v: [f32; 3]) -> (f32, f32) {
    let max = v[0].max(v[1]).max(v[2]);
    let min = v[0].min(v[1]).min(v[2]);
    let chroma = max - min;
    if chroma <= 1e-6 {
        return (0.0, 0.0);
    }
    let sector = if max == v[0] {
        ((v[1] - v[2]) / chroma).rem_euclid(6.0)
    } else if max == v[1] {
        (v[2] - v[0]) / chroma + 2.0
    } else {
        (v[0] - v[1]) / chroma + 4.0
    };
    (sector * 60.0, chroma)
}

/// How far a band reaches past its neighbour's distance, on each side.
const SPREAD: f32 = 1.5;
/// A band's share at its own centre is 1 / `FULL`, so a single slider is scaled by `FULL` to act
/// in full there.
const FULL: f32 = 1.5;

/// The distance from band `i` to the next one round the wheel, in degrees.
fn gap(i: usize) -> f32 {
    let i = i % 8;
    let end = if i == 7 { 360.0 } else { HUES[i + 1] };
    end - HUES[i]
}

/// Each band's share of a hue, Red to Magenta. They add up to one.
pub fn shares(hue: f32) -> [f32; 8] {
    let mut out: [f32; 8] = std::array::from_fn(|band| {
        // How far the hue is from the band's centre, round the wheel: positive is further on.
        let distance = (hue - HUES[band] + 540.0).rem_euclid(360.0) - 180.0;
        let reach = SPREAD * if distance >= 0.0 { gap(band) } else { gap(band + 7) };
        let u = distance.abs() / reach;
        if u >= 1.0 { 0.0 } else { (std::f32::consts::FRAC_PI_2 * u).cos().powi(2) }
    });
    let total: f32 = out.iter().sum();
    for share in &mut out {
        *share /= total;
    }
    out
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// How much of a colour is colour rather than grey, for the adjustments greys must not get.
fn colourfulness(chroma: f32) -> f32 {
    ease((chroma / 0.2).clamp(0.0, 1.0))
}

/// The bands a colour belongs to, or `None` for a grey, each with how strongly: 1 for the band
/// it is most in, less for the others in proportion to their share. The targeted adjustment
/// tool moves these bands' sliders by that much.
pub fn bands_of(v: [f32; 3]) -> Option<Vec<(Band, f32)>> {
    let (hue, chroma) = hue_chroma(v);
    if chroma < 0.02 {
        return None;
    }
    let shares = shares(hue);
    let most = shares.iter().copied().fold(0.0, f32::max);
    Some(Band::ALL.into_iter().zip(shares).map(|(band, share)| (band, share / most)).filter(|(_, part)| *part >= 0.15).collect())
}

/// A hue turned by `degrees`, keeping the colour's strongest and weakest channel values.
fn turn(v: [f32; 3], hue: f32, degrees: f32) -> [f32; 3] {
    let max = v[0].max(v[1]).max(v[2]);
    let min = v[0].min(v[1]).min(v[2]);
    let chroma = max - min;
    let sector = (hue + degrees).rem_euclid(360.0) / 60.0;
    let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    [r + min, g + min, b + min]
}

/// Entries per degree in the mixer's tables.
const STEPS: usize = 2;

/// The mixer for one develop pass, ready to apply to pixels: what each hue gets, looked up
/// rather than worked out per pixel.
pub struct Mixer {
    /// Degrees the hue turns.
    pub(crate) hue: Vec<f32>,
    /// The adjustment as −1 to 1 for one slider alone at its band's centre (further when
    /// neighbouring sliders agree).
    pub(crate) saturation: Vec<f32>,
    pub(crate) luminance: Vec<f32>,
    pub(crate) grey: Vec<f32>,
}

impl Mixer {
    /// The mixer for `settings`, or `None` when it changes nothing: every value it would use is
    /// zero, or the panel is switched off.
    pub fn new(settings: &Settings) -> Option<Self> {
        let values = |mix: Mix| Band::ALL.map(|band| settings.get(Param::Mix(mix, band)) / 100.0);
        let used: &[Mix] = if settings.bw { &[Mix::Grey] } else { &Mix::COLOUR };
        if !settings.mixer_on || used.iter().all(|&mix| values(mix).iter().all(|&v| v == 0.0)) {
            return None;
        }
        // A band turns up to `TURN` of the way to the neighbour it is heading for, which keeps
        // the hues in order whatever the sliders say.
        let amounts = values(Mix::Hue);
        let turns: [f32; 8] = std::array::from_fn(|i| {
            let (down, up) = (gap(i + 7), gap(i));
            amounts[i] * TURN * if amounts[i] < 0.0 { down } else { up }
        });
        let table = |values: [f32; 8]| -> Vec<f32> {
            (0..=360 * STEPS)
                .map(|i| {
                    let shares = shares(i as f32 / STEPS as f32);
                    FULL * shares.iter().zip(values).map(|(share, value)| share * value).sum::<f32>()
                })
                .collect()
        };
        Some(Mixer {
            hue: table(turns),
            saturation: table(values(Mix::Saturation)),
            luminance: table(values(Mix::Luminance)),
            grey: table(values(Mix::Grey)),
        })
    }

    /// A colour pixel through Hue, Saturation and Luminance. Each reads the pixel's own hue, so
    /// turning a band doesn't hand its pixels to the next band's sliders.
    ///
    /// A colour outside sRGB (a channel below zero) goes through as any other: its hue and
    /// chroma are measured the same way, a turn keeps its strongest and weakest channel where
    /// they were, and saturation and luminance scale it. Its brightness is that of the part
    /// of it sRGB holds ([`luma_in_range`]), which is never below zero.
    pub fn colour(&self, v: [f32; 3]) -> [f32; 3] {
        let (hue, chroma) = hue_chroma(v);
        if chroma <= 1e-4 {
            return v;
        }
        let mut out = v;
        let degrees = at(&self.hue, hue);
        if degrees != 0.0 {
            // The turn keeps the brightness the pixel had.
            let before = luma_in_range(v);
            out = turn(v, hue, degrees);
            let after = luma_in_range(out);
            if after > 1e-4 {
                let scale = (before / after).min(4.0);
                out = out.map(|c| c * scale);
            }
        }
        let saturation = at(&self.saturation, hue);
        if saturation != 0.0 {
            let grey = luma_in_range(out);
            let factor = (1.0 + saturation).max(0.0);
            out = out.map(|c| grey + (c - grey) * factor);
        }
        let luminance = at(&self.luminance, hue) * colourfulness(chroma);
        if luminance != 0.0 {
            let gain = 2f32.powf(0.75 * luminance);
            out = out.map(|c| c * gain);
        }
        out
    }

    /// The grey a colour becomes in black & white: its luminance, lightened or darkened by its
    /// bands' mix.
    pub fn grey(&self, v: [f32; 3]) -> f32 {
        let grey = luma_in_range(v);
        let (hue, chroma) = hue_chroma(v);
        if chroma <= 1e-4 {
            return grey;
        }
        grey * 2f32.powf(at(&self.grey, hue) * colourfulness(chroma))
    }
}

/// How far a Hue slider at 100 turns its band towards the neighbour, as a fraction of the way.
const TURN: f32 = 0.45;

/// A table's value at a hue, between entries.
fn at(table: &[f32], hue: f32) -> f32 {
    let position = hue.rem_euclid(360.0) * STEPS as f32;
    let i = (position as usize).min(table.len() - 2);
    let f = position - i as f32;
    table[i] * (1.0 - f) + table[i + 1] * f
}

/// A black & white mix for a photo, from its sRGB pixels (three bytes each): colours that are
/// lighter than the photo as a whole come out lighter still, and darker ones darker, so the
/// colours stay apart once they are greys. A band with next to nothing in it stays at zero.
pub fn auto_grey_mix(rgb: &[u8]) -> [f32; 8] {
    let pixels = rgb.len() / 3;
    // Around a hundred thousand samples is plenty.
    let step = (pixels / 100_000).max(1);
    let (mut weight, mut light) = ([0.0f64; 8], [0.0f64; 8]);
    let (mut total, mut count) = (0.0f64, 0usize);
    for p in rgb.chunks_exact(3).step_by(step) {
        let v = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0];
        let grey = luma(v) as f64;
        total += grey;
        count += 1;
        let (hue, chroma) = hue_chroma(v);
        if chroma < 0.02 {
            continue;
        }
        let colour = colourfulness(chroma) as f64;
        for (band, share) in shares(hue).into_iter().enumerate() {
            let w = share as f64 * colour;
            weight[band] += w;
            light[band] += w * grey;
        }
    }
    if count == 0 {
        return [0.0; 8];
    }
    let mean = total / count as f64;
    std::array::from_fn(|i| {
        if weight[i] < count as f64 * 0.005 {
            return 0.0;
        }
        (((light[i] / weight[i] - mean) * 150.0).round().clamp(-40.0, 40.0)) as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fully saturated colour of this hue at 80% brightness.
    fn colour(hue: f32) -> [f32; 3] {
        turn([0.8, 0.2, 0.2], 0.0, hue)
    }

    fn settings(values: &[(Mix, Band, f32)]) -> Settings {
        let pairs: Vec<(Param, f32)> = values.iter().map(|&(mix, band, v)| (Param::Mix(mix, band), v)).collect();
        Settings::default().with(&pairs)
    }

    #[test]
    fn hues_fall_between_the_right_bands_and_shares_add_up() {
        for band in Band::ALL {
            let (hue, chroma) = hue_chroma(colour(band.hue()));
            assert!((hue - band.hue()).abs() < 0.01 && (chroma - 0.6).abs() < 1e-5, "{band:?}: {hue}");
            // At its own centre a band has two thirds, and each neighbour a sixth.
            let shares = shares(band.hue());
            let (before, after) = band.neighbours();
            assert!((shares[band as usize] - 2.0 / 3.0).abs() < 1e-4, "{band:?}: {shares:?}");
            assert!((shares[before as usize] - 1.0 / 6.0).abs() < 1e-4 && (shares[after as usize] - 1.0 / 6.0).abs() < 1e-4);
            // The tool moves the band in full and its neighbours a quarter as far.
            let moved = bands_of(colour(band.hue())).unwrap();
            assert_eq!(moved.len(), 3);
            assert!(moved.iter().all(|&(b, part)| (part - if b == band { 1.0 } else { 0.25 }).abs() < 1e-3), "{moved:?}");
        }
        // Shares always add up to one and never jump, all the way round and across the wrap.
        let mut hue = 0.0;
        while hue < 360.0 {
            let (here, next) = (shares(hue), shares(hue + 0.25));
            assert!((here.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            assert!(here.iter().zip(next).all(|(a, b)| (a - b).abs() < 0.01), "a jump at {hue}");
            hue += 0.25;
        }
        // Halfway from Blue (240°) to Purple (270°) the two are equal.
        let halfway = shares(255.0);
        assert!((halfway[Band::Blue as usize] - halfway[Band::Purple as usize]).abs() < 1e-4);
        assert_eq!(bands_of([0.5, 0.5, 0.505]), None, "a grey belongs to no band");
        assert_eq!(Band::Red.neighbours(), (Band::Magenta, Band::Orange));
    }

    /// The backlog's check: lowering Blue luminance darkens blues, and brightness moves smoothly
    /// through every hue: no step where one band hands over to the next.
    #[test]
    fn luminance_darkens_its_band_without_a_step_at_the_boundaries() {
        let mixer = Mixer::new(&settings(&[(Mix::Luminance, Band::Blue, -100.0)])).unwrap();
        let before = |hue: f32| luma(colour(hue));
        let after = |hue: f32| luma(mixer.colour(colour(hue)));
        assert!(after(240.0) < before(240.0) * 0.65, "blue is darker");
        assert_eq!(after(120.0), before(120.0), "green isn't touched");
        assert_eq!(after(0.0), before(0.0));
        let mut worst = 0.0f32;
        let mut hue = 0.0;
        while hue < 360.0 {
            let ratio = |h: f32| after(h) / before(h);
            worst = worst.max((ratio(hue + 0.25) - ratio(hue)).abs());
            hue += 0.25;
        }
        assert!(worst < 0.004, "the darkening jumps by {worst} between neighbouring hues");
        // The handover to Purple is spread out: halfway there, half the darkening is still on.
        let ratio = |h: f32| after(h) / before(h);
        assert!(ratio(255.0) < 0.85 && ratio(270.0) < 0.95 && ratio(285.0) == 1.0);
        // A grey sky isn't a blue one.
        assert_eq!(mixer.colour([0.6, 0.6, 0.6]), [0.6, 0.6, 0.6]);
        let pale = [0.60, 0.61, 0.63];
        assert!(luma(mixer.colour(pale)) > luma(pale) * 0.97, "a near-grey barely moves");
    }

    #[test]
    fn saturation_and_hue_work_on_their_band() {
        let grey = Mixer::new(&settings(&[(Mix::Saturation, Band::Green, -100.0)])).unwrap();
        let out = grey.colour(colour(120.0));
        assert!(hue_chroma(out).1 < 1e-4, "green at −100 is a grey: {out:?}");
        assert!((luma(out) - luma(colour(120.0))).abs() < 1e-4);
        assert_eq!(grey.colour(colour(240.0)), colour(240.0));
        // Orange turned up heads for yellow, down for red, keeping its brightness.
        for (amount, expected) in [(100.0, 43.5), (-100.0, 16.5)] {
            let mixer = Mixer::new(&settings(&[(Mix::Hue, Band::Orange, amount)])).unwrap();
            let out = mixer.colour(colour(30.0));
            assert!((hue_chroma(out).0 - expected).abs() < 0.1, "{amount}: {}", hue_chroma(out).0);
            assert!((luma(out) - luma(colour(30.0))).abs() < 1e-4);
        }
        // Whatever the sliders say, hues keep their order round the wheel: neighbours turned hard
        // towards each other, every band turned the same way, and every other band opposed.
        let all = |f: &dyn Fn(usize) -> f32| -> Vec<(Mix, Band, f32)> {
            Band::ALL.iter().enumerate().map(|(i, &band)| (Mix::Hue, band, f(i))).collect()
        };
        for values in [
            vec![(Mix::Hue, Band::Red, 100.0), (Mix::Hue, Band::Orange, -100.0)],
            vec![(Mix::Hue, Band::Blue, 100.0), (Mix::Hue, Band::Purple, -100.0)],
            all(&|_| 100.0),
            all(&|_| -100.0),
            all(&|i| if i % 2 == 0 { 100.0 } else { -100.0 }),
            all(&|i| if i % 2 == 0 { -100.0 } else { 100.0 }),
        ] {
            let mixer = Mixer::new(&settings(&values)).unwrap();
            let turned = |h: f32| h + at(&mixer.hue, h);
            let mut hue = 0.0;
            while hue < 360.0 {
                assert!(turned(hue + 0.5) > turned(hue), "hues cross near {hue} with {values:?}");
                hue += 0.5;
            }
        }
    }

    /// A colour outside sRGB (a channel below zero) is mixed as a colour, not as the nearest
    /// one sRGB holds: a turn leaves it outside, saturation and luminance scale all of it, and
    /// nothing steps as a channel crosses zero.
    #[test]
    fn colours_outside_srgb_are_mixed_as_they_are() {
        // A red past sRGB's.
        let wide = [0.9, -0.2, -0.1];
        let mixer = |values: &[(Mix, Band, f32)]| Mixer::new(&settings(values)).unwrap();
        // Towards orange: green comes up past blue, the weakest channel is where it was, and
        // the colour is as bright as before.
        let turned = mixer(&[(Mix::Hue, Band::Red, 100.0)]).colour(wide);
        assert!(turned[1] > turned[2] + 0.05 && turned[0] > turned[1] && (turned[2] + 0.2).abs() < 1e-5, "{turned:?}");
        assert!((luma_in_range(turned) - luma_in_range(wide)).abs() < 1e-4);
        // Saturation −100 is the grey of the part sRGB holds; +100 takes the colour further out.
        let grey = mixer(&[(Mix::Saturation, Band::Red, -100.0)]).colour(wide);
        assert!(hue_chroma(grey).1 < 1e-4 && (grey[0] - luma([0.9, 0.0, 0.0])).abs() < 1e-4, "{grey:?}");
        let more = mixer(&[(Mix::Saturation, Band::Red, 100.0)]).colour(wide);
        assert!(more[0] > wide[0] + 0.3 && more[1] < wide[1] - 0.2 && more[2] < wide[2] - 0.1, "{more:?}");
        // Luminance scales every channel, below zero too.
        let darker = mixer(&[(Mix::Luminance, Band::Red, -100.0)]).colour(wide);
        let scale = darker[0] / wide[0];
        assert!(scale < 0.7 && (darker[1] - wide[1] * scale).abs() < 1e-5 && (darker[2] - wide[2] * scale).abs() < 1e-5, "{darker:?}");
        // No step where green crosses zero.
        for mixer in [mixer(&[(Mix::Hue, Band::Red, 100.0)]), mixer(&[(Mix::Saturation, Band::Red, -60.0)]), mixer(&[(Mix::Luminance, Band::Red, 80.0)])] {
            let (above, below) = (mixer.colour([0.8, 1e-5, 0.05]), mixer.colour([0.8, -1e-5, 0.05]));
            assert!((0..3).all(|c| (above[c] - below[c]).abs() < 1e-3), "{above:?} and {below:?}");
        }
        // In black & white it is as light as the nearest colour sRGB holds, and never darker
        // than black for having a channel below zero.
        let mut bw = settings(&[(Mix::Grey, Band::Red, 40.0)]);
        bw.bw = true;
        let mono = Mixer::new(&bw).unwrap();
        assert!((mono.grey(wide) / mono.grey([0.9, 0.0, 0.0]) - 1.0).abs() < 0.05 && mono.grey([0.0, -0.3, 0.6]) > 0.0);
    }

    /// The backlog's check: the black & white mix changes the conversion.
    #[test]
    fn the_grey_mix_changes_the_black_and_white_conversion() {
        let mut dark_sky = settings(&[(Mix::Grey, Band::Blue, -80.0), (Mix::Grey, Band::Yellow, 40.0)]);
        assert!(Mixer::new(&dark_sky).is_none(), "the grey mix does nothing to a colour photo");
        dark_sky.bw = true;
        let mixer = Mixer::new(&dark_sky).unwrap();
        assert!(mixer.grey(colour(240.0)) < luma(colour(240.0)) * 0.6);
        assert!(mixer.grey(colour(60.0)) > luma(colour(60.0)) * 1.25);
        assert_eq!(mixer.grey(colour(0.0)), luma(colour(0.0)));
        assert_eq!(mixer.grey([0.4, 0.4, 0.4]), 0.4);
        // Colour settings don't reach a black & white photo, and the switch turns it all off.
        let mut hsl = settings(&[(Mix::Luminance, Band::Blue, -100.0)]);
        hsl.bw = true;
        assert!(Mixer::new(&hsl).is_none());
        dark_sky.mixer_on = false;
        assert!(Mixer::new(&dark_sky).is_none());
    }

    #[test]
    fn auto_mix_spreads_the_colours_and_leaves_empty_bands_alone() {
        // Half a dark blue, half a light yellow.
        let mut rgb = Vec::new();
        for i in 0..2000 {
            rgb.extend_from_slice(if i % 2 == 0 { &[20, 30, 140] } else { &[240, 230, 90] });
        }
        let mix = auto_grey_mix(&rgb);
        assert!(mix[Band::Blue as usize] <= -30.0 && mix[Band::Yellow as usize] >= 30.0, "{mix:?}");
        // Red and Magenta reach neither colour.
        assert_eq!((mix[Band::Red as usize], mix[Band::Magenta as usize]), (0.0, 0.0));
        assert!(mix.iter().all(|v| v.fract() == 0.0));
        assert_eq!(auto_grey_mix(&[128; 300]), [0.0; 8], "nothing to separate in a grey photo");
        assert_eq!(auto_grey_mix(&[]), [0.0; 8]);
    }

    #[test]
    fn names_are_stable() {
        assert_eq!(key(Mix::Hue, Band::Red), "hue_red");
        assert_eq!(key(Mix::Grey, Band::Magenta), "grey_magenta");
        assert_eq!(history_label(Mix::Luminance, Band::Blue), "Blue luminance");
        assert_eq!(history_label(Mix::Grey, Band::Aqua), "B&W Aqua");
        assert_eq!(crs_path(Mix::Saturation, Band::Orange), "crs:SaturationAdjustmentOrange");
        assert_eq!(crs_path(Mix::Grey, Band::Purple), "crs:GrayMixerPurple");
    }
}
