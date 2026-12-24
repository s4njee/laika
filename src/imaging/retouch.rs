//! Non-destructive retouching in the oriented original's coordinates, before color and geometry.

use std::sync::{Arc, LazyLock, Mutex};

use serde_json::{Value, json};

use super::{Prepared, SourceImage, develop::encode_srgb};

mod remove;
pub(crate) use remove::{Fill, PatchCache};

pub(crate) const MAX_ITEMS: usize = 512;
pub(crate) const MAX_POINTS: usize = 1024;
pub(crate) const MIN_RADIUS: f32 = 0.001;
pub(crate) const MAX_RADIUS: f32 = 0.22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Heal,
    Clone,
    Remove,
    RedEye,
    PetEye,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Heal => "Heal",
            Self::Clone => "Clone",
            Self::Remove => "Remove",
            Self::RedEye => "Red eye",
            Self::PetEye => "Pet eye",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Heal => "heal",
            Self::Clone => "clone",
            Self::Remove => "remove",
            Self::RedEye => "red-eye",
            Self::PetEye => "pet-eye",
        }
    }

    pub(crate) fn uses_source(self) -> bool {
        matches!(self, Self::Heal | Self::Clone)
    }

    pub(crate) fn is_eye(self) -> bool {
        matches!(self, Self::RedEye | Self::PetEye)
    }
}

/// The source marks the sample under the first point. The same translation follows the stroke.
/// Radius is a fraction of the short edge, keeping the brush round on a non-square photo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub kind: Kind,
    pub points: Vec<[f32; 2]>,
    pub source: [f32; 2],
    pub radius: f32,
    pub feather: f32,
    pub opacity: f32,
    pub darken: f32,
    pub enabled: bool,
    pub fill: Fill,
}

/// Immutable handles keep Settings cheap to copy. Catalog data stores the strokes themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Retouches(usize);

static SETS: LazyLock<Mutex<Vec<Arc<[Item]>>>> = LazyLock::new(|| Mutex::new(vec![Arc::from([])]));

impl Retouches {
    pub(crate) fn of(items: Vec<Item>) -> Self {
        let mut sets = SETS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = sets.iter().position(|set| set.as_ref() == items.as_slice()) {
            Self(at)
        } else {
            let at = sets.len();
            sets.push(items.into());
            Self(at)
        }
    }

