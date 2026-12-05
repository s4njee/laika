//! The tone curve (L17): Lightroom's parametric curve and its point curves.
//!
//! - The **parametric** curve bends four regions (Shadows, Darks, Lights, Highlights) whose
//!   boundaries are three movable splits. Its four amounts are ordinary [`Param`]s; the splits
//!   live here.
//! - A **point curve** is a spline through up to [`MAX_POINTS`] points on a 0–255 grid, as
//!   Camera Raw stores `ToneCurvePV2012`. There is one for all channels and one each for red,
//!   green and blue.
//!
//! The curves combine into one lookup per channel: parametric first, then the RGB point curve,
//! then the channel's own. They work on display (sRGB-encoded) values.

use super::develop::{Param, Settings};

/// The most points a point curve holds. Curves read with more keep their ends and an even
/// spread of the rest.
pub const MAX_POINTS: usize = 16;

/// Entries in a lookup table, less one (so 0 and 1 both land on an entry).
const LUT_SIZE: usize = 4096;

/// The closest two splits may sit, and how far each may travel, in percent.
const SPLIT_GAP: f32 = 10.0;
const SPLIT_RANGES: [(f32, f32); 3] = [(10.0, 70.0), (20.0, 80.0), (30.0, 90.0)];
pub const DEFAULT_SPLITS: [f32; 3] = [25.0, 50.0, 75.0];
/// Camera Raw's names for the three splits.
pub const SPLIT_PATHS: [&str; 3] =
    ["crs:ParametricShadowSplit", "crs:ParametricMidtoneSplit", "crs:ParametricHighlightSplit"];

/// The parametric regions, darkest first, with their amounts.
pub const REGIONS: [Param; 4] = [Param::CurveShadows, Param::CurveDarks, Param::CurveLights, Param::CurveHighlights];

/// A spline through points sorted by x, each coordinate 0–255. Below the first point and above
/// the last the curve is flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointCurve {
    len: u8,
    points: [(u8, u8); MAX_POINTS],
}

impl Default for PointCurve {
    fn default() -> Self {
        Self::LINEAR
    }
}

impl PointCurve {
    pub const LINEAR: PointCurve = PointCurve::fixed(&[(0, 0), (255, 255)]);
    /// Camera Raw's "Medium Contrast" and "Strong Contrast" for process version 2012.
    pub const MEDIUM_CONTRAST: PointCurve =
        PointCurve::fixed(&[(0, 0), (32, 22), (64, 56), (128, 128), (192, 196), (255, 255)]);
    pub const STRONG_CONTRAST: PointCurve =
        PointCurve::fixed(&[(0, 0), (32, 16), (64, 50), (128, 128), (192, 202), (255, 255)]);

    const fn fixed(points: &[(u8, u8)]) -> Self {
        let mut out = [(0, 0); MAX_POINTS];
        let mut i = 0;
        while i < points.len() {
            out[i] = points[i];
            i += 1;
        }
        PointCurve { len: points.len() as u8, points: out }
    }

    /// A curve through `points`, in any order. Points sharing an x keep the first; fewer than
    /// two distinct points gives the linear curve.
    pub fn from_points(points: &[(u8, u8)]) -> Self {
        let mut sorted = points.to_vec();
        sorted.sort_by_key(|p| p.0);
        sorted.dedup_by_key(|p| p.0);
        if sorted.len() < 2 {
            return Self::LINEAR;
        }
        if sorted.len() > MAX_POINTS {
            let last = sorted.len() - 1;
            sorted = (0..MAX_POINTS).map(|i| sorted[i * last / (MAX_POINTS - 1)]).collect();
        }
        Self::fixed(&sorted)
    }

