//! Point Colour swatches. XMP describes the sampled colour in linear ProPhoto RGB HSV,
//! with hue in sixths of a turn, and uses encoded value for the luminance range.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::{develop::encode_srgb, space};

pub const MAX_SWATCHES: usize = 8;
pub const XMP_COLOURS: &str = "crs:PointColors";
pub const XMP_VARIANCE: &str = "crs:ColorVariance";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub source: [f32; 3],
    pub shift: [f32; 3],
    pub range: f32,
    /// The outer and inner edges of each axis's feathered range.
    pub windows: [[f32; 4]; 3],
    pub variance: f32,
}

impl Swatch {
    pub fn sampled_reference(rgb: [f32; 3]) -> Option<Self> {
        Self::sampled_linear(rgb.map(space::decode))
    }

    #[cfg(test)]
    pub fn sampled(rgb: [f32; 3]) -> Option<Self> {
        Self::sampled_linear(to_prophoto(rgb))
    }

    fn sampled_linear(light: [f32; 3]) -> Option<Self> {
        let source = to_hsv(light.map(|c| c.clamp(0.0, 1.0)));
        if source[1] < 0.058 || encode_srgb(source[2]) < 0.06 {
            return None;
        }
        let mut swatch = Self {
            source,
            shift: [0.0; 3],
            range: 0.5,
            windows: [[0.0; 4]; 3],
            variance: 0.0,
        };
        for (axis, width) in [0.34, 0.25, 0.34].into_iter().enumerate() {
            swatch.set_width(axis, width);
        }
        Some(swatch)
    }

    fn centre(self, axis: usize) -> f32 {
        [0.5, self.source[1], encode_srgb(self.source[2])][axis]
    }

    pub fn width(self, axis: usize) -> f32 {
        let [left, _, _, right] = self.windows[axis];
        let centre = self.centre(axis);
        (centre - left).max(right - centre) / centre.max(1.0 - centre)
    }

    pub fn set_width(&mut self, axis: usize, width: f32) {
        let centre = self.centre(axis);
        let outer = width * centre.max(1.0 - centre);
        self.windows[axis] = [-1.0, -0.36, 0.36, 1.0].map(|edge| (centre + edge * outer).clamp(0.0, 1.0));
    }

    pub fn display_rgb(self) -> [u8; 3] {
        from_prophoto(from_hsv(self.source)).map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
    }

    fn valid(self) -> bool {
        (0.0..6.0).contains(&self.source[0])
            && self.source[1..].iter().all(|v| (0.0..=1.0).contains(v))
            && self.shift.into_iter().chain([self.variance]).all(|v| (-1.0..=1.0).contains(&v))
            && (0.0..=1.0).contains(&self.range)
            && self.windows.iter().enumerate().all(|(axis, &[a, b, c, d])| {
                let centre = self.centre(axis);
                let valid_inner = if axis == 0 {
                    b < c
                } else {
                    b <= centre + 1e-6 && centre <= c + 1e-6
                };
                0.0 <= a && a <= b && b <= c && c <= d && d <= 1.0 && a < d && valid_inner
            })
    }

    pub fn active(self) -> bool {
        self.shift != [0.0; 3] || self.variance != 0.0
    }

    pub fn numbers(self) -> [f32; 19] {
        let [h, s, v] = self.source;
        let [dh, ds, dv] = self.shift;
        let [[h0, h1, h2, h3], [s0, s1, s2, s3], [v0, v1, v2, v3]] = self.windows;
        [h, s, v, dh, ds, dv, self.range, h0, h1, h2, h3, s0, s1, s2, s3, v0, v1, v2, v3]
    }

    fn from_record(record: &str, variance: f32) -> Option<Self> {
        let numbers = record
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let [h, s, v, dh, ds, dv, range, h0, h1, h2, h3, s0, s1, s2, s3, v0, v1, v2, v3] = *numbers.as_slice() else {
            return None;
        };
        let swatch = Self {
            source: [h, s, v],
            shift: [dh, ds, dv],
            range,
            windows: [[h0, h1, h2, h3], [s0, s1, s2, s3], [v0, v1, v2, v3]],
            variance,
        };
        swatch.valid().then_some(swatch)
    }
}