    pub(crate) fn get(self) -> Arc<[Item]> {
        SETS.lock().unwrap_or_else(|e| e.into_inner())[self.0].clone()
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn to_json(self) -> Value {
        Value::Array(
            self.get()
                .iter()
                .map(|item| {
                    let mut value = json!({
                        "kind": item.kind.id(), "points": item.points, "source": item.source,
                        "radius": item.radius, "feather": item.feather, "opacity": item.opacity,
                        "darken": item.darken, "enabled": item.enabled,
                    });
                    if item.kind == Kind::Remove {
                        value["fill"] = json!(item.fill.id());
                    }
                    value
                })
                .collect(),
        )
    }

    pub(crate) fn from_json(value: &Value) -> Self {
        fn number(value: &Value) -> Option<f32> {
            value.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
        }
        fn point(value: &Value) -> Option<[f32; 2]> {
            let [x, y] = value.as_array()?.as_slice() else {
                return None;
            };
            Some([number(x)?.clamp(0.0, 1.0), number(y)?.clamp(0.0, 1.0)])
        }
        let Some(list) = value.as_array() else {
            return Self::default();
        };
        Self::of(
            list.iter()
                .take(MAX_ITEMS)
                .filter_map(|value| {
                    let kind = match value["kind"].as_str()? {
                        "heal" => Kind::Heal,
                        "clone" => Kind::Clone,
                        "remove" => Kind::Remove,
                        "red-eye" => Kind::RedEye,
                        "pet-eye" => Kind::PetEye,
                        _ => return None,
                    };
                    let points: Vec<_> = value["points"]
                        .as_array()?
                        .iter()
                        .take(MAX_POINTS)
                        .filter_map(point)
                        .collect();
                    let anchor = *points.first()?;
                    Some(Item {
                        kind,
                        points,
                        source: point(&value["source"]).unwrap_or(anchor),
                        radius: number(&value["radius"])
                            .unwrap_or(0.015)
                            .clamp(MIN_RADIUS, MAX_RADIUS),
                        feather: number(&value["feather"]).unwrap_or(0.35).clamp(0.0, 1.0),
                        opacity: number(&value["opacity"]).unwrap_or(1.0).clamp(0.0, 1.0),
                        darken: number(&value["darken"]).unwrap_or(0.55).clamp(0.0, 1.0),
                        enabled: value["enabled"].as_bool().unwrap_or(true),
                        fill: value["fill"]
                            .as_str()
                            .and_then(Fill::from_id)
                            .unwrap_or_default(),
                    })
                })
                .collect(),
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn edges(self) -> [i32; 4] {
        [
            self.x,
            self.y,
            self.x + self.width as i32,
            self.y + self.height as i32,
        ]
    }

    fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
        (right > left && bottom > top).then(|| Self {
            x: left,
            y: top,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let [l, t, r, b] = self.edges();
        let [x, y, right, bottom] = other.edges();
        Self::from_edges(l.max(x), t.max(y), r.min(right), b.min(bottom))
    }
}

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|n| {
        let v = n as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
});

fn light(image: &SourceImage, x: i32, y: i32) -> [f32; 3] {
    let x = x.clamp(0, image.width as i32 - 1) as usize;
    let y = y.clamp(0, image.height as i32 - 1) as usize;
    let at = (y * image.width as usize + x) * 3;
    match &image.linear {
        Some(linear) => [0, 1, 2].map(|c| linear[at + c]),
        None => [0, 1, 2].map(|c| LINEAR[image.rgb[at + c] as usize]),
    }
}

fn write(image: &mut SourceImage, x: i32, y: i32, value: [f32; 3]) {
    let at = (y as usize * image.width as usize + x as usize) * 3;
    if let Some(linear) = &mut image.linear {
        linear[at..at + 3].copy_from_slice(&value);
    }
    for (byte, light) in image.rgb[at..at + 3].iter_mut().zip(value) {
        *byte = (encode_srgb(light).clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

pub(crate) struct Donor {
    rect: Rect,
    light: Vec<[f32; 3]>,
}

impl Donor {
    pub(crate) fn read(rect: Rect, image: &SourceImage, origin: (i32, i32)) -> Self {
        let light = (rect.y..rect.y + rect.height as i32)
            .flat_map(|y| {
                (rect.x..rect.x + rect.width as i32)
                    .map(move |x| light(image, x - origin.0, y - origin.1))
            })
            .collect();
        Self { rect, light }
    }

    fn sample(&self, x: i32, y: i32) -> [f32; 3] {
        let x = (x - self.rect.x).clamp(0, self.rect.width as i32 - 1) as usize;
        let y = (y - self.rect.y).clamp(0, self.rect.height as i32 - 1) as usize;
        self.light[y * self.rect.width as usize + x]
    }
}

fn pixel(image: &SourceImage, at: [f32; 2]) -> [f32; 3] {
    light(
        image,
        (at[0] * image.width as f32) as i32,
        (at[1] * image.height as f32) as i32,
    )
}

fn ring(radius: f32, aspect: f32) -> impl Iterator<Item = [f32; 2]> {
    let rx = radius / aspect.max(1.0);
    let ry = radius * aspect.min(1.0);
    (0..24).map(move |n| {
        let (sin, cos) = (std::f32::consts::TAU * n as f32 / 24.0).sin_cos();
        [rx * cos, ry * sin]
    })
}

fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

/// Match the neighborhood outside the defect. Candidate patches stay a full radius on-image.
pub(crate) fn auto_source(image: &SourceImage, at: [f32; 2], radius: f32) -> [f32; 2] {
    let aspect = image.width as f32 / image.height.max(1) as f32;
    let ry = (radius * aspect.min(1.0)).max(1.0 / image.height.max(1) as f32);
    let rx = (radius / aspect.max(1.0)).max(1.0 / image.width.max(1) as f32);
    let mut best = (f32::INFINITY, at);
    for distance in [2.3, 3.5, 5.0] {
        for offset in ring(radius * distance, aspect) {
            let candidate = add(at, offset);
            if !(rx..=1.0 - rx).contains(&candidate[0]) || !(ry..=1.0 - ry).contains(&candidate[1])
            {
                continue;
            }
            let error = ring(radius * 1.16, aspect)
                .map(|off| {
                    let a = pixel(image, add(at, off));
                    let b = pixel(image, add(candidate, off));
                    (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>()
                })
                .sum::<f32>()
                + distance * 0.001;
            if error < best.0 {
                best = (error, candidate);
            }
        }
    }
    best.1
}

fn heal_offset(image: &SourceImage, item: &Item) -> [f32; 3] {
    let aspect = image.width as f32 / image.height.max(1) as f32;
    let mut total = [0.0; 3];
    for off in ring(item.radius * 1.16, aspect) {
        let dest = pixel(image, add(item.points[0], off));
        let source = pixel(image, add(item.source, off));
        for c in 0..3 {
            total[c] += (dest[c] - source[c]) / 24.0;
        }
    }
    total
}

fn eye(rgb: [f32; 3], kind: Kind, darken: f32) -> [f32; 3] {
    let [r, g, b] = rgb;
    let neutral = (g + b) * 0.5;
    if kind == Kind::RedEye {
        let red = (((r - g.max(b)) / r.max(0.01) - 0.22) * 2.25).clamp(0.0, 1.0);
        let pupil = neutral * (1.0 - darken * 0.75);
        rgb.map(|v| v + (pupil - v) * red)
    } else {
        let high = r.max(g).max(b);
        let low = r.min(g).min(b);
        // Neutral flash catchlights retain their brightness.
        let color = ((high - low) / high.max(0.002) * 1.7).clamp(0.0, 1.0);
        let pupil = (r + g + b) / 3.0 * (1.0 - darken * color);
        rgb.map(|v| v + (pupil - v) * color)
    }
}

fn distance_to_segment(at: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (x, y) = (at[0] - a[0], at[1] - a[1]);
    let ratio = ((x * dx + y * dy) / (dx * dx + dy * dy).max(f32::EPSILON)).clamp(0.0, 1.0);
    (x - dx * ratio).hypot(y - dy * ratio)
}

fn span(a: [f32; 2], b: [f32; 2], radius: f32) -> Rect {
    let left = (a[0].min(b[0]) - radius).floor() as i32;
    let top = (a[1].min(b[1]) - radius).floor() as i32;
    let right = (a[0].max(b[0]) + radius).ceil() as i32;
    let bottom = (a[1].max(b[1]) + radius).ceil() as i32;
    Rect::from_edges(left, top, right, bottom).expect("positive radius")
}

fn stroke_area(points: &[[f32; 2]], radius: f32) -> Rect {
    let mut low = points[0];
    let mut high = low;
    for point in points {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    span(low, high, radius)
}

fn stroke_distances(points: &[[f32; 2]], radius: f32, area: Rect) -> Vec<f32> {
    let width = area.width as usize;
    let mut distances = vec![radius; width * area.height as usize];
    let mut a = points[0];
    for &b in points {
        if let Some(segment) = span(a, b, radius).intersect(area) {
            let [left, top, right, bottom] = segment.edges();
            for y in top..bottom {
                for x in left..right {
                    let distance = distance_to_segment([x as f32 + 0.5, y as f32 + 0.5], a, b);
                    let at = (y - area.y) as usize * width + (x - area.x) as usize;
                    distances[at] = distances[at].min(distance);
                }
            }
        }
        a = b;
    }
    distances
}

/// Apply edits to a full decode or tile, including its processing apron. Donors always come from
/// the unedited original, even where a clone crosses image tiles or overlaps another correction.
pub(crate) fn apply<E>(
    image: &mut SourceImage,
    origin: (i32, i32),
    full: (u32, u32),
    guide: &Prepared,
    settings: Retouches,
    mut read: impl FnMut(Rect) -> Result<Donor, E>,
) -> Result<(), E> {
    let extent = Rect {
        x: 0,
        y: 0,
        width: full.0,
        height: full.1,
    };
    let tile = Rect {
        x: origin.0,
        y: origin.1,
        width: image.width,
        height: image.height,
    };
    let Some(tile) = tile.intersect(extent) else {
        return Ok(());
    };
    let scale = [full.0 as f32, full.1 as f32];
    for (index, item) in settings
        .get()
        .iter()
        .enumerate()
        .filter(|(_, item)| item.enabled && item.opacity > 0.0)
    {
        let Some(&first) = item.points.first() else {
            continue;
        };
        let radius = (item.radius * scale[0].min(scale[1])).max(0.75);
        let points: Vec<_> = item
            .points
            .iter()
            .map(|at| [at[0] * scale[0], at[1] * scale[1]])
            .collect();
        let Some(area) = stroke_area(&points, radius).intersect(tile) else {
            continue;
        };
        let (offset, correction) = match item.kind {
            Kind::Remove => {
                let Some(patch) = guide
                    .remove_patches
                    .get(&guide.source, settings, index, item)
                else {
                    continue;
                };
                (patch.offset, patch.correction)
            }
            Kind::Heal => (
                [item.source[0] - first[0], item.source[1] - first[1]],
                heal_offset(&guide.source, item),
            ),
            Kind::Clone => (
                [item.source[0] - first[0], item.source[1] - first[1]],
                [0.0; 3],
            ),
            Kind::RedEye | Kind::PetEye => ([0.0; 2], [0.0; 3]),
        };
        let dx = (offset[0] * scale[0]).round() as i32;
        let dy = (offset[1] * scale[1]).round() as i32;
        let donor = if !item.kind.is_eye() {
            let [l, t, r, b] = area.edges();
            let clamp_x = |x: i32| x.clamp(0, full.0 as i32 - 1);
            let clamp_y = |y: i32| y.clamp(0, full.1 as i32 - 1);
            let bounds = Rect::from_edges(
                clamp_x(l + dx),
                clamp_y(t + dy),
                clamp_x(r - 1 + dx) + 1,
                clamp_y(b - 1 + dy) + 1,
            )
            .expect("clamped donor rectangle");
            Some(read(bounds)?)
        } else {
            None
        };
        let width = area.width as usize;
        let softness = (item.feather * radius).max(0.75);
        let distances = stroke_distances(&points, radius, area);
        for (i, distance) in distances
            .into_iter()
            .enumerate()
            .filter(|&(_, d)| d < radius)
        {
            let w = ((radius - distance) / softness).min(1.0);
            let alpha = w * w * (3.0 - 2.0 * w) * item.opacity;
            let x = area.x + (i % width) as i32;
            let y = area.y + (i / width) as i32;
            let original = light(image, x - origin.0, y - origin.1);
            let replacement = if let Some(donor) = &donor {
                let sampled = donor.sample(x + dx, y + dy);
                [0, 1, 2].map(|c| sampled[c] + correction[c])
            } else {
                eye(original, item.kind, item.darken)
            };
            let mixed = [0, 1, 2].map(|c| original[c] + (replacement[c] - original[c]) * alpha);
            write(image, x - origin.0, y - origin.1, mixed);
        }
    }
    Ok(())
}

pub(crate) fn corrected(guide: &Prepared, set: Retouches) -> SourceImage {
    let image = &guide.source;
    let mut out = SourceImage::clone(image);
    let result: Result<(), std::convert::Infallible> = apply(
        &mut out,
        (0, 0),
        (image.width, image.height),
        guide,
        set,
        |rect| Ok(Donor::read(rect, image, (0, 0))),
    );
    result.unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::{DEFAULT_WHITE, Prepared, Settings, Show, develop_showing, develop16};

    fn image(w: u32, h: u32, pattern: impl Fn(u32, u32) -> [u8; 3]) -> SourceImage {
        let picture = image::RgbImage::from_fn(w, h, |x, y| image::Rgb(pattern(x, y)));
        SourceImage::from_dynamic(&image::DynamicImage::ImageRgb8(picture), w.max(h))
    }

    fn item(kind: Kind, center: [f32; 2], source: [f32; 2], radius: f32) -> Item {
        Item {
            kind,
            points: vec![center],
            source,
            radius,
            feather: 0.3,
            opacity: 1.0,
            darken: 0.6,
            enabled: true,
            fill: Fill::default(),
        }
    }

    fn code(image: &SourceImage, x: u32, y: u32) -> [u8; 3] {
        let start = ((y * image.width + x) * 3) as usize;
        image.rgb[start..start + 3].try_into().unwrap()
    }

    #[test]
    fn visualize_and_heal_thirty_dust_spots_in_the_preview_and_export() {
        let step = 268;
        let centers: Vec<_> = (0..30)
            .map(|i| (256 + step * (i % 6), 180 + step * (i / 6)))
            .collect();
        let (width, height) = (1904, 1448);
        let sky = |x: u32, y: u32| {
            let delta = (x / 80 + y / 100) as u8;
            [120 + delta, 157 + delta, 200 + delta]
        };
        let dusty = image(width, height, |x, y| {
            if centers
                .iter()
                .any(|&(u, v)| (x as i32 - u as i32).pow(2) + (y as i32 - v as i32).pow(2) < 272)
            {
                [51, 65, 93]
            } else {
                sky(x, y)
            }
        });
        let pristine = image(width, height, sky);
        let mut settings = Settings::default();
        let prepared = Prepared::for_one_develop(Arc::new(dusty));
        let spots = develop_showing(&prepared, &settings, DEFAULT_WHITE, Show::Spots(75));
        let at = |x, y| ((y * width + x) * 4) as usize;
        assert!((248..=280).any(|x| spots.bgra[at(x, 180)] > 60));
        assert!(spots.bgra[at(120, 120)] < 20);
        settings.retouches = Retouches::of(
            centers
                .iter()
                .map(|&(x, y)| {
                    let at = [
                        (x as f32 + 0.5) / width as f32,
                        (y as f32 + 0.5) / height as f32,
                    ];
                    let radius = 32.0 / height as f32;
                    item(
                        Kind::Heal,
                        at,
                        auto_source(&prepared.source, at, radius),
                        radius,
                    )
                })
                .collect(),
        );
        let clean = corrected(&prepared, settings.retouches);
        for &(x, y) in &centers {
            for (actual, wanted) in code(&clean, x, y).into_iter().zip(sky(x, y)) {
                assert!(
                    actual.abs_diff(wanted) <= 4,
                    "spot ({x}, {y}): {actual} vs {wanted}"
                );
            }
        }
        assert_eq!(code(&clean, 5, 5), sky(5, 5));
        let began = std::time::Instant::now();
        let preview = develop_showing(&prepared, &settings, DEFAULT_WHITE, Show::Photo);
        println!(
            "30 repairs at {width}×{height}: {:.1} ms to develop the CPU preview",
            began.elapsed().as_secs_f64() * 1000.0
        );
        let expected = develop16(
            &Prepared::for_one_develop(Arc::new(pristine)),
            &Settings::default(),
            DEFAULT_WHITE,
        );
        let exported = develop16(&prepared, &settings, DEFAULT_WHITE);
        for (x, y) in centers {
            let i = ((y * width + x) * 3) as usize;
            assert!(preview.bgra[at(x, y)] > 170);
            for c in 0..3 {
                assert!(exported.rgb[i + c].abs_diff(expected.rgb[i + c]) < 1700);
            }
        }
        let stored = crate::db::settings_to_json(&settings);
        assert_eq!(crate::db::settings_from_json(&stored), settings);
    }

    #[test]
    fn a_brush_crosses_a_tile_using_its_original_donor() {
        let pattern = |x: u32, _| if x < 40 { [220, 25, 45] } else { [45, 50, 200] };
        let prepared = Prepared::for_one_develop(Arc::new(image(120, 60, pattern)));
        let original = &prepared.source;
        let mut stroke = item(Kind::Clone, [0.68, 0.4], [0.16, 0.4], 0.12);
        stroke.points.push([0.68, 0.65]);
        let set = Retouches::of(vec![stroke]);
        let whole = corrected(&prepared, set);
        let mut tile = image(32, 30, |x, y| pattern(x + 64, y + 14));
        apply(&mut tile, (64, 14), (120, 60), &prepared, set, |rect| {
            Ok::<_, std::convert::Infallible>(Donor::read(rect, original, (0, 0)))
        })
        .unwrap();
        assert_eq!(code(&tile, 17, 15), [220, 25, 45]);
        assert_eq!(code(&tile, 3, 15), [45, 50, 200]);
        for y in 0..tile.height {
            for x in 0..tile.width {
                assert_eq!(code(&tile, x, y), code(&whole, x + 64, y + 14));
            }
        }
    }

    #[test]
    fn remove_fills_a_long_object_against_sky_and_textured_grass() {
        let (width, height) = (240, 180);
        for textured in [false, true] {
            let background = |x: u32, y: u32| {
                if textured {
                    let blade = ((x * 17 + y * 37) ^ (x * y * 11)) as u8 % 27;
                    [47 + blade, 105 + blade, 39 + blade / 2]
                } else {
                    let gradient = (x / 13 + y / 5) as u8;
                    [93 + gradient, 138 + gradient, 180 + gradient]
                }
            };
            // A post well outside the first dab, with a wider top.
            let obstructed = |x, y| {
                if (35..=145).contains(&y)
                    && ((115..=124).contains(&x)
                        || (35..=45).contains(&y) && (111..=128).contains(&x))
                {
                    [13, 15, 22]
                } else {
                    background(x, y)
                }
            };
            let prepared = Prepared::for_one_develop(Arc::new(image(width, height, obstructed)));
            let mut stroke = item(
                Kind::Remove,
                [0.5, 40.0 / 180.0],
                [0.5, 40.0 / 180.0],
                0.083,
            );
            stroke.points.extend([[0.5, 0.58], [0.5, 0.80]]);
            let mut settings = Settings::default();
            settings.retouches = Retouches::of(vec![stroke.clone()]);
            let repaired = corrected(&prepared, settings.retouches);
            let max_error = if textured { 28 } else { 5 };
            for y in 28..157 {
                for x in 102..137 {
                    for (actual, expected) in
                        code(&repaired, x, y).into_iter().zip(background(x, y))
                    {
                        assert!(
                            actual.abs_diff(expected) <= max_error,
                            "textured={textured}, ({x}, {y}): {actual} vs {expected}"
                        );
                    }
                }
            }
            assert_eq!(code(&repaired, 45, 45), background(45, 45));

            let mut tile = image(36, 30, |x, y| obstructed(x + 102, y + 85));
            apply(
                &mut tile,
                (102, 85),
                (width, height),
                &prepared,
                settings.retouches,
                |rect| {
                    Ok::<_, std::convert::Infallible>(Donor::read(rect, &prepared.source, (0, 0)))
                },
            )
            .unwrap();
            for y in 0..tile.height {
                for x in 0..tile.width {
                    assert_eq!(code(&tile, x, y), code(&repaired, x + 102, y + 85));
                }
            }

            let pristine = Prepared::for_one_develop(Arc::new(image(width, height, background)));
            let expected = develop16(&pristine, &Settings::default(), DEFAULT_WHITE);
            let export = develop16(&prepared, &settings, DEFAULT_WHITE);
            let preview = develop_showing(&prepared, &settings, DEFAULT_WHITE, Show::Photo);
            for y in [40, 90, 142] {
                let i = (y * width + 120) as usize;
                assert!(preview.bgra[i * 4 + 1] > 95);
                for c in 0..3 {
                    let tolerance = if textured { 9600 } else { 1900 };
                    assert!(export.rgb[i * 3 + c].abs_diff(expected.rgb[i * 3 + c]) <= tolerance);
                }
            }

            stroke.fill = Fill::Copy;
            let copy = Retouches::of(vec![stroke.clone()]);
            let patch = prepared
                .remove_patches
                .get(&prepared.source, copy, 0, &stroke)
                .unwrap();
            let dx = (width as f32 * patch.offset[0]).round() as i32;
            let dy = (height as f32 * patch.offset[1]).round() as i32;
            let repaired = corrected(&prepared, copy);
            assert_eq!(
                code(&repaired, 120, 90),
                background((120 + dx) as u32, (90 + dy) as u32,)
            );
            assert_eq!(Retouches::from_json(&copy.to_json()), copy);
            stroke.enabled = false;
            assert_eq!(
                corrected(&prepared, Retouches::of(vec![stroke])).rgb,
                prepared.source.rgb
            );
        }
    }

    #[test]
    fn eye_correction_preserves_neutral_glints() {
        let pupil = eye([0.8, 0.09, 0.06], Kind::RedEye, 0.6);
        assert!(pupil[0] < 0.07 && (pupil[0] - pupil[1]).abs() < 0.001);
        let pet = eye([0.12, 0.72, 0.21], Kind::PetEye, 0.6);
        assert!(pet[1] < 0.2 && (pet[1] - pet[0]).abs() < 0.001);
        for kind in [Kind::RedEye, Kind::PetEye] {
            assert_eq!(eye([0.94; 3], kind, 1.0), [0.94; 3]);
        }
    }
}