    /// A curve through points given as 0–1 coordinates in rising x order, as a curve editor
    /// reports them. Every point is kept (two that round to the same x are moved apart), so a
    /// point's index means the same on both sides. `None` if there are too few or too many.
    pub fn from_unit(points: &[(f32, f32)]) -> Option<Self> {
        if !(2..=MAX_POINTS).contains(&points.len()) {
            return None;
        }
        let grid = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as i32;
        let mut xs: Vec<i32> = points.iter().map(|p| grid(p.0)).collect();
        for i in 1..xs.len() {
            xs[i] = xs[i].max(xs[i - 1] + 1);
        }
        let last = xs.len() - 1;
        xs[last] = xs[last].min(255);
        for i in (0..last).rev() {
            xs[i] = xs[i].min(xs[i + 1] - 1);
        }
        let out: Vec<(u8, u8)> = xs.iter().zip(points).map(|(&x, p)| (x as u8, grid(p.1) as u8)).collect();
        Some(Self::fixed(&out))
    }

    /// The points as 0–1 coordinates.
    pub fn to_unit(self) -> Vec<(f32, f32)> {
        self.points().iter().map(|&(x, y)| (x as f32 / 255.0, y as f32 / 255.0)).collect()
    }

    /// The point within `reach` of `x`, nearest first.
    pub fn point_near(&self, x: u8, reach: u8) -> Option<usize> {
        let distance = |p: &(u8, u8)| p.0.abs_diff(x);
        let (index, point) = self.points().iter().enumerate().min_by_key(|(_, p)| distance(p))?;
        (distance(point) <= reach).then_some(index)
    }

    pub fn points(&self) -> &[(u8, u8)] {
        &self.points[..self.len as usize]
    }

    pub fn is_linear(&self) -> bool {
        *self == Self::LINEAR
    }

    pub fn is_full(&self) -> bool {
        self.len as usize == MAX_POINTS
    }

    /// Add a point, or move the one already at that x. Returns its index, or `None` when the
    /// curve is full.
    pub fn insert(&mut self, x: u8, y: u8) -> Option<usize> {
        if let Some(i) = self.points().iter().position(|p| p.0 == x) {
            self.points[i].1 = y;
            return Some(i);
        }
        if self.is_full() {
            return None;
        }
        let at = self.points().partition_point(|p| p.0 < x);
        let len = self.len as usize;
        self.points.copy_within(at..len, at + 1);
        self.points[at] = (x, y);
        self.len += 1;
        Some(at)
    }

    /// Move point `index`, keeping it between its neighbours.
    pub fn move_point(&mut self, index: usize, x: u8, y: u8) {
        let len = self.len as usize;
        if index >= len {
            return;
        }
        let low = if index == 0 { 0 } else { self.points[index - 1].0.saturating_add(1) };
        let high = if index + 1 == len { 255 } else { self.points[index + 1].0.saturating_sub(1) };
        if low <= high {
            self.points[index] = (x.clamp(low, high), y);
        }
    }

    /// The points as Camera Raw writes them: `"x, y"` items of an ordered list.
    pub fn to_xmp(self) -> Vec<String> {
        self.points().iter().map(|(x, y)| format!("{x}, {y}")).collect()
    }

    /// A curve from Camera Raw's `"x, y"` items, or `None` if they aren't a curve.
    pub fn from_xmp(items: &[String]) -> Option<Self> {
        let points: Vec<(u8, u8)> = items
            .iter()
            .filter_map(|item| {
                let (x, y) = item.split_once(',')?;
                let coordinate = |v: &str| v.trim().parse::<f32>().ok().map(|v| v.round().clamp(0.0, 255.0) as u8);
                Some((coordinate(x)?, coordinate(y)?))
            })
            .collect();
        (points.len() >= 2 && points.len() == items.len()).then(|| Self::from_points(&points))
    }

    /// The curve as 0–1 values at `count` evenly spaced inputs from 0 to 1.
    pub fn samples(&self, count: usize) -> Vec<f32> {
        let xs: Vec<f32> = self.points().iter().map(|p| p.0 as f32 / 255.0).collect();
        let ys: Vec<f32> = self.points().iter().map(|p| p.1 as f32 / 255.0).collect();
        let slopes = natural_slopes(&xs, &ys);
        let last = (count - 1).max(1) as f32;
        (0..count).map(|i| hermite(&xs, &ys, &slopes, i as f32 / last).clamp(0.0, 1.0)).collect()
    }