/// An immutable list, shared by previews and history snapshots while Settings stays Copy.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct PointColours(usize);

impl std::fmt::Debug for PointColours {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

#[derive(Default)]
struct Table {
    lists: Vec<Arc<[Swatch]>>,
    by_hash: HashMap<u64, Vec<usize>>,
}

fn table() -> &'static Mutex<Table> {
    static TABLE: OnceLock<Mutex<Table>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

impl PointColours {
    pub fn of(swatches: impl IntoIterator<Item = Swatch>) -> Self {
        let swatches: Vec<_> = swatches.into_iter().filter(|s| s.valid()).take(MAX_SWATCHES).collect();
        if swatches.is_empty() {
            return Self::default();
        }
        let mut hasher = DefaultHasher::new();
        for swatch in &swatches {
            for value in swatch.numbers().into_iter().chain([swatch.variance]) {
                (value + 0.0).to_bits().hash(&mut hasher);
            }
        }
        let hash = hasher.finish();
        let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = table
            .by_hash
            .get(&hash)
            .into_iter()
            .flatten()
            .find(|&&index| *table.lists[index] == swatches[..])
        {
            return Self(*index + 1);
        }
        let index = table.lists.len();
        table.lists.push(swatches.into());
        table.by_hash.entry(hash).or_default().push(index);
        Self(index + 1)
    }

    pub fn get(self) -> Arc<[Swatch]> {
        static EMPTY: OnceLock<Arc<[Swatch]>> = OnceLock::new();
        if self.is_empty() {
            return EMPTY.get_or_init(Default::default).clone();
        }
        table().lock().unwrap_or_else(|e| e.into_inner()).lists[self.0 - 1].clone()
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn active(self) -> Option<Arc<[Swatch]>> {
        if self.is_empty() {
            return None;
        }
        let swatches = self.get();
        swatches.iter().any(|s| s.active()).then_some(swatches)
    }

    pub fn from_json(value: &serde_json::Value) -> Self {
        Self::of(
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| serde_json::from_value::<Swatch>(item.clone()).ok()),
        )
    }

    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!(&*self.get())
    }

    pub fn from_xmp(records: &[String], variance: &[String]) -> Option<Self> {
        let mut saw_empty = records.is_empty();
        let swatches = Self::of(records.iter().enumerate().filter_map(|(index, record)| {
            if record.split(',').count() == 19 && record.split(',').all(|field| field.trim().parse::<f32>() == Ok(-1.0)) {
                saw_empty = true;
                return None;
            }
            let variance = variance
                .get(index)
                .and_then(|s| s.trim().parse::<f32>().ok())
                .filter(|v| (-1.0..=1.0).contains(v))
                .unwrap_or(0.0);
            Swatch::from_record(record, variance)
        }));
        (saw_empty || !swatches.is_empty()).then_some(swatches)
    }

    pub fn to_xmp(self) -> (Vec<String>, Vec<String>) {
        let swatches = self.get();
        if swatches.is_empty() {
            return (vec![["-1.000000"; 19].join(", ")], vec!["-50.000000".into()]);
        }
        let (records, variance) = swatches
            .iter()
            .map(|s| (s.numbers().map(|v| v.to_string()).join(", "), s.variance.to_string()))
            .unzip();
        (records, variance)
    }
}

fn to_prophoto(rgb: [f32; 3]) -> [f32; 3] {
    space::matrix_rgb(space::TO_PROPHOTO, rgb.map(space::decode))
}

fn from_prophoto(rgb: [f32; 3]) -> [f32; 3] {
    space::matrix_rgb(space::FROM_PROPHOTO, rgb).map(|x| encode_srgb(x.abs()).copysign(x))
}

