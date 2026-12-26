//! Match an intact patch to the boundary around the entire painted stroke.

use std::sync::{Arc, Mutex, OnceLock};

use super::{Item, Rect, Retouches, SourceImage, pixel, stroke_area, stroke_distances};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fill {
    #[default]
    Blend,
    Copy,
}

impl Fill {
    pub(crate) const ALL: [Self; 2] = [Self::Blend, Self::Copy];
    pub(crate) const IDS: &'static [&'static str] = &["blend", "copy"];
    pub(crate) const OPTIONS: &'static [(&'static str, &'static str)] = &[
        (Self::Blend.id(), Self::Blend.label()),
        (Self::Copy.id(), Self::Copy.label()),
    ];

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.id() == id)
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Blend => "blend",
            Self::Copy => "copy",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Blend => "Blend patch",
            Self::Copy => "Copy patch",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Patch {
    /// Fractions of the original's width and height so the same donor works at any zoom.
    pub offset: [f32; 2],
    pub correction: [f32; 3],
}

type Matches = Arc<[OnceLock<Option<Patch>>]>;

/// The preview, detail tiles and source overlay can ask for the same match concurrently.
#[derive(Default)]
pub(crate) struct PatchCache(Mutex<Option<(Retouches, Matches)>>);

impl PatchCache {
    pub fn cached(&self, set: Retouches, index: usize) -> Option<Option<Patch>> {
        let cache = self.0.lock().unwrap_or_else(|err| err.into_inner());
        let (cached, matches) = cache.as_ref()?;
        if *cached != set {
            return None;
        }
        matches.get(index)?.get().copied()
    }

    pub fn get(
        &self,
        guide: &SourceImage,
        set: Retouches,
        index: usize,
        item: &Item,
    ) -> Option<Patch> {
        let matches = {
            let mut cache = self.0.lock().unwrap_or_else(|err| err.into_inner());
            let entry = cache.get_or_insert_with(|| (set, new_matches(set)));
            if entry.0 != set {
                *entry = (set, new_matches(set));
            }
            entry.1.clone()
        };
        *matches[index].get_or_init(|| find(guide, item))
    }
}

fn new_matches(set: Retouches) -> Matches {
    (0..set.get().len()).map(|_| OnceLock::new()).collect()
}

fn find(guide: &SourceImage, item: &Item) -> Option<Patch> {
    let size = guide.width.max(guide.height);
    if size < 3 {
        return None;
    }
    // Keep the search bounded. Copy the chosen donor at the render's resolution.
    let shrink = 512.0 / size.max(512) as f32;
    let width = (guide.width as f32 * shrink).round().max(1.0) as u32;
    let height = (guide.height as f32 * shrink).round().max(1.0) as u32;
    let extent = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let scale = [width as f32, height as f32];
    let points: Vec<_> = item
        .points
        .iter()
        .map(|p| [p[0] * scale[0], p[1] * scale[1]])
        .collect();
    let radius = (item.radius * scale[0].min(scale[1])).max(0.75);
    let guard = radius + 0.75;
    let outer = guard + (radius * 0.25).max(2.0);
    let area = stroke_area(&points, outer).intersect(extent)?;
    let bounds = stroke_area(&points, guard).intersect(extent)?;
    let distances = stroke_distances(&points, outer, area);
    let outside = |x, y| x < 0 || x >= width as i32 || y < 0 || y >= height as i32;
    let painted = |x, y| {
        let [left, top, right, bottom] = area.edges();
        (left..right).contains(&x)
            && (top..bottom).contains(&y)
            && distances[(y - top) as usize * area.width as usize + (x - left) as usize] < guard
    };
    let sample = |x, y| {
        pixel(
            guide,
            [(x as f32 + 0.5) / scale[0], (y as f32 + 0.5) / scale[1]],
        )
    };

    let mut mask = Vec::new();
    let mut boundary = Vec::new();
    for (i, &distance) in distances.iter().enumerate().filter(|&(_, d)| *d < outer) {
        let x = area.x + (i % area.width as usize) as i32;
        let y = area.y + (i / area.width as usize) as i32;
        if distance < guard {
            mask.push([x, y]);
        } else {
            boundary.push([x, y]);
        }
    }
    if boundary.is_empty() {
        return None;
    }
    let context: Vec<_> = boundary
        .iter()
        .step_by(boundary.len().div_ceil(192))
        .map(|&[x, y]| (x, y, sample(x, y)))
        .collect();

    let [left, top, right, bottom] = bounds.edges();
    let mut candidates = Vec::new();
    let mut distance = (radius * 2.25).max(2.0);
    let diagonal = scale[0].hypot(scale[1]);
    while distance <= diagonal {
        for angle in 0..32 {
            let (sin, cos) = (std::f32::consts::TAU * angle as f32 / 32.0).sin_cos();
            candidates.push([
                (cos * distance).round() as i32,
                (sin * distance).round() as i32,
            ]);
        }
        distance *= 1.45;
    }
    // Include the farthest valid horizontal and vertical shifts, even in a narrow photo.
    candidates.extend([
        [-left, 0],
        [width as i32 - right, 0],
        [0, -top],
        [0, height as i32 - bottom],
    ]);
    candidates.sort_unstable();
    candidates.dedup();

    let mut ranked = Vec::new();
    for [dx, dy] in candidates {
        if outside(left + dx, top + dy)
            || outside(right - 1 + dx, bottom - 1 + dy)
            || mask
                .iter()
                .step_by(mask.len().div_ceil(32).max(1))
                .any(|&[x, y]| painted(x + dx, y + dy))
        {
            continue;
        }
        let mut sum = [0.0; 3];
        let mut squares = 0.0;
        let mut count = 0;
        for &(x, y, dest) in &context {
            if outside(x + dx, y + dy) || painted(x + dx, y + dy) {
                continue;
            }
            let source = sample(x + dx, y + dy);
            for c in 0..3 {
                let difference = dest[c] - source[c];
                sum[c] += difference;
                squares += difference * difference;
            }
            count += 1;
        }
        if count * 2 < context.len() {
            continue;
        }
        let mean = sum.map(|s| s / count as f32);
        let mean_sq = mean.iter().map(|v| v * v).sum::<f32>();
        let (score, correction) = match item.fill {
            Fill::Blend => (squares / count as f32 - 0.85 * mean_sq, mean),
            Fill::Copy => (squares / count as f32, [0.0; 3]),
        };
        let score = score + 0.001 * (dx as f32).hypot(dy as f32) / radius;
        ranked.push((score, [dx, dy], correction));
    }

    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    ranked.into_iter().find_map(|(_, [dx, dy], correction)| {
        // Check the full footprint after scoring so the fill cannot sample the object itself.
        mask.iter()
            .all(|&[x, y]| !painted(x + dx, y + dy))
            .then_some(Patch {
                offset: [dx as f32 / scale[0], dy as f32 / scale[1]],
                correction,
            })
    })
}