    /// The curve's value at `x` (0–1).
    pub fn eval(&self, x: f32) -> f32 {
        let xs: Vec<f32> = self.points().iter().map(|p| p.0 as f32 / 255.0).collect();
        let ys: Vec<f32> = self.points().iter().map(|p| p.1 as f32 / 255.0).collect();
        hermite(&xs, &ys, &natural_slopes(&xs, &ys), x).clamp(0.0, 1.0)
    }
}

/// Which point curve: all channels together, or one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    Rgb,
    Red,
    Green,
    Blue,
}

impl Channel {
    pub const ALL: [Channel; 4] = [Channel::Rgb, Channel::Red, Channel::Green, Channel::Blue];

    /// Camera Raw's name for this channel's point curve.
    pub fn crs_path(self) -> &'static str {
        match self {
            Channel::Rgb => "crs:ToneCurvePV2012",
            Channel::Red => "crs:ToneCurvePV2012Red",
            Channel::Green => "crs:ToneCurvePV2012Green",
            Channel::Blue => "crs:ToneCurvePV2012Blue",
        }
    }

    /// The stable name used when settings are stored.
    pub fn key(self) -> &'static str {
        match self {
            Channel::Rgb => "rgb",
            Channel::Red => "red",
            Channel::Green => "green",
            Channel::Blue => "blue",
        }
    }
}

/// Everything about the tone curve except the four parametric amounts, which are [`Param`]s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneCurve {
    /// The panel's switch: off leaves the curve as set but doesn't apply it.
    pub enabled: bool,
    /// Where Shadows meets Darks, Darks meets Lights and Lights meets Highlights, in percent.
    splits: [f32; 3],
    points: [PointCurve; 4],
}

impl Default for ToneCurve {
    fn default() -> Self {
        ToneCurve { enabled: true, splits: DEFAULT_SPLITS, points: [PointCurve::LINEAR; 4] }
    }
}

impl ToneCurve {
    pub fn splits(&self) -> [f32; 3] {
        self.splits
    }

    /// Move split `index`, keeping the three in order, apart, and inside their ranges.
    pub fn set_split(&mut self, index: usize, value: f32) {
        let Some(&(min, max)) = SPLIT_RANGES.get(index) else { return };
        let low = if index == 0 { min } else { min.max(self.splits[index - 1] + SPLIT_GAP) };
        let high = if index == 2 { max } else { max.min(self.splits[index + 1] - SPLIT_GAP) };
        if low <= high {
            self.splits[index] = value.round().clamp(low, high);
        }
    }

    /// All three splits at once (from a file); anything out of order falls back to the defaults.
    pub fn set_splits(&mut self, splits: [f32; 3]) {
        let ordered = splits[0] + SPLIT_GAP <= splits[1] && splits[1] + SPLIT_GAP <= splits[2];
        let in_range = splits.iter().zip(SPLIT_RANGES).all(|(s, (min, max))| (min..=max).contains(s));
        self.splits = if ordered && in_range { splits.map(f32::round) } else { DEFAULT_SPLITS };
    }

    pub fn point(&self, channel: Channel) -> &PointCurve {
        &self.points[channel as usize]
    }

    pub fn point_mut(&mut self, channel: Channel) -> &mut PointCurve {
        &mut self.points[channel as usize]
    }

    /// Camera Raw's name for the RGB point curve: one of its presets, or "Custom".
    pub fn point_curve_name(&self) -> &'static str {
        let channels_linear = Channel::ALL[1..].iter().all(|&c| self.point(c).is_linear());
        POINT_PRESETS
            .iter()
            .find(|(_, _, curve)| channels_linear && curve == self.point(Channel::Rgb))
            .map_or("Custom", |(_, name, _)| name)
    }

    /// Equal in everything a file carries: the switch is Laika's own.
    pub fn same_curve(&self, other: &ToneCurve) -> bool {
        (self.splits, self.points) == (other.splits, other.points)
    }

    /// The parametric region a tone (0–1) falls in.
    pub fn region_at(&self, tone: f32) -> Param {
        let percent = tone * 100.0;
        let index = self.splits.iter().filter(|&&s| percent >= s).count();
        REGIONS[index]
    }
}

