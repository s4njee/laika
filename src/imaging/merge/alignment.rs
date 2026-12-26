//! Register overlaps using normalized local luminance patches and a robust homography.

use crate::imaging::{
    SourceImage,
    perspective::{Mat3, apply},
};

type Point = (f32, f32);
type Pair = (Point, Point);
const DESCRIPTOR: usize = 49;

struct Feature {
    at: Point,
    patch: [f32; DESCRIPTOR],
}

pub(super) struct Features {
    points: Vec<Feature>,
    edge: f32,
}

impl Features {
    pub(super) fn new(source: &SourceImage) -> Self {
        let small = source.shrunk(640);
        let (width, height) = (small.width as usize, small.height as usize);
        let edge = width.max(height) as f32;
        let light: Vec<_> = small
            .rgb
            .chunks_exact(3)
            .map(|p| {
                (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]))
                    / 255.0
            })
            .collect();
        let at = |x: usize, y: usize| light[y * width + x];
        let mut points = Vec::new();
        // Keep points distributed through the frame, including low-contrast overlaps.
        for row in (8..height.saturating_sub(8)).step_by(19) {
            for col in (8..width.saturating_sub(8)).step_by(19) {
                let mut best = (0.00015, col, row);
                for y in row..(row + 19).min(height - 8) {
                    for x in col..(col + 19).min(width - 8) {
                        let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
                        for y in y - 1..=y + 1 {
                            for x in x - 1..=x + 1 {
                                let dx = at(x + 1, y) - at(x - 1, y);
                                let dy = at(x, y + 1) - at(x, y - 1);
                                a += dx * dx;
                                b += dx * dy;
                                c += dy * dy;
                            }
                        }
                        let corner = (a * c - b * b) / (a + c + 0.00001);
                        if corner > best.0 {
                            best = (corner, x, y);
                        }
                    }
                }
                let (score, x, y) = best;
                if score <= 0.00015 {
                    continue;
                }
                let mut patch: [f32; DESCRIPTOR] =
                    std::array::from_fn(|i| at(x + (i % 7) * 2 - 6, y + (i / 7) * 2 - 6));
                let mean = patch.iter().sum::<f32>() / DESCRIPTOR as f32;
                let norm = patch.iter().map(|v| (v - mean).powi(2)).sum::<f32>().sqrt();
                if norm > 0.02 {
                    for v in &mut patch {
                        *v = (*v - mean) / norm;
                    }
                    points.push(Feature {
                        at: (
                            (x as f32 + 0.5 - width as f32 * 0.5) / edge,
                            (y as f32 + 0.5 - height as f32 * 0.5) / edge,
                        ),
                        patch,
                    });
                }
            }
        }
        Self { points, edge }
    }

    /// Map these points to the reference frame. Mutual, unambiguous matches reject repeated
    /// textures before RANSAC fits the projective transform.
    pub(super) fn map_to(&self, reference: &Self) -> Option<Mat3> {
        self.match_to(reference).map(|(transform, _)| transform)
    }

    pub(super) fn match_to(&self, reference: &Self) -> Option<(Mat3, usize)> {
        let mut forward = vec![Nearest::default(); self.points.len()];
        let mut reverse = vec![Nearest::default(); reference.points.len()];
        for (i, a) in self.points.iter().enumerate() {
            for (j, b) in reference.points.iter().enumerate() {
                let error = a
                    .patch
                    .iter()
                    .zip(b.patch)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum();
                forward[i].record(j, error);
                reverse[j].record(i, error);
            }
        }
        let pairs: Vec<Pair> = forward
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let j = m.matched()?;
                (reverse[j].matched() == Some(i))
                    .then_some((self.points[i].at, reference.points[j].at))
            })
            .collect();
        robust(&pairs, 3.5 / reference.edge)
    }
}

#[derive(Clone)]
struct Nearest {
    index: usize,
    distance: f32,
    second: f32,
}

impl Default for Nearest {
    fn default() -> Self {
        Self {
            index: 0,
            distance: f32::INFINITY,
            second: f32::INFINITY,
        }
    }
}

impl Nearest {
    fn record(&mut self, index: usize, distance: f32) {
        if distance < self.distance {
            self.second = self.distance;
            self.distance = distance;
            self.index = index;
        } else {
            self.second = self.second.min(distance);
        }
    }

    fn matched(&self) -> Option<usize> {
        (self.distance < 0.65 && self.distance < 0.72 * self.second).then_some(self.index)
    }
}

fn robust(pairs: &[Pair], tolerance: f32) -> Option<(Mat3, usize)> {
    let minimum = 7.max(pairs.len() / 5);
    if pairs.len() < minimum {
        return None;
    }
    let good = |transform: &Mat3, &(from, to): &Pair| {
        let (x, y) = apply(transform, from.0, from.1);
        (x - to.0).hypot(y - to.1) <= tolerance
    };
    let mut seed = 0x1ca9_f52a_u64;
    let mut pick = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) as usize) % pairs.len()
    };
    let mut best = None;
    let mut count = 0;
    for _ in 0..850 {
        let ids = [pick(), pick(), pick(), pick()];
        let Some(transform) = fit(&ids.map(|i| pairs[i])) else {
            continue;
        };
        let inliers = pairs.iter().filter(|pair| good(&transform, pair)).count();
        if inliers > count {
            count = inliers;
            best = Some(transform);
            if count * 10 > pairs.len() * 9 {
                break;
            }
        }
    }
    let best = best.filter(|_| count >= minimum)?;
    let inliers: Vec<_> = pairs
        .iter()
        .copied()
        .filter(|pair| good(&best, pair))
        .collect();
    fit(&inliers).map(|transform| (transform, inliers.len()))
}

fn fit(pairs: &[Pair]) -> Option<Mat3> {
    // Least squares in normalized photo coordinates, with h33 fixed to one. Partial pivoting
    // rejects collinear four-point samples rather than producing an unstable warp.
    let mut system = [[0.0f64; 9]; 8];
    for &((x, y), (u, v)) in pairs {
        let [x, y, u, v] = [x, y, u, v].map(f64::from);
        for row in [
            [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u],
            [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v],
        ] {
            for i in 0..8 {
                for j in i..9 {
                    system[i][j] += row[i] * row[j];
                }
            }
        }
    }
    for i in 1..8 {
        for j in 0..i {
            system[i][j] = system[j][i];
        }
    }
    for i in 0..8 {
        let pivot = (i..8).max_by(|&a, &b| system[a][i].abs().total_cmp(&system[b][i].abs()))?;
        if system[pivot][i].abs() < 1e-10 {
            return None;
        }
        system.swap(pivot, i);
        let factor = system[i][i];
        for x in &mut system[i][i..] {
            *x /= factor;
        }
        for row in 0..8 {
            if row != i {
                let factor = system[row][i];
                for col in i..9 {
                    system[row][col] -= factor * system[i][col];
                }
            }
        }
    }
    let h = system.map(|row| row[8] as f32);
    h.iter().all(|v| v.is_finite()).then_some([
        [h[0], h[1], h[2]],
        [h[3], h[4], h[5]],
        [h[6], h[7], 1.0],
    ])
}