fn to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let v = r.max(g).max(b);
    let chroma = v - r.min(g).min(b);
    if v <= 0.0 || chroma <= 0.0 {
        return [0.0, 0.0, v];
    }
    let hue = if v == r {
        (g - b) / chroma
    } else if v == g {
        2.0 + (b - r) / chroma
    } else {
        4.0 + (r - g) / chroma
    };
    [hue.rem_euclid(6.0).min(6.0 - f32::EPSILON * 4.0), chroma / v, v]
}

fn from_hsv([h, s, v]: [f32; 3]) -> [f32; 3] {
    let c = v * s;
    [5.0, 3.0, 1.0].map(|offset| {
        let k = (h + offset).rem_euclid(6.0);
        v - c * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn feather(v: f32, [lo, full_lo, full_hi, hi]: [f32; 4]) -> f32 {
    if v < lo || v > hi {
        0.0
    } else if v < full_lo {
        smooth((v - lo) / (full_lo - lo))
    } else if v > full_hi {
        smooth((hi - v) / (hi - full_hi))
    } else {
        1.0
    }
}

fn hue_delta(hue: f32, origin: f32) -> f32 {
    (hue - origin + 3.0).rem_euclid(6.0) - 3.0
}

/// Apply the ordered swatches. Coverage is the spatial weight of a mask, or one globally.
/// The slider response follows the Camera Raw 18.7 measurements in
/// https://github.com/pch/rawmakase/blob/main/docs/color-mixer.md#point-color.
pub(crate) fn apply(rgb: [f32; 3], swatches: &[Swatch], coverage: f32) -> [f32; 3] {
    let original = to_prophoto(rgb);
    let clipped = original.map(|c| c.clamp(0.0, 1.0));
    let mut hsv = to_hsv(clipped);
    let before = hsv;
    for swatch in swatches.iter().filter(|s| s.active()) {
        let [h, s, v] = hsv;
        if s <= 0.025 {
            break;
        }
        let [sh, ss, sv] = swatch.source;
        let hue = hue_delta(h, sh);
        let value = encode_srgb(v);
        let source_value = encode_srgb(sv);
        let scale = 2.0f32.powf(1.5 * (0.5 - swatch.range));
        let weight = coverage
            * smooth((s - 0.025) / 0.033)
            * feather(0.5 + hue * scale / 1.375, swatch.windows[0])
            * feather(ss + (s - ss) * scale, swatch.windows[1])
            * feather(source_value + (value - source_value) * scale, swatch.windows[2]);
        if weight == 0.0 {
            continue;
        }
        let [dh, ds, dv] = swatch.shift.map(|shift| shift * weight);
        let variance = swatch.variance * weight;
        let gain = (1.0 + 0.9 * ds.abs()).powi(if ds < 0.0 { -1 } else { 1 });
        let value_gain = 2.0f32.powf((1.39 * dv.abs() - 0.24 * dv * dv).copysign(dv));
        let saturation = (ss + (s - ss) * 2.0f32.powf(0.79 * variance)) * gain;
        let value = source_value + (value - source_value) * 2.0f32.powf(0.21 * variance);
        hsv = [
            (h + dh * (35.0 / 60.0) + hue * variance).rem_euclid(6.0),
            saturation.clamp(0.0, 1.0),
            (space::decode(value) * value_gain).clamp(0.0, 1.0),
        ];
    }
    if hsv == before {
        return rgb;
    }
    // Apply only the change, retaining any extended-range light from earlier stages.
    let adjusted = from_hsv(hsv);
    from_prophoto([0, 1, 2].map(|c| original[c] + (adjusted[c] - clipped[c])))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The published Camera Raw 18.7 synthetic chart case pc-orange-hue+50.
    pub(crate) const ORANGE: &str = "0.425300, 0.729800, 0.603400, 0.500000, 0.000000, 0.000000, 0.500000, 0.000000, 0.333333, 0.666667, 1.000000, 0.000000, 0.549800, 0.909800, 1.000000, 0.069748, 0.619748, 0.979748, 1.000000";
    pub(crate) const JACKET: [u8; 3] = [195, 30, 45];
    pub(crate) const SKIN: [u8; 3] = [210, 152, 123];

    #[test]
    fn point_colour_isolates_the_jacket_and_respects_mask_coverage() {
        use super::super::masks::{Blend, Component, Mask, MaskSet, Masks, Shape};
        use super::super::space::Target;
        use super::super::{DEFAULT_WHITE, Prepared, Settings, Show, SourceImage, develop, develop_to, develop16};

        let source = SourceImage::from_dynamic(
            &image::RgbImage::from_fn(96, 32, |x, _| image::Rgb(if (32..64).contains(&x) { SKIN } else { JACKET })).into(),
            96,
        );
        let prepared = Prepared::new(Arc::new(source));
        let original = Settings::default();
        let before = develop(&prepared, &original, DEFAULT_WHITE);
        let sample = develop_to(
            &prepared,
            &original,
            DEFAULT_WHITE,
            Show::PointColourInput,
            &Target::point_colour_reference(),
        );
        let at = |x: usize| (16 * 96 + x) * 4;
        let pixel = |image: &super::super::Developed, x| -> [u8; 4] { image.bgra[at(x)..at(x) + 4].try_into().unwrap() };
        let [b, g, r, _] = pixel(&sample, 16);
        let mut swatch = Swatch::sampled_reference([r, g, b].map(|c| f32::from(c) / 255.0)).unwrap();
        swatch.shift = [0.8, 0.0, 0.0];
        let points = PointColours::of([swatch]);
        let mut global = original;
        global.point_colours = points;
        let shifted = develop(&prepared, &global, DEFAULT_WHITE);
        assert_ne!(pixel(&shifted, 16), pixel(&before, 16), "the red jacket changes");
        assert_eq!(pixel(&shifted, 48), pixel(&before, 48), "skin stays unchanged");
        assert_eq!(pixel(&shifted, 80), pixel(&shifted, 16), "the same red changes everywhere");
        let mut mask = Mask {
            preset: None,
            name: "Left jacket".into(),
            on: true,
            invert: false,
            components: vec![Component {
                shape: Shape::Linear {
                    from: [0.30, 0.5],
                    to: [0.45, 0.5],
                },
                blend: Blend::Add,
                invert: false,
            }],
            adjust: Default::default(),
        };
        mask.adjust.point_colours = points;
        let masks = Masks { masks: vec![mask] };
        let restored = Masks::from_json(&masks.to_json());
        assert_eq!(masks, restored);
        let mut local = original;
        local.masks = MaskSet::of(restored);
        let shifted_local = develop(&prepared, &local, DEFAULT_WHITE);
        assert_eq!(pixel(&shifted_local, 16), pixel(&shifted, 16));
        assert_eq!(pixel(&shifted_local, 48), pixel(&before, 48));
        assert_eq!(
            pixel(&shifted_local, 80),
            pixel(&before, 80),
            "the second jacket is outside the mask"
        );
        let deep = develop16(&prepared, &local, DEFAULT_WHITE);
        let at = |x: usize| (16 * 96 + x) * 3;
        assert_ne!(&deep.rgb[at(16)..at(16) + 3], &deep.rgb[at(80)..at(80) + 3]);
        let value = crate::db::settings_to_json(&global);
        assert_eq!(crate::db::settings_from_json(&value), global);
    }

    #[test]
    fn point_colour_xmp_handles_empty_slots_and_matches_variance_by_index() {
        let (empty, _) = PointColours::default().to_xmp();
        let records = [empty[0].clone(), ORANGE.into(), "malformed".into()];
        let points = PointColours::from_xmp(&records, &["-50.0".into(), "0.35".into()]).unwrap();
        assert_eq!(points.get().len(), 1);
        assert_eq!(points.get()[0].variance, 0.35);
        let (records, variance) = points.to_xmp();
        assert_eq!(PointColours::from_xmp(&records, &variance), Some(points));
        assert_eq!(PointColours::from_xmp(&empty, &[]), Some(PointColours::default()));
        assert_eq!(PointColours::from_xmp(&["NaN".into()], &[]), None);
    }
}