/// The point curve presets: id, Camera Raw's name, and the curve.
pub const POINT_PRESETS: [(&str, &str, PointCurve); 3] = [
    ("linear", "Linear", PointCurve::LINEAR),
    ("medium", "Medium Contrast", PointCurve::MEDIUM_CONTRAST),
    ("strong", "Strong Contrast", PointCurve::STRONG_CONTRAST),
];

/// The parametric control points' inputs: the ends, and the middle of each region.
fn region_centres(splits: [f32; 3]) -> [f32; 6] {
    let [s1, s2, s3] = splits.map(|s| s / 100.0);
    [0.0, s1 / 2.0, (s1 + s2) / 2.0, (s2 + s3) / 2.0, (s3 + 1.0) / 2.0, 1.0]
}

/// How far a region's amount of 100 moves its tones, as a fraction of the whole scale.
pub fn region_reach(splits: [f32; 3], region: Param) -> f32 {
    let xs = region_centres(splits);
    let i = REGIONS.iter().position(|&r| r == region).map_or(1, |i| i + 1);
    0.45 * (xs[i] - xs[i - 1]).min(xs[i + 1] - xs[i])
}

/// The value entering one stage of the curve for a pixel whose developed colour is `out`
/// (0–1, red green blue): the tone the parametric curve sees (`None`), or what reaches a
/// channel's point curve. This is where the targeted adjustment tool works from. The colour
/// stage after the curve is ignored, so on a saturated pixel it's an estimate.
pub fn stage_input(settings: &Settings, stage: Option<Channel>, out: [f32; 3]) -> f32 {
    let curve = &settings.curve;
    let lut = CurveLut::new(settings);
    let before = [0, 1, 2].map(|c| lut.as_ref().map_or(out[c], |lut| lut.invert(c, out[c])));
    let tone = super::luma(before);
    let Some(channel) = stage else { return tone };
    let amounts = REGIONS.map(|p| settings.get(p));
    let parametric = |v: f32| sample(&parametric_samples(amounts, curve.splits, 257), v);
    match channel {
        Channel::Rgb => parametric(tone),
        own => curve.point(Channel::Rgb).eval(parametric(before[own as usize - 1])),
    }
}

/// The parametric curve as 0–1 values at `count` evenly spaced inputs.
///
/// Each region owns a control point at its middle, which its amount lifts or lowers by up to
/// 45% of the room to its nearest neighbour; a monotone spline joins them. Two neighbours
/// pushed towards each other therefore never cross, so the curve always rises.
pub fn parametric_samples(amounts: [f32; 4], splits: [f32; 3], count: usize) -> Vec<f32> {
    let xs = region_centres(splits);
    let mut ys = xs;
    for i in 1..5 {
        let room = (xs[i] - xs[i - 1]).min(xs[i + 1] - xs[i]);
        ys[i] += (amounts[i - 1] / 100.0).clamp(-1.0, 1.0) * 0.45 * room;
    }
    let slopes = monotone_slopes(&xs, &ys);
    let last = (count - 1).max(1) as f32;
    (0..count).map(|i| hermite(&xs, &ys, &slopes, i as f32 / last).clamp(0.0, 1.0)).collect()
}

/// One lookup per channel (red, green, blue), from display value to display value.
pub struct CurveLut(pub(crate) [Vec<f32>; 3]);

impl CurveLut {
    /// The lookups for `settings`, or `None` when the curve changes nothing (or is switched off).
    pub fn new(settings: &Settings) -> Option<Self> {
        let curve = &settings.curve;
        let amounts = REGIONS.map(|p| settings.get(p));
        let parametric = amounts.iter().any(|&a| a != 0.0);
        let any_points = Channel::ALL.iter().any(|&c| !curve.point(c).is_linear());
        if !curve.enabled || !(parametric || any_points) {
            return None;
        }
        let count = LUT_SIZE + 1;
        let mut base: Vec<f32> = if parametric {
            parametric_samples(amounts, curve.splits, count)
        } else {
            (0..count).map(|i| i as f32 / LUT_SIZE as f32).collect()
        };
        through(&mut base, curve.point(Channel::Rgb));
        let channel = |c: Channel| {
            let mut lut = base.clone();
            through(&mut lut, curve.point(c));
            lut
        };
        Some(CurveLut([channel(Channel::Red), channel(Channel::Green), channel(Channel::Blue)]))
    }

    /// Channel `c` (0 red, 1 green, 2 blue) of a pixel through its curve. Values past white take
    /// the curve's value at white. A value below black (a colour outside sRGB has one) takes
    /// the curve's value at black and stays as far below it as it was: the curve has nothing
    /// to say about it, and it must not jump as a channel crosses zero.
    #[inline]
    pub fn apply(&self, c: usize, v: f32) -> f32 {
        if v < 0.0 { self.0[c][0] + v } else { sample(&self.0[c], v) }
    }

    /// What a neutral tone becomes (the green lookup; the three agree unless a channel curve
    /// is set).
    #[cfg(test)]
    pub fn tone(&self, v: f32) -> f32 {
        self.apply(1, v)
    }

    /// The input that gives `out` on channel `c`: the first place its curve reaches it.
    pub fn invert(&self, c: usize, out: f32) -> f32 {
        self.0[c].iter().position(|&y| y >= out).unwrap_or(LUT_SIZE) as f32 / LUT_SIZE as f32
    }
}

/// Send every value of `lut` through `curve`.
fn through(lut: &mut [f32], curve: &PointCurve) {
    if curve.is_linear() {
        return;
    }
    let table = curve.samples(LUT_SIZE + 1);
    for v in lut {
        *v = sample(&table, *v);
    }
}

/// Read a table of evenly spaced values at `x` (0–1), between entries.
fn sample(table: &[f32], x: f32) -> f32 {
    let last = table.len() - 1;
    let at = x.clamp(0.0, 1.0) * last as f32;
    let i = (at as usize).min(last - 1);
    let f = at - i as f32;
    table[i] * (1.0 - f) + table[i + 1] * f
}

/// The slopes of the natural cubic spline through the points, which is what Camera Raw (and
/// the DNG SDK's spline solver) draws for a point curve.
fn natural_slopes(xs: &[f32], ys: &[f32]) -> Vec<f32> {
    let n = xs.len();
    let h: Vec<f32> = xs.windows(2).map(|w| w[1] - w[0]).collect();
    let d: Vec<f32> = (0..n - 1).map(|i| (ys[i + 1] - ys[i]) / h[i]).collect();
    if n == 2 {
        return vec![d[0]; 2];
    }
    // Tridiagonal system a·s[i-1] + b·s[i] + c·s[i+1] = r, solved by elimination.
    let (mut b, mut c, mut r) = (vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]);
    let mut a = vec![0.0f32; n];
    (b[0], c[0], r[0]) = (2.0, 1.0, 3.0 * d[0]);
    for i in 1..n - 1 {
        a[i] = h[i];
        b[i] = 2.0 * (h[i - 1] + h[i]);
        c[i] = h[i - 1];
        r[i] = 3.0 * (h[i] * d[i - 1] + h[i - 1] * d[i]);
    }
    (a[n - 1], b[n - 1], r[n - 1]) = (1.0, 2.0, 3.0 * d[n - 2]);
    for i in 1..n {
        let m = a[i] / b[i - 1];
        b[i] -= m * c[i - 1];
        r[i] -= m * r[i - 1];
    }
    let mut s = vec![0.0f32; n];
    s[n - 1] = r[n - 1] / b[n - 1];
    for i in (0..n - 1).rev() {
        s[i] = (r[i] - c[i] * s[i + 1]) / b[i];
    }
    s
}

/// Slopes that keep a spline through rising points rising (Fritsch–Carlson).
fn monotone_slopes(xs: &[f32], ys: &[f32]) -> Vec<f32> {
    let n = xs.len();
    let d: Vec<f32> = (0..n - 1).map(|i| (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i])).collect();
    let mut s = vec![0.0f32; n];
    s[0] = d[0];
    s[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        s[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            (s[i], s[i + 1]) = (0.0, 0.0);
            continue;
        }
        let (a, b) = (s[i] / d[i], s[i + 1] / d[i]);
        let length = (a * a + b * b).sqrt();
        if length > 3.0 {
            s[i] = 3.0 * a / length * d[i];
            s[i + 1] = 3.0 * b / length * d[i];
        }
    }
    s
}

/// The cubic through the points with these slopes, at `x`; flat outside them.
fn hermite(xs: &[f32], ys: &[f32], slopes: &[f32], x: f32) -> f32 {
    let n = xs.len();
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let i = xs.partition_point(|&p| p <= x) - 1;
    let h = xs[i + 1] - xs[i];
    let t = (x - xs[i]) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * ys[i]
        + (t3 - 2.0 * t2 + t) * h * slopes[i]
        + (-2.0 * t3 + 3.0 * t2) * ys[i + 1]
        + (t3 - t2) * h * slopes[i + 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_curve_passes_through_its_points_and_is_flat_beyond_them() {
        let curve = PointCurve::from_points(&[(200, 230), (20, 10), (128, 140)]);
        assert_eq!(curve.points(), [(20, 10), (128, 140), (200, 230)]);
        for &(x, y) in curve.points() {
            assert!((curve.eval(x as f32 / 255.0) - y as f32 / 255.0).abs() < 1e-4);
        }
        assert_eq!(curve.eval(0.0), 10.0 / 255.0);
        assert_eq!(curve.eval(1.0), 230.0 / 255.0);
        // The linear curve is the identity, and so is its lookup.
        let linear = PointCurve::LINEAR.samples(257);
        assert!(linear.iter().enumerate().all(|(i, &y)| (y - i as f32 / 256.0).abs() < 1e-5));
    }

    #[test]
    fn points_stay_sorted_distinct_and_within_the_limit() {
        let mut curve = PointCurve::LINEAR;
        assert_eq!(curve.insert(128, 150), Some(1));
        assert_eq!(curve.insert(128, 160), Some(1), "the same x moves the point");
        assert_eq!(curve.points(), [(0, 0), (128, 160), (255, 255)]);
        // A point can't pass its neighbours.
        curve.move_point(1, 255, 100);
        assert_eq!(curve.points()[1], (254, 100));
        curve.move_point(0, 255, 5);
        assert_eq!(curve.points()[0], (253, 5));
        // Slots past the end hold nothing, so curves with the same points compare equal.
        assert_eq!(PointCurve::from_points(&[(255, 255), (0, 0)]), PointCurve::LINEAR);
        // Too many points: the ends survive.
        let many: Vec<(u8, u8)> = (0..40).map(|i| (i * 6, i * 6)).collect();
        let cut = PointCurve::from_points(&many);
        assert_eq!(cut.points().len(), MAX_POINTS);
        assert_eq!((cut.points()[0], cut.points()[MAX_POINTS - 1]), ((0, 0), (234, 234)));
        assert!(cut.is_full() && cut.clone().insert(250, 250).is_none());
        assert_eq!(PointCurve::from_points(&[(4, 4)]), PointCurve::LINEAR);
    }

    #[test]
    fn the_parametric_curve_always_rises_and_each_region_moves_its_own_tones() {
        let rising = |v: &[f32]| v.windows(2).all(|w| w[1] >= w[0]);
        let flat = parametric_samples([0.0; 4], DEFAULT_SPLITS, 101);
        assert!(flat.iter().enumerate().all(|(i, &y)| (y - i as f32 / 100.0).abs() < 1e-5));
        // Every corner of the amounts, with the splits squeezed both ways.
        for splits in [DEFAULT_SPLITS, [10.0, 20.0, 30.0], [70.0, 80.0, 90.0], [10.0, 50.0, 90.0]] {
            for corner in 0..16 {
                let amounts = [0, 1, 2, 3].map(|i| if corner >> i & 1 == 1 { 100.0 } else { -100.0 });
                let curve = parametric_samples(amounts, splits, 513);
                assert!(rising(&curve), "{amounts:?} with {splits:?} falls somewhere");
                assert_eq!((curve[0], curve[512]), (0.0, 1.0));
            }
        }
        // Shadows lifts the bottom and leaves the top alone; Highlights the reverse.
        let shadows = parametric_samples([100.0, 0.0, 0.0, 0.0], DEFAULT_SPLITS, 101);
        assert!(shadows[12] > 0.16 && (shadows[80] - 0.8).abs() < 1e-4);
        let highlights = parametric_samples([0.0, 0.0, 0.0, -100.0], DEFAULT_SPLITS, 101);
        assert!(highlights[88] < 0.84 && (highlights[20] - 0.2).abs() < 1e-4);
        // Lights reaches further than Highlights does.
        let lights = parametric_samples([0.0, 0.0, 100.0, 0.0], DEFAULT_SPLITS, 101);
        assert!(lights[62] > 0.72);
    }

    #[test]
    fn splits_keep_their_order_and_distance() {
        let mut curve = ToneCurve::default();
        curve.set_split(0, 60.0);
        assert_eq!(curve.splits(), [40.0, 50.0, 75.0]);
        curve.set_split(2, 10.0);
        assert_eq!(curve.splits(), [40.0, 50.0, 60.0]);
        curve.set_split(1, 99.0);
        assert_eq!(curve.splits(), [40.0, 50.0, 60.0], "hemmed in on both sides");
        curve.set_splits([30.0, 20.0, 90.0]);
        assert_eq!(curve.splits(), DEFAULT_SPLITS);
        assert_eq!(
            [0.1, 0.3, 0.6, 0.9].map(|t| curve.region_at(t)),
            [Param::CurveShadows, Param::CurveDarks, Param::CurveLights, Param::CurveHighlights]
        );
    }

    #[test]
    fn the_lookup_combines_parametric_point_and_channel_curves() {
        let mut settings = Settings::default();
        assert!(CurveLut::new(&settings).is_none(), "nothing to do by default");
        settings.set(Param::CurveLights, 60.0);
        let parametric = CurveLut::new(&settings).unwrap().tone(0.6);
        assert!(parametric > 0.63);
        // The point curve works on the parametric curve's output.
        *settings.curve.point_mut(Channel::Rgb) = PointCurve::from_points(&[(0, 0), (255, 128)]);
        let both = CurveLut::new(&settings).unwrap();
        assert!((both.tone(0.6) - parametric * 128.0 / 255.0).abs() < 2e-3);
        // A channel curve touches only its channel.
        *settings.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(0, 64), (255, 255)]);
        let lut = CurveLut::new(&settings).unwrap();
        assert!(lut.apply(0, 0.0) > 0.24 && lut.apply(1, 0.0) == 0.0 && lut.apply(2, 0.0) == 0.0);
        assert_eq!(lut.apply(1, 1.7), lut.apply(1, 1.0), "past white reads as white");
        // The tone that gives an output, for the targeted adjustment tool.
        assert!((both.invert(1, both.tone(0.4)) - 0.4).abs() < 2e-3);
        // Switched off, it does nothing but keeps its values.
        settings.curve.enabled = false;
        assert!(CurveLut::new(&settings).is_none());
        assert_eq!(settings.get(Param::CurveLights), 60.0);
    }

    /// A value below black belongs to a colour outside sRGB. It leaves the curve as far below
    /// the curve's black as it came, with no step where a channel crosses zero, and nothing
    /// from black up moves.
    #[test]
    fn a_value_below_black_keeps_its_distance_from_the_curves_black() {
        let mut settings = Settings::default().with(&[(Param::CurveShadows, 60.0), (Param::CurveLights, -30.0)]);
        *settings.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(0, 40), (255, 255)]);
        let lut = CurveLut::new(&settings).unwrap();
        for c in 0..3 {
            let black = lut.apply(c, 0.0);
            assert_eq!(lut.apply(c, -0.25), black - 0.25);
            assert!((lut.apply(c, -1e-6) - black).abs() < 2e-6 && (lut.apply(c, 1e-6) - black).abs() < 1e-4);
            for v in [0.0, 0.1, 0.37, 0.9, 1.0, 1.6] {
                assert_eq!(lut.apply(c, v), sample(&lut.0[c], v), "channel {c} at {v} is the table's value");
            }
        }
        // Red's black is lifted, and what is below it is lifted with it.
        assert!(lut.apply(0, 0.0) > 0.15 && lut.apply(0, -0.1) > 0.05 && lut.apply(1, -0.1) == -0.1);
    }

    #[test]
    fn editor_points_keep_their_count_and_order_on_the_grid() {
        // Two points closer than a grid step stay two points, in order.
        let curve = PointCurve::from_unit(&[(0.0, 0.0), (0.5, 0.4), (0.501, 0.6), (1.0, 1.0)]).unwrap();
        assert_eq!(curve.points(), [(0, 0), (128, 102), (129, 153), (255, 255)]);
        // Crowded against the top end, they back off downwards.
        let top = PointCurve::from_unit(&[(0.0, 0.1), (0.999, 0.5), (1.0, 0.9)]).unwrap();
        assert_eq!(top.points(), [(0, 26), (254, 128), (255, 230)]);
        assert_eq!(PointCurve::from_unit(&[(0.2, 0.2)]), None);
        assert_eq!(PointCurve::from_unit(&[(0.5, 0.5); MAX_POINTS + 1]), None);
        let back = curve.to_unit();
        assert!((back[1].0 - 128.0 / 255.0).abs() < 1e-6 && back.len() == 4);
        assert_eq!((curve.point_near(131, 6), curve.point_near(60, 6)), (Some(2), None));
    }

    /// The targeted adjustment tool reads a developed pixel back to the tone each stage saw.
    #[test]
    fn a_developed_tone_reads_back_to_what_each_stage_saw() {
        let mut settings = Settings::default();
        let grey = |v: f32| [v; 3];
        assert!((stage_input(&settings, None, grey(0.3)) - 0.3).abs() < 1e-3, "no curve: the tone itself");
        settings.set(Param::CurveDarks, 60.0);
        *settings.curve.point_mut(Channel::Rgb) = PointCurve::MEDIUM_CONTRAST;
        *settings.curve.point_mut(Channel::Red) = PointCurve::from_points(&[(0, 30), (255, 255)]);
        let lut = CurveLut::new(&settings).unwrap();
        let out = [lut.apply(0, 0.35), lut.apply(1, 0.35), lut.apply(2, 0.35)];
        // The parametric curve saw 0.35; the RGB point curve saw what the parametric made of it;
        // the red curve saw what both made of it.
        assert!((stage_input(&settings, None, out) - 0.35).abs() < 4e-3);
        let parametric = parametric_samples(REGIONS.map(|p| settings.get(p)), DEFAULT_SPLITS, 101)[35];
        assert!((stage_input(&settings, Some(Channel::Rgb), out) - parametric).abs() < 4e-3);
        let rgb = PointCurve::MEDIUM_CONTRAST.eval(parametric);
        assert!((stage_input(&settings, Some(Channel::Red), out) - rgb).abs() < 4e-3);
        // The reach is what an amount of 100 moves a region's middle by.
        let lifted = parametric_samples([0.0, 100.0, 0.0, 0.0], DEFAULT_SPLITS, 1001)[375];
        assert!((lifted - 0.375 - region_reach(DEFAULT_SPLITS, Param::CurveDarks)).abs() < 1e-3);
    }

    #[test]
    fn point_curves_read_and_write_camera_raws_text() {
        let curve = PointCurve::MEDIUM_CONTRAST;
        assert_eq!(curve.to_xmp()[..2], ["0, 0", "32, 22"]);
        assert_eq!(PointCurve::from_xmp(&curve.to_xmp()), Some(curve));
        let text = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(PointCurve::from_xmp(&text(&["0,0", " 127.6 , 300"])).unwrap().points(), [(0, 0), (128, 255)]);
        assert_eq!(PointCurve::from_xmp(&text(&["0, 0", "oops"])), None);
        assert_eq!(PointCurve::from_xmp(&text(&["0, 0"])), None);
    }

    #[test]
    fn the_point_curve_name_is_a_preset_or_custom() {
        let mut curve = ToneCurve::default();
        assert_eq!(curve.point_curve_name(), "Linear");
        *curve.point_mut(Channel::Rgb) = PointCurve::STRONG_CONTRAST;
        assert_eq!(curve.point_curve_name(), "Strong Contrast");
        curve.point_mut(Channel::Blue).insert(100, 120);
        assert_eq!(curve.point_curve_name(), "Custom");
    }
}
