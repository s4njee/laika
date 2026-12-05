//! Perspective correction ("Upright"): a camera-rotation model of perspective, its homography,
//! and estimating it from the picture itself or from guide lines drawn by the user.
//!
//! # Coordinates
//!
//! Everything here works in one coordinate system: the origin is the image centre, x points to
//! the right, y points DOWN, and one unit is half the image diagonal. A `w`×`h` pixel image spans
//! x in `[-w/d, w/d]` and y in `[-h/d, h/d]` with `d = sqrt(w² + h²)`; the centre of pixel
//! `(px, py)` is at `((2·px + 1 - w) / d, (2·py + 1 - h) / d)`. Focal lengths use the same unit:
//! `focal = (35 mm-equivalent focal length) / 21.63`.
//!
//! # The model
//!
//! A point `(x, y)` of the photo is the ray `(x, y, focal)` of a pinhole camera looking along +z
//! (x right, y down, z into the scene: a right-handed frame). A [`Rectify`] turns that camera back
//! to where it should have pointed, by the rotation
//!
//! ```text
//! R = Ry(yaw) · Rx(pitch) · Rz(roll)
//!
//!          | 1   0       0     |          |  cos y  0  sin y |          | cos r  -sin r  0 |
//! Rx(p) =  | 0   cos p  -sin p |  Ry(y) = |  0      1  0     |  Rz(r) = | sin r   cos r  0 |
//!          | 0   sin p   cos p |          | -sin y  0  cos y |          | 0       0      1 |
//! ```
//!
//! applied to the rays of the photo as shot: roll first (about the lens axis), then pitch, then
//! yaw. That is the camera-to-world rotation of a camera that was aimed by yawing, then pitching,
//! then rolling, so the three angles are the camera's own, undone. Each matrix is the ordinary
//! right-handed rotation about its axis. The homography is `K·R·K⁻¹` with `K = diag(f, f, 1)`,
//! followed by a shift and a uniform scale that put the image centre back at the centre and make
//! the scale there 1 (see [`Rectify::matrix`]). Neither changes which lines are upright.
//!
//! # Signs (what a positive angle does to the picture)
//!
//! * **pitch > 0** undoes a camera tilted UP: verticals that lean together towards the top of the
//!   frame are spread apart again, so the top of the picture gets larger and the bottom smaller.
//! * **yaw > 0** undoes a camera turned to the RIGHT: horizontals that close in towards the right
//!   are opened up, so the right side of the picture gets larger and the left smaller.
//! * **roll > 0** turns the picture CLOCKWISE on screen. It undoes a camera rolled clockwise
//!   (seen from behind), whose horizon runs up towards the right.
//!
//! In direction terms: with the world's "down" seen by the camera as the unit ray `dv` and the
//! scene's "right" as `dh`, the rotation satisfies `R·dv = (0, 1, 0)` and `R·dh = (1, 0, 0)`.
//! Because of the composition order `dv = (sin r·cos p, cos r·cos p, -sin p)` does not involve
//! yaw, so pitch and roll come from the verticals alone and yaw from the horizontals. When the
//! two families are not at right angles for the focal length in use, the verticals win: they are
//! made exactly vertical, and the horizontals are made parallel (their vanishing point is sent
//! to infinity) but may keep a small common slope.
//!
//! # Estimation
//!
//! [`upright`] finds straight edges in a reduced copy of the picture, groups the near-vertical
//! and the near-horizontal ones around a vanishing point each, and reads the angles off those.
//! [`guided`] does the same from two to four segments drawn by hand.
//!
//! Both take the lens axis to pass through the image centre and the lens to draw straight lines
//! straight, so they want the whole frame (not a crop, whose centre and half-diagonal differ)
//! with any lens distortion already removed.

/// A 3×3 homography, row-major: `m[row][col]`.
pub type Mat3 = [[f32; 3]; 3];

/// The homography that leaves every point where it is.
pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The matrix product `a · b` (apply `b` first, then `a`).
pub fn multiply(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut out = [[0.0f32; 3]; 3];
    for (row, a_row) in out.iter_mut().zip(a) {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a_row[k] as f64 * b[k][j] as f64).sum::<f64>() as f32;
        }
    }
    out
}

/// The inverse, or None when the matrix is singular (or not finite).
pub fn invert(m: &Mat3) -> Option<Mat3> {
    let a = m.map(|row| row.map(|v| v as f64));
    let cof = |r0: usize, r1: usize, c0: usize, c1: usize| a[r0][c0] * a[r1][c1] - a[r0][c1] * a[r1][c0];
    let adj = [
        [cof(1, 2, 1, 2), -cof(0, 2, 1, 2), cof(0, 1, 1, 2)],
        [-cof(1, 2, 0, 2), cof(0, 2, 0, 2), -cof(0, 1, 0, 2)],
        [cof(1, 2, 0, 1), -cof(0, 2, 0, 1), cof(0, 1, 0, 1)],
    ];
    let det = a[0][0] * adj[0][0] + a[0][1] * adj[1][0] + a[0][2] * adj[2][0];
    let scale = a.iter().flatten().fold(0.0f64, |s, v| s.max(v.abs()));
    if !det.is_finite() || det.abs() <= 1e-12 * scale * scale * scale {
        return None;
    }
    Some(adj.map(|row| row.map(|v| (v / det) as f32)))
}

/// Apply a homography to a point.
///
/// A point on the homography's horizon (where the divisor is zero) comes back non-finite.
pub fn apply(m: &Mat3, x: f32, y: f32) -> (f32, f32) {
    let w = m[2][0] * x + m[2][1] * y + m[2][2];
    ((m[0][0] * x + m[0][1] * y + m[0][2]) / w, (m[1][0] * x + m[1][1] * y + m[1][2]) / w)
}

/// A perspective correction: the camera turned back by these angles (degrees).
/// pitch undoes a camera tilted up or down (converging verticals), yaw undoes one turned
/// left or right (converging horizontals), roll undoes a tilted horizon.
///
/// Positive pitch undoes a camera tilted up, positive yaw one turned to the right, and positive
/// roll turns the picture clockwise; see the module docs for the rotation order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rectify {
    pub pitch: f32,
    pub yaw: f32,
    pub roll: f32,
    /** in half-diagonals */
    pub focal: f32,
}

/// The focal length assumed when the photo's own isn't known (about a 28 mm lens on full frame).
pub const DEFAULT_FOCAL: f32 = 1.3;

impl Rectify {
    pub const NONE: Rectify = Rectify { pitch: 0.0, yaw: 0.0, roll: 0.0, focal: DEFAULT_FOCAL };

    pub fn is_none(&self) -> bool {
        self.pitch == 0.0 && self.yaw == 0.0 && self.roll == 0.0
    }

    /// The homography taking a point of the photo as shot to where it belongs in the corrected
    /// photo. Normalised so the image centre stays at the centre and the scale at the centre
    /// stays 1 (the determinant of the Jacobian at the centre is 1), so a correction neither
    /// shifts nor zooms the middle of the photo.
    ///
    /// Pitch and yaw are held to ±85° here so the matrix stays finite, and a focal length that
    /// is not a positive number is read as [`DEFAULT_FOCAL`].
    pub fn matrix(&self) -> Mat3 {
        if self.is_none() {
            return IDENTITY;
        }
        narrow(&self.forward())
    }

    /// Its inverse: corrected photo -> photo as shot (what a resampler needs).
    pub fn inverse(&self) -> Mat3 {
        if self.is_none() {
            return IDENTITY;
        }
        // (S·T·H)⁻¹ = H⁻¹·T⁻¹·S⁻¹, and H⁻¹ = K·Rᵀ·K⁻¹ is H with the rotation transposed.
        let (_, cx, cy, scale) = self.parts();
        let (r, f) = self.model();
        let k = [f, f, 1.0];
        let mut hinv = [[0.0f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                hinv[i][j] = r[j][i] * k[i] / k[j];
            }
        }
        let undo = [[1.0 / scale, 0.0, cx], [0.0, 1.0 / scale, cy], [0.0, 0.0, 1.0]];
        let mut m = mul3(&hinv, &undo);
        let w = m[2][2];
        for v in m.iter_mut().flatten() {
            *v /= w;
        }
        narrow(&m)
    }

    /// The rotation and the focal length this correction stands for, made safe to use.
    fn model(&self) -> (M3, f64) {
        let angle = |deg: f32, limit: f64| {
            if deg.is_finite() { (deg as f64).clamp(-limit, limit) * DEG } else { 0.0 }
        };
        let f = if self.focal.is_finite() && self.focal > 1e-3 { self.focal } else { DEFAULT_FOCAL };
        (rotation(angle(self.pitch, 85.0), angle(self.yaw, 85.0), angle(self.roll, 360.0)), f as f64)
    }

    /// `K·R·K⁻¹`, where it sends the image centre, and the scale that undoes its zoom there.
    fn parts(&self) -> (M3, f64, f64, f64) {
        let (r, f) = self.model();
        let k = [f, f, 1.0];
        let mut h = [[0.0f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                h[i][j] = r[i][j] * k[i] / k[j];
            }
        }
        // The centre (0, 0, 1) lands on the third column. A homography's Jacobian determinant at
        // a point is det(H) / w³; det(H) is 1 here, so scaling by w^1.5 brings it back to 1.
        let w = h[2][2];
        (h, h[0][2] / w, h[1][2] / w, w.powf(1.5))
    }

    fn forward(&self) -> M3 {
        let (h, cx, cy, scale) = self.parts();
        let w = h[2][2];
        let mut m = [[0.0f64; 3]; 3];
        for j in 0..3 {
            m[0][j] = scale * (h[0][j] - cx * h[2][j]) / w;
            m[1][j] = scale * (h[1][j] - cy * h[2][j]) / w;
            m[2][j] = h[2][j] / w;
        }
        (m[0][2], m[1][2], m[2][2]) = (0.0, 0.0, 1.0);
        m
    }
}

/// What [`upright`] should correct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Roll only.
    Level,
    /// Verticals made vertical: pitch and roll.
    Vertical,
    /// Verticals vertical and horizontals horizontal: pitch, yaw and roll.
    Full,
    /// Whichever of those the picture clearly supports, in moderation.
    Auto,
}

/// Estimate the correction from the image. `luma` is w*h values in 0..1, row-major.
/// `focal` is the photo's focal length in half-diagonals when known.
/// Level: roll only. Vertical: make verticals vertical (pitch and roll). Full: verticals vertical and
/// horizontals horizontal (pitch, yaw and roll). Auto: whichever of those the image clearly supports,
/// held to moderate angles, preferring a natural look over a complete correction.
/// None when the image has no lines clear enough to go by.
///
/// Results are held to |pitch|, |yaw| ≤ 40° and |roll| ≤ 20°. Auto holds them to 20° and 10°:
/// it eases pitch off towards 20°, leaves out a yaw that would exceed it (an oblique view is
/// taken as meant), and never squares up horizontals without verticals to go by.
///
/// Every mode falls back to what the picture does support. Lines that agree on a direction but
/// are too few or too close together to place a vanishing point only level the picture, so
/// Vertical and Full can come back with a roll alone, and Full with only the family it found.
/// When `focal` is None, Full and Auto work the focal length out from the two vanishing points
/// if both are near enough to pin it down, and otherwise assume [`DEFAULT_FOCAL`]; the value
/// used is returned in the result.
pub fn upright(mode: Mode, luma: &[f32], w: usize, h: usize, focal: Option<f32>) -> Option<Rectify> {
    if w.checked_mul(h).is_none_or(|n| n == 0 || luma.len() < n) {
        return None;
    }
    let known = sane_focal(focal);
    let mut f = known.unwrap_or(DEFAULT_FOCAL as f64);
    let (v_lines, h_lines) = find_lines(luma, w, h)?;
    let need = if mode == Mode::Auto { &CAUTIOUS } else { &NORMAL };
    let verticals = fit_family(&v_lines, true, f, need);
    let horizontals = fit_family(&h_lines, false, f, need);

    // A family that only shares a direction can turn the picture but says nothing of
    // perspective; one that converges gives a vanishing point to work from.
    let (v, hz) = (verticals.as_ref(), horizontals.as_ref());
    let level = level_roll(v, hz, f);
    let (mut pitch, mut yaw) = (0.0f64, 0.0f64);
    let mut roll: f64;
    match (mode, v, hz) {
        (Mode::Vertical, Some(v), _) | (Mode::Full | Mode::Auto, Some(v), None) if !v.parallel => {
            (pitch, roll) = vertical_angles(direction(&v.point, f));
        }
        (Mode::Full | Mode::Auto, Some(v), Some(hz)) if !v.parallel || !hz.parallel => {
            if known.is_none() && !v.parallel && !hz.parallel {
                f = focal_from(&v.point, &hz.point, FOCAL_REACH).unwrap_or(f);
            }
            (pitch, roll) = vertical_angles(direction(&v.point, f));
            yaw = yaw_after(direction(&hz.point, f), pitch, roll);
        }
        // Squaring up horizontals with no verticals to go by is for Full only: it can leave
        // the verticals worse off, which Auto will not risk.
        (Mode::Full, None, Some(hz)) if !hz.parallel => {
            (yaw, roll) = horizontal_angles(direction(&hz.point, f));
        }
        // Otherwise all there is to do is level the picture, if it shows how.
        _ => roll = level?,
    }

    if mode == Mode::Auto {
        // A partial correction of leaning verticals still reads as natural; a half-undone
        // oblique view or a half-levelled deliberate tilt does not, so those are left alone
        // (yaw) or stopped at the limit (roll).
        pitch = soft_limit(pitch, 12.0 * DEG, AUTO_MAX_TILT * DEG);
        if yaw.abs() > AUTO_MAX_TILT * DEG {
            yaw = 0.0;
        }
        roll = roll.clamp(-AUTO_MAX_ROLL * DEG, AUTO_MAX_ROLL * DEG);
    } else {
        pitch = pitch.clamp(-MAX_TILT * DEG, MAX_TILT * DEG);
        yaw = yaw.clamp(-MAX_TILT * DEG, MAX_TILT * DEG);
        roll = roll.clamp(-MAX_ROLL * DEG, MAX_ROLL * DEG);
    }
    Some(Rectify {
        pitch: (pitch / DEG) as f32,
        yaw: (yaw / DEG) as f32,
        roll: (roll / DEG) as f32,
        focal: f as f32,
    })
}

/// Guided Upright: 2 to 4 segments `[x0, y0, x1, y1]` in the coordinates above, each drawn along
/// something that should be vertical or horizontal (classify each by which it is nearer to).
/// Two verticals fix pitch and roll; two horizontals fix yaw and roll; with both pairs solve all
/// three, and when `focal` is None and both pairs are present, recover the focal length from the
/// two vanishing points (they must be orthogonal directions) when that gives a sane value.
/// One segment alone, or none, gives None; one vertical + one horizontal gives roll only.
///
/// A pair plus a single segment of the other kind solves all three as well: the pair fixes its
/// own direction and the single line fixes the remaining angle. With both pairs and a given
/// focal length the verticals are honoured exactly and the horizontals as nearly as a rotation
/// allows. More than four segments are accepted (each family's vanishing point is then a least
/// squares fit). Results are held to |pitch|, |yaw| ≤ 50° and |roll| ≤ 45°.
pub fn guided(segments: &[[f32; 4]], focal: Option<f32>) -> Option<Rectify> {
    let known = sane_focal(focal);
    let mut f = known.unwrap_or(DEFAULT_FOCAL as f64);
    let (mut vs, mut hs) = (Vec::new(), Vec::new());
    for s in segments {
        if let Some(line) = Line::new(s[0] as f64, s[1] as f64, s[2] as f64, s[3] as f64) {
            if line.t[1].abs() >= line.t[0].abs() { vs.push(line) } else { hs.push(line) }
        }
    }
    if vs.len() + hs.len() < 2 {
        return None;
    }
    let (mut pitch, mut yaw) = (0.0f64, 0.0f64);
    let roll: f64;
    // The plane through the lens and a drawn line, as its normal.
    let plane = |l: &Line, f: f64| [l.n[0], l.n[1], l.c / f];
    match (vs.len(), hs.len()) {
        (1, 1) => {
            let from_v = vertical_angles([vs[0].t[0], vs[0].t[1], 0.0]).1;
            let from_h = horizontal_angles([hs[0].t[0], hs[0].t[1], 0.0]).1;
            roll = 0.5 * (from_v + from_h);
        }
        (_, 0) => (pitch, roll) = vertical_angles(direction(&meet(&vs), f)),
        (0, _) => (yaw, roll) = horizontal_angles(direction(&meet(&hs), f)),
        (_, 1) => {
            // The horizontal's direction is where its plane meets the plane of all horizontals.
            let dv = direction(&meet(&vs), f);
            (pitch, roll) = vertical_angles(dv);
            if let Some(dh) = unit(cross(&plane(&hs[0], f), &dv)) {
                yaw = yaw_after(dh, pitch, roll);
            }
        }
        (1, _) => {
            let dh = direction(&meet(&hs), f);
            match unit(cross(&plane(&vs[0], f), &dh)) {
                Some(dv) => {
                    (pitch, roll) = vertical_angles(dv);
                    yaw = yaw_after(dh, pitch, roll);
                }
                None => (yaw, roll) = horizontal_angles(dh),
            }
        }
        _ => {
            let (v, hz) = (meet(&vs), meet(&hs));
            if known.is_none() {
                f = focal_from(&v, &hz, GUIDED_FOCAL_REACH).unwrap_or(f);
            }
            (pitch, roll) = vertical_angles(direction(&v, f));
            yaw = yaw_after(direction(&hz, f), pitch, roll);
        }
    }
    Some(Rectify {
        pitch: (pitch.clamp(-GUIDED_MAX_TILT * DEG, GUIDED_MAX_TILT * DEG) / DEG) as f32,
        yaw: (yaw.clamp(-GUIDED_MAX_TILT * DEG, GUIDED_MAX_TILT * DEG) / DEG) as f32,
        roll: (roll.clamp(-GUIDED_MAX_ROLL * DEG, GUIDED_MAX_ROLL * DEG) / DEG) as f32,
        focal: f as f32,
    })
}

// ---------------------------------------------------------------------------------------------
// Limits and tuning
// ---------------------------------------------------------------------------------------------

const DEG: f64 = std::f64::consts::PI / 180.0;

/// The largest pitch or yaw, and the largest roll, [`upright`] returns (degrees).
const MAX_TILT: f64 = 40.0;
const MAX_ROLL: f64 = 20.0;
/// The same for [`Mode::Auto`].
const AUTO_MAX_TILT: f64 = 20.0;
const AUTO_MAX_ROLL: f64 = 10.0;
/// The same for [`guided`], where the user asked for it.
const GUIDED_MAX_TILT: f64 = 50.0;
const GUIDED_MAX_ROLL: f64 = 45.0;

/// Focal lengths outside this range (about 11 mm to 108 mm equivalent) are not believed when
/// worked out from vanishing points.
const RECOVERED_FOCAL: (f64, f64) = (0.5, 5.0);
/// ... and only vanishing points nearer than this (half-diagonals) are used to work one out.
/// A farther one is too uncertain to multiply by, and by then the focal length hardly changes
/// the correction anyway. Hand-drawn guides get more rope: there the recovered value is the
/// one that makes all four lines come out exactly.
const FOCAL_REACH: f64 = 25.0;
const GUIDED_FOCAL_REACH: f64 = 40.0;

/// The longest side of the reduced picture the edges are found in, about; the longest side it
/// may be reduced to beyond that when edges trace badly; and the shortest side worth looking at.
const WORK_SIZE: f32 = 900.0;
const COARSEST_SIZE: usize = 400;
const SMALLEST_SIDE: usize = 24;
/// A picture reduced twice as far must yield this many times the length of straight edge to be
/// preferred.
const COARSER_GAIN: f64 = 1.15;
/// Gradient an edge must reach: at least the first, and above the picture's own grain, but
/// never asked to exceed the second.
const EDGE_FLOOR: f32 = 0.008;
const EDGE_CEILING: f32 = 0.05;
/// A straight piece of edge may wander this far (pixels) from its chord, and from its fitted
/// line on average.
const SPLIT_TOLERANCE: f32 = 1.0;
const FIT_TOLERANCE: f64 = 0.5;
/// Pixels dropped from each end of a piece before fitting, where corners bend the edge.
const TRIM: usize = 2;
/// The most lines kept per family, and how many of the longest propose vanishing points.
const MAX_LINES: usize = 4000;
const PROPOSERS: usize = 40;
/// How far (radians) a line may point away from a vanishing point and still count towards it,
/// while searching and in the final fit.
const SEARCH_BAND: f64 = 2.0 * DEG;
const FIT_BAND: f64 = 1.5 * DEG;

/// What a family of lines must amount to before it is believed.
struct Support {
    /// Total length of the agreeing lines, in half-diagonals.
    length: f64,
    /// ... and as a share of all the lines of that kind.
    share: f64,
    /// For a vanishing point (rather than just a common direction): how many lines,
    count: usize,
    /// and how far apart they must lie across their direction (standard deviation, half-diagonals).
    spread: f64,
}

const NORMAL: Support = Support { length: 0.5, share: 0.2, count: 4, spread: 0.05 };
const CAUTIOUS: Support = Support { length: 0.9, share: 0.3, count: 6, spread: 0.1 };

// ---------------------------------------------------------------------------------------------
// Small linear algebra, in f64
// ---------------------------------------------------------------------------------------------

type M3 = [[f64; 3]; 3];
type V3 = [f64; 3];

fn mul3(a: &M3, b: &M3) -> M3 {
    let mut out = [[0.0f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn narrow(m: &M3) -> Mat3 {
    m.map(|row| row.map(|v| v as f32))
}

fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: V3) -> Option<V3> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (n.is_finite() && n > 1e-12).then(|| [v[0] / n, v[1] / n, v[2] / n])
}

fn rot_x(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}

fn rot_y(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

fn rot_z(a: f64) -> M3 {
    let (s, c) = a.sin_cos();
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}

/// `Ry(yaw) · Rx(pitch) · Rz(roll)`, angles in radians.
fn rotation(pitch: f64, yaw: f64, roll: f64) -> M3 {
    mul3(&rot_y(yaw), &mul3(&rot_x(pitch), &rot_z(roll)))
}

fn mul_vec(m: &M3, v: &V3) -> V3 {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// The eigenvector of a symmetric matrix with the smallest eigenvalue (cyclic Jacobi).
fn smallest_eigenvector(mut a: M3) -> V3 {
    let mut v: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..16 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off <= 1e-300 || off <= 1e-17 * (a[0][0].abs() + a[1][1].abs() + a[2][2].abs()) {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q] == 0.0 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for row in a.iter_mut().chain(v.iter_mut()) {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            }
            let (ap, aq) = (a[p], a[q]);
            for k in 0..3 {
                a[p][k] = c * ap[k] - s * aq[k];
                a[q][k] = s * ap[k] + c * aq[k];
            }
        }
    }
    let i = (0..3).min_by(|&i, &j| a[i][i].total_cmp(&a[j][j])).unwrap_or(0);
    [v[0][i], v[1][i], v[2][i]]
}

// ---------------------------------------------------------------------------------------------
// From vanishing points to angles
// ---------------------------------------------------------------------------------------------

fn sane_focal(focal: Option<f32>) -> Option<f64> {
    focal.filter(|f| f.is_finite() && *f > 0.0).map(|f| (f as f64).clamp(0.1, 50.0))
}

/// The direction in space of the lines meeting at a vanishing point (homogeneous `(x, y, w)`).
fn direction(point: &V3, f: f64) -> V3 {
    unit([point[0], point[1], f * point[2]]).unwrap_or([0.0, 0.0, 1.0])
}

/// The pitch and roll that stand a direction upright: `R·d = (0, ±1, 0)` for any yaw.
fn vertical_angles(d: V3) -> (f64, f64) {
    let d = if d[1] < 0.0 { [-d[0], -d[1], -d[2]] } else { d };
    ((-d[2]).clamp(-1.0, 1.0).asin(), d[0].atan2(d[1]))
}

/// The yaw and roll that lay a direction flat with no pitch: `Ry·Rz·d = (±1, 0, 0)`.
fn horizontal_angles(d: V3) -> (f64, f64) {
    let d = if d[0] < 0.0 { [-d[0], -d[1], -d[2]] } else { d };
    (d[2].clamp(-1.0, 1.0).asin(), (-d[1]).atan2(d[0]))
}

/// The yaw that, after the given pitch and roll, sends a direction's vanishing point to
/// infinity sideways. Exactly horizontal when the direction is square to the vertical one.
fn yaw_after(d: V3, pitch: f64, roll: f64) -> f64 {
    let u = mul_vec(&mul3(&rot_x(pitch), &rot_z(roll)), &d);
    let u = if u[0] < 0.0 { [-u[0], -u[1], -u[2]] } else { u };
    u[2].atan2(u[0])
}

/// The focal length that makes two vanishing points stand for directions at right angles,
/// when both are nearer than `reach` (far ones leave it undetermined) and the answer is sane.
fn focal_from(a: &V3, b: &V3, reach: f64) -> Option<f64> {
    let far = |p: &V3| p[0].hypot(p[1]) >= reach * p[2].abs();
    if far(a) || far(b) {
        return None;
    }
    let f2 = -(a[0] * b[0] + a[1] * b[1]) / (a[2] * b[2]);
    let f = f2.sqrt();
    (f2 > 0.0 && f >= RECOVERED_FOCAL.0 && f <= RECOVERED_FOCAL.1).then_some(f)
}

/// The roll that levels the picture: the camera's own roll when the verticals show it, else
/// the slope of the horizontals. Parallel horizontals outweighing the verticals (a horizon)
/// are preferred, since they give the slope directly.
fn level_roll(verticals: Option<&Fit>, horizontals: Option<&Fit>, f: f64) -> Option<f64> {
    let from_v = |v: &Fit| vertical_angles(direction(&v.point, f)).1;
    let from_h = |h: &Fit| horizontal_angles(direction(&h.point, f)).1;
    match (verticals, horizontals) {
        (Some(v), Some(h)) => Some(if h.parallel && h.length > v.length { from_h(h) } else { from_v(v) }),
        (Some(v), None) => Some(from_v(v)),
        (None, Some(h)) => Some(from_h(h)),
        (None, None) => None,
    }
}

/// Unchanged up to `knee`, then easing towards `limit` without ever passing it.
fn soft_limit(a: f64, knee: f64, limit: f64) -> f64 {
    let (m, span) = (a.abs(), limit - knee);
    if m <= knee { a } else { a.signum() * (knee + span * (1.0 - (-(m - knee) / span).exp())) }
}

// ---------------------------------------------------------------------------------------------
// Lines and vanishing points
// ---------------------------------------------------------------------------------------------

/// A straight segment: the line `n·p + c = 0` it lies on, its midpoint, direction and length.
#[derive(Clone, Copy)]
struct Line {
    n: [f64; 2],
    c: f64,
    m: [f64; 2],
    t: [f64; 2],
    len: f64,
}

impl Line {
    fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Option<Line> {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len = dx.hypot(dy);
        if !len.is_finite() || len < 1e-9 {
            return None;
        }
        let t = [dx / len, dy / len];
        let n = [-t[1], t[0]];
        let m = [0.5 * (x0 + x1), 0.5 * (y0 + y1)];
        Some(Line { n, c: -(n[0] * m[0] + n[1] * m[1]), m, t, len })
    }

    /// sin² of the angle between this segment and the line from its midpoint to a point
    /// (homogeneous), and the squared length that normalises it.
    fn miss(&self, point: &V3) -> (f64, f64) {
        let (ex, ey) = (point[0] - point[2] * self.m[0], point[1] - point[2] * self.m[1]);
        let den = ex * ex + ey * ey;
        if den < 1e-24 {
            return (1.0, 1.0);
        }
        let num = self.n[0] * ex + self.n[1] * ey;
        (num * num / den, den)
    }
}

/// A weight falling smoothly from 1 at no error to 0 at the edge of the band.
fn agreement(sin2: f64, band: f64) -> f64 {
    let r = sin2 / (band.sin() * band.sin());
    if r >= 1.0 { 0.0 } else { (1.0 - r) * (1.0 - r) }
}

/// The point (homogeneous) a set of lines meets at, by least squares on their directions.
/// Coincident lines meet "at infinity" along themselves.
fn meet(lines: &[Line]) -> V3 {
    let mut by_len: Vec<&Line> = lines.iter().collect();
    by_len.sort_by(|a, b| b.len.total_cmp(&a.len));
    let (a, b) = (by_len[0], by_len[1]);
    let crossing = cross(&[a.n[0], a.n[1], a.c], &[b.n[0], b.n[1], b.c]);
    let mut point = match unit(crossing) {
        Some(p) if crossing.iter().any(|v| v.abs() > 1e-7) => p,
        _ => [a.t[0], a.t[1], 0.0],
    };
    if lines.len() > 2 {
        for _ in 0..6 {
            let mut acc = [[0.0f64; 3]; 3];
            for l in lines {
                let (_, den) = l.miss(&point);
                accumulate(&mut acc, l, l.len * l.len / den);
            }
            point = smallest_eigenvector(acc);
        }
    }
    point
}

fn accumulate(acc: &mut M3, l: &Line, weight: f64) {
    let h = [l.n[0], l.n[1], l.c];
    for i in 0..3 {
        for j in 0..3 {
            acc[i][j] += weight * h[i] * h[j];
        }
    }
}

/// A family of lines that agree: where they meet, and how much of the picture says so.
struct Fit {
    point: V3,
    length: f64,
    /// The lines only share a direction (the point is at infinity by construction).
    parallel: bool,
}

/// Whether a meeting point could be the vanishing point of the family: its lines must run
/// roughly along their axis through the image centre, and not come steeply out of the picture.
fn plausible(point: &V3, vertical: bool, f: f64, lean: f64) -> bool {
    let d = direction(point, f);
    let (along, across) = if vertical { (d[1].abs(), d[0].abs()) } else { (d[0].abs(), d[1].abs()) };
    d[2].abs() <= (55.0 * DEG).sin() && across <= along * lean.tan()
}

/// The lean (radians) allowed to each family's vanishing direction in the image plane. The
/// verticals' is the camera roll itself; the horizontals' also grows with pitch times yaw.
fn lean_limit(vertical: bool) -> f64 {
    if vertical { 30.0 * DEG } else { 50.0 * DEG }
}

/// The lines that get to propose where a family meets: the longest, and a sample of the rest
/// in case the longest all belong to something else. `lines` must be sorted longest first.
fn proposers(lines: &[Line]) -> Vec<&Line> {
    let head = lines.len().min(PROPOSERS - PROPOSERS / 4);
    let (longest, rest) = lines.split_at(head);
    let extra = (PROPOSERS / 4).min(rest.len());
    longest.iter().chain((0..extra).map(|i| &rest[i * rest.len() / extra])).collect()
}

/// Find the vanishing point most of a family's lines head for, falling back to a shared
/// direction when they are too few or too close together to locate a point. `lines` must be
/// sorted longest first.
fn fit_family(lines: &[Line], vertical: bool, f: f64, need: &Support) -> Option<Fit> {
    let total: f64 = lines.iter().map(|l| l.len).sum();
    if lines.is_empty() || total < need.length {
        return None;
    }
    fit_point(lines, vertical, f, total, need).or_else(|| fit_direction(lines, vertical, total, need))
}

fn fit_point(lines: &[Line], vertical: bool, f: f64, total: f64, need: &Support) -> Option<Fit> {
    let lean = lean_limit(vertical);
    let proposers = proposers(lines);
    let mut best: Option<(f64, V3)> = None;
    let mut consider = |point: V3| {
        if !plausible(&point, vertical, f, lean) {
            return;
        }
        let score: f64 = lines.iter().map(|l| l.len * agreement(l.miss(&point).0, SEARCH_BAND)).sum();
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, point));
        }
    };
    for (i, a) in proposers.iter().enumerate() {
        consider([a.t[0], a.t[1], 0.0]);
        for b in &proposers[i + 1..] {
            if let Some(p) = unit(cross(&[a.n[0], a.n[1], a.c], &[b.n[0], b.n[1], b.c])) {
                consider(p);
            }
        }
    }
    let mut point = best?.1;

    // Refine on every agreeing line, re-weighting so each contributes its angular error.
    for round in 0..8 {
        let band = if round < 3 { 2.5 * DEG } else { FIT_BAND };
        let mut acc = [[0.0f64; 3]; 3];
        let mut used = 0;
        for l in lines {
            let (sin2, den) = l.miss(&point);
            let k = agreement(sin2, band);
            if k > 0.0 {
                accumulate(&mut acc, l, l.len * l.len * k / den);
                used += 1;
            }
        }
        if used < 2 {
            return None;
        }
        point = smallest_eigenvector(acc);
    }
    if !plausible(&point, vertical, f, lean) {
        return None;
    }

    // How much agrees, and whether it is spread widely enough to place the point.
    let band2 = FIT_BAND.sin() * FIT_BAND.sin();
    let (mut length, mut count) = (0.0f64, 0usize);
    let (mut sum_t, mut inliers) = ([0.0f64; 2], Vec::new());
    for l in lines {
        if l.miss(&point).0 < band2 {
            length += l.len;
            count += 1;
            let sign = if (if vertical { l.t[1] } else { l.t[0] }) < 0.0 { -1.0 } else { 1.0 };
            sum_t = [sum_t[0] + sign * l.len * l.t[0], sum_t[1] + sign * l.len * l.t[1]];
            inliers.push(l);
        }
    }
    if length < need.length || length < need.share * total || count < need.count {
        return None;
    }
    let norm = sum_t[0].hypot(sum_t[1]);
    let across = [-sum_t[1] / norm, sum_t[0] / norm];
    let offset = |l: &Line| across[0] * l.m[0] + across[1] * l.m[1];
    let mean = inliers.iter().map(|l| l.len * offset(l)).sum::<f64>() / length;
    let var = inliers.iter().map(|l| l.len * (offset(l) - mean).powi(2)).sum::<f64>() / length;
    (var.sqrt() >= need.spread).then_some(Fit { point, length, parallel: false })
}

fn fit_direction(lines: &[Line], vertical: bool, total: f64, need: &Support) -> Option<Fit> {
    let lean = 30.0 * DEG;
    let ok = |t: &[f64; 2]| {
        let (along, across) = if vertical { (t[1].abs(), t[0].abs()) } else { (t[0].abs(), t[1].abs()) };
        across <= along * lean.tan()
    };
    // sin² of the angle between a line and a direction.
    let miss = |l: &Line, t: &[f64; 2]| (l.t[0] * t[1] - l.t[1] * t[0]).powi(2);
    let mut best: Option<(f64, [f64; 2])> = None;
    for a in proposers(lines) {
        if !ok(&a.t) {
            continue;
        }
        let score: f64 = lines.iter().map(|l| l.len * agreement(miss(l, &a.t), SEARCH_BAND)).sum();
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, a.t));
        }
    }
    let mut t = best?.1;
    for _ in 0..4 {
        let mut sum = [0.0f64; 2];
        for l in lines {
            let k = agreement(miss(l, &t), FIT_BAND);
            if k > 0.0 {
                let w = l.len * l.len * k * (l.t[0] * t[0] + l.t[1] * t[1]).signum();
                sum = [sum[0] + w * l.t[0], sum[1] + w * l.t[1]];
            }
        }
        let norm = sum[0].hypot(sum[1]);
        if norm < 1e-12 {
            return None;
        }
        t = [sum[0] / norm, sum[1] / norm];
    }
    if !ok(&t) {
        return None;
    }
    let band2 = FIT_BAND.sin() * FIT_BAND.sin();
    let length: f64 = lines.iter().filter(|l| miss(l, &t) < band2).map(|l| l.len).sum();
    (length >= need.length && length >= need.share * total)
        .then_some(Fit { point: [t[0], t[1], 0.0], length, parallel: true })
}

// ---------------------------------------------------------------------------------------------
// Finding straight edges in the picture
// ---------------------------------------------------------------------------------------------

/// The picture reduced `k` times and lightly blurred, as gradients.
struct Gradients {
    ww: usize,
    wh: usize,
    gx: Vec<f32>,
    gy: Vec<f32>,
    mag: Vec<f32>,
    /// The median gradient size: that of the picture's flat areas, since edges cover little
    /// of a picture, and so a measure of its grain.
    median: f32,
}

fn gradients(luma: &[f32], w: usize, h: usize, k: usize) -> Gradients {
    let (ww, wh) = (w / k, h / k);
    let mut small = vec![0.0f32; ww * wh];
    let inv = 1.0 / (k * k) as f32;
    for (oy, row) in small.chunks_exact_mut(ww).enumerate() {
        for sy in oy * k..(oy + 1) * k {
            let src = &luma[sy * w..sy * w + ww * k];
            for (o, chunk) in row.iter_mut().zip(src.chunks_exact(k)) {
                *o += chunk.iter().sum::<f32>();
            }
        }
        for o in row.iter_mut() {
            *o = if o.is_finite() { *o * inv } else { 0.0 };
        }
    }

    // A light blur (1 2 1 each way), so the gradient peak across an edge is smooth enough to
    // place to a fraction of a pixel.
    let mut tmp = vec![0.0f32; ww * wh];
    for (out, row) in tmp.chunks_exact_mut(ww).zip(small.chunks_exact(ww)) {
        out[0] = 0.75 * row[0] + 0.25 * row[1];
        out[ww - 1] = 0.75 * row[ww - 1] + 0.25 * row[ww - 2];
        for x in 1..ww - 1 {
            out[x] = 0.25 * row[x - 1] + 0.5 * row[x] + 0.25 * row[x + 1];
        }
    }
    for y in 0..wh {
        let (above, below) = (y.saturating_sub(1), (y + 1).min(wh - 1));
        let (a, b, c) = (&tmp[above * ww..][..ww], &tmp[y * ww..][..ww], &tmp[below * ww..][..ww]);
        for (x, o) in small[y * ww..][..ww].iter_mut().enumerate() {
            *o = 0.25 * a[x] + 0.5 * b[x] + 0.25 * c[x];
        }
    }

    // Sobel gradients and their size.
    let (mut gx, mut gy, mut mag) = (vec![0.0f32; ww * wh], vec![0.0f32; ww * wh], vec![0.0f32; ww * wh]);
    for y in 1..wh - 1 {
        let (a, b, c) = (&small[(y - 1) * ww..][..ww], &small[y * ww..][..ww], &small[(y + 1) * ww..][..ww]);
        let row = y * ww;
        for x in 1..ww - 1 {
            let dx = 0.125 * ((a[x + 1] - a[x - 1]) + 2.0 * (b[x + 1] - b[x - 1]) + (c[x + 1] - c[x - 1]));
            let dy = 0.125 * ((c[x - 1] - a[x - 1]) + 2.0 * (c[x] - a[x]) + (c[x + 1] - a[x + 1]));
            gx[row + x] = dx;
            gy[row + x] = dy;
            mag[row + x] = (dx * dx + dy * dy).sqrt();
        }
    }

    const BINS: usize = 2048;
    const BIN_SCALE: f32 = 8192.0;
    let mut hist = [0u32; BINS];
    for y in 1..wh - 1 {
        for &m in &mag[y * ww + 1..(y + 1) * ww - 1] {
            hist[((m * BIN_SCALE) as usize).min(BINS - 1)] += 1;
        }
    }
    let half = ((ww - 2) * (wh - 2) / 2) as u32;
    let mut seen = 0u32;
    let median_bin = hist.iter().position(|&n| {
        seen += n;
        seen > half
    });
    let median = (median_bin.unwrap_or(0) as f32 + 0.5) / BIN_SCALE;
    Gradients { ww, wh, gx, gy, mag, median }
}

/// The straight edges of the picture, near-vertical ones and near-horizontal ones, each sorted
/// longest first, in the module's coordinates. None when the picture is too small to say.
fn find_lines(luma: &[f32], w: usize, h: usize) -> Option<(Vec<Line>, Vec<Line>)> {
    // Reduce by a whole factor (averaging), which keeps the geometry exact.
    let mut k = ((w.max(h) as f32 / WORK_SIZE).round() as usize).max(1);
    if w.min(h) / k < SMALLEST_SIDE {
        return None;
    }
    let total = |lines: &(Vec<Line>, Vec<Line>)| lines.0.iter().chain(&lines.1).map(|l| l.len).sum::<f64>();
    let mut best = lines_at(luma, w, h, k);
    // Faint, soft or grainy edges trace badly at full size: the chains break up, and what is
    // left leans towards the pixel grid. Halving the picture again quietens the grain and
    // sharpens the edges, so take the coarser reading whenever it finds clearly more.
    while w.max(h) / (2 * k) >= COARSEST_SIZE && w.min(h) / (2 * k) >= SMALLEST_SIDE {
        let coarser = lines_at(luma, w, h, 2 * k);
        if total(&coarser) <= COARSER_GAIN * total(&best) {
            break;
        }
        (best, k) = (coarser, 2 * k);
    }
    Some(best)
}

/// The straight edges found in the picture reduced `k` times.
fn lines_at(luma: &[f32], w: usize, h: usize, k: usize) -> (Vec<Line>, Vec<Line>) {
    let Gradients { ww, wh, gx, gy, mag, median } = gradients(luma, w, h, k);
    // The threshold rides above the picture's grain.
    let threshold = (2.5 * median).clamp(EDGE_FLOOR, EDGE_CEILING);

    // Keep the pixels where the gradient peaks across the edge, with the peak's offset. An edge
    // nearer vertical is searched along its row (kind ±1), one nearer horizontal along its
    // column (kind ±2); the sign is which side is brighter, so opposite edges never join.
    let mut kind = vec![0i8; ww * wh];
    let mut offset = vec![0.0f32; ww * wh];
    for y in 2..wh - 2 {
        for x in 2..ww - 2 {
            let i = y * ww + x;
            let m = mag[i];
            if m < threshold {
                continue;
            }
            let upright_edge = gx[i].abs() >= gy[i].abs();
            let (before, after) = if upright_edge { (mag[i - 1], mag[i + 1]) } else { (mag[i - ww], mag[i + ww]) };
            if m < before || m <= after {
                continue;
            }
            let curve = before - 2.0 * m + after;
            offset[i] = if curve < -1e-9 { (0.5 * (before - after) / curve).clamp(-0.5, 0.5) } else { 0.0 };
            let g = if upright_edge { gx[i] } else { gy[i] };
            kind[i] = if upright_edge { 1 } else { 2 } * if g > 0.0 { 1 } else { -1 };
        }
    }

    let min_points = ((0.025 * ww.max(wh) as f32) as usize).max(12);
    let diagonal = (w as f64).hypot(h as f64);
    let to_line = |s: &[f64; 4]| {
        let x = |px: f64| ((2.0 * px + 1.0) * k as f64 - w as f64) / diagonal;
        let y = |py: f64| ((2.0 * py + 1.0) * k as f64 - h as f64) / diagonal;
        Line::new(x(s[0]), y(s[1]), x(s[2]), y(s[3]))
    };
    let family = |vertical: bool| {
        let mut segments = Vec::new();
        trace(&kind, &mag, &offset, ww, wh, vertical, min_points, &mut segments);
        let mut lines: Vec<Line> = segments.iter().filter_map(to_line).collect();
        lines.sort_by(|a, b| b.len.total_cmp(&a.len));
        lines.truncate(MAX_LINES);
        lines
    };
    (family(true), family(false))
}

/// Chain edge pixels of one kind from each scan line to the next (rows for near-vertical edges,
/// columns for near-horizontal ones), following the strongest neighbour, and cut the chains
/// into straight segments, pushed as `[x0, y0, x1, y1]` in pixels of the reduced picture.
#[allow(clippy::too_many_arguments)]
fn trace(
    kind: &[i8],
    mag: &[f32],
    offset: &[f32],
    ww: usize,
    wh: usize,
    vertical: bool,
    min_points: usize,
    out: &mut Vec<[f64; 4]>,
) {
    // `a` counts scan lines along the chain, `b` pixels across it.
    let (a_end, b_end) = if vertical { (wh - 2, ww - 2) } else { (ww - 2, wh - 2) };
    let at = |a: usize, b: usize| if vertical { a * ww + b } else { b * ww + a };
    let wanted = if vertical { 1 } else { 2 };
    let mut used = vec![false; kind.len()];
    let mut chain: Vec<(f32, f32)> = Vec::new();
    let mut pieces: Vec<[f64; 4]> = Vec::new();
    for a0 in 2..a_end {
        for b0 in 2..b_end {
            let start = at(a0, b0);
            if kind[start].abs() != wanted || used[start] {
                continue;
            }
            let polarity = kind[start];
            chain.clear();
            let (mut a, mut b) = (a0, b0);
            loop {
                let i = at(a, b);
                used[i] = true;
                let here = b as f32 + offset[i];
                chain.push((a as f32, here));
                if a + 1 >= a_end {
                    break;
                }
                let mut next: Option<(f32, usize)> = None;
                for c in (b - 1).max(2)..=(b + 1).min(b_end - 1) {
                    let j = at(a + 1, c);
                    let near = (c as f32 + offset[j] - here).abs() <= 1.5;
                    if kind[j] == polarity && !used[j] && near && next.is_none_or(|(m, _)| mag[j] > m) {
                        next = Some((mag[j], c));
                    }
                }
                match next {
                    Some((_, c)) => (a, b) = (a + 1, c),
                    None => break,
                }
            }
            if chain.len() < min_points {
                continue;
            }
            pieces.clear();
            straight_pieces(&chain, min_points, &mut pieces);
            for p in &pieces {
                out.push(if vertical { [p[1], p[0], p[3], p[2]] } else { *p });
            }
        }
    }
}

/// Cut a chain of points where it bends and fit a line to each straight piece long enough to
/// trust, pushed as its two end points.
fn straight_pieces(chain: &[(f32, f32)], min_points: usize, out: &mut Vec<[f64; 4]>) {
    let mut todo = vec![(0usize, chain.len() - 1)];
    while let Some((first, last)) = todo.pop() {
        if last + 1 - first < min_points {
            continue;
        }
        // Split at the point farthest from the chord, if it strays.
        let ((a0, b0), (a1, b1)) = (chain[first], chain[last]);
        let (da, db) = (a1 - a0, b1 - b0);
        let norm = (da * da + db * db).sqrt();
        let (mut worst, mut worst_at) = (0.0f32, first);
        for (i, &(a, b)) in chain.iter().enumerate().take(last).skip(first + 1) {
            let d = ((a - a0) * db - (b - b0) * da).abs();
            if d > worst {
                (worst, worst_at) = (d, i);
            }
        }
        if worst > SPLIT_TOLERANCE * norm {
            todo.push((first, worst_at));
            todo.push((worst_at, last));
            continue;
        }
        // Total least squares on the piece, less its ends.
        let piece = &chain[first + TRIM..=last - TRIM];
        let n = piece.len() as f64;
        let (mut ma, mut mb) = (0.0f64, 0.0f64);
        for &(a, b) in piece {
            ma += a as f64;
            mb += b as f64;
        }
        (ma, mb) = (ma / n, mb / n);
        let (mut saa, mut sab, mut sbb) = (0.0f64, 0.0f64, 0.0f64);
        for &(a, b) in piece {
            let (ea, eb) = (a as f64 - ma, b as f64 - mb);
            saa += ea * ea;
            sab += ea * eb;
            sbb += eb * eb;
        }
        let residual = 0.5 * (saa + sbb) - (0.25 * (saa - sbb).powi(2) + sab * sab).sqrt();
        if (residual.max(0.0) / n).sqrt() > FIT_TOLERANCE {
            continue;
        }
        let angle = 0.5 * (2.0 * sab).atan2(saa - sbb);
        let (ta, tb) = (angle.cos(), angle.sin());
        let along = |p: (f32, f32)| (p.0 as f64 - ma) * ta + (p.1 as f64 - mb) * tb;
        let (s0, s1) = (along(piece[0]), along(piece[piece.len() - 1]));
        out.push([ma + s0 * ta, mb + s0 * tb, ma + s1 * ta, mb + s1 * tb]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    // ---- helpers -------------------------------------------------------------------------

    fn assert_close(a: &Mat3, b: &Mat3, tolerance: f32) {
        for i in 0..3 {
            for j in 0..3 {
                assert!((a[i][j] - b[i][j]).abs() <= tolerance, "{a:?} vs {b:?}");
            }
        }
    }

    fn rectify(pitch: f32, yaw: f32, roll: f32, focal: f32) -> Rectify {
        Rectify { pitch, yaw, roll, focal }
    }

    /// The module's coordinates of a pixel centre.
    fn coords(w: usize, h: usize, px: f32, py: f32) -> (f32, f32) {
        let d = ((w * w + h * h) as f32).sqrt();
        ((2.0 * px + 1.0 - w as f32) / d, (2.0 * py + 1.0 - h as f32) / d)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 40) as f32) / (1u64 << 24) as f32
        }
    }

    /// Half the width of an edge in the scenes, in scene units (about 2.5 px at 1200 px wide).
    const SOFT: f32 = 0.0035;

    fn smooth(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// 1 inside `lo..hi`, 0 outside, with soft edges.
    fn band(v: f32, lo: f32, hi: f32) -> f32 {
        smooth((v - lo) / (2.0 * SOFT) + 0.5) * smooth((hi - v) / (2.0 * SOFT) + 0.5)
    }

    /// An upright building seen square-on: a wall of windows against a graded sky, on a
    /// darker ground.
    fn building(x: f32, y: f32) -> f32 {
        let ground = band(y, 0.62, 100.0);
        let backdrop = (0.80 + 0.12 * y) * (1.0 - ground) + 0.30 * ground;
        let wall = band(x, -0.80, 0.80) * band(y, -0.56, 0.62);
        let (col, row) = (((x + 0.80) / 0.16).floor(), ((y + 0.56) / 0.14).floor());
        let (u, v) = (x + 0.80 - col * 0.16, y + 0.56 - row * 0.14);
        let window = band(u, 0.035, 0.125) * band(v, 0.030, 0.110);
        let glass = 0.20 + 0.06 * ((col + 2.0 * row).rem_euclid(3.0));
        let cornice = band(y, -0.555, -0.540) * 0.12;
        let face = (0.64 - cornice) * (1.0 - window) + glass * window;
        backdrop * (1.0 - wall) + face * wall
    }

    /// Sea under sky, with the horizon a little below the middle.
    fn seascape(x: f32, y: f32) -> f32 {
        let sea = smooth((y - 0.08) / (2.0 * SOFT) + 0.5);
        (0.82 + 0.15 * y) * (1.0 - sea) + (0.36 + 0.10 * y + 0.004 * (9.0 * x).sin()) * sea
    }

    /// The scene as a camera off by `view` saw it: each pixel of the photo looks up the scene
    /// point that `view.matrix()` (photo as shot -> corrected) sends it to, so `view` is the
    /// correction that restores the scene.
    fn render(w: usize, h: usize, scene: impl Fn(f32, f32) -> f32, view: &Rectify, noise: f32, seed: u64) -> Vec<f32> {
        let m = view.matrix();
        let mut rng = Rng(seed);
        let mut luma = Vec::with_capacity(w * h);
        for py in 0..h {
            for px in 0..w {
                let (x, y) = coords(w, h, px as f32, py as f32);
                let (sx, sy) = apply(&m, x, y);
                luma.push((scene(sx, sy) + noise * (2.0 * rng.next() - 1.0)).clamp(0.0, 1.0));
            }
        }
        luma
    }

    /// The worst slope (degrees), over a grid covering the frame, that `fix` leaves on lines
    /// which are vertical (or horizontal) in the scene `view` was rendered from.
    fn worst_slope(view: &Rectify, fix: &Rectify, w: usize, h: usize, vertical: bool) -> f32 {
        let (to_scene, from_scene, m) = (view.matrix(), view.inverse(), fix.matrix());
        let (ex, ey) = coords(w, h, w as f32 - 1.0, h as f32 - 1.0);
        let mut worst = 0.0f32;
        for iy in 0..7 {
            for ix in 0..9 {
                let (qx, qy) = (0.95 * ex * (ix as f32 / 4.0 - 1.0), 0.95 * ey * (iy as f32 / 3.0 - 1.0));
                let (sx, sy) = apply(&to_scene, qx, qy);
                // A second point of the same scene line, a little way along it.
                let step = if (if vertical { sy } else { sx }) > 0.0 { -0.25 } else { 0.25 };
                let (tx, ty) = if vertical { (sx, sy + step) } else { (sx + step, sy) };
                let (rx, ry) = apply(&from_scene, tx, ty);
                let (a, b) = (apply(&m, qx, qy), apply(&m, rx, ry));
                let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
                let slope = if vertical { dx.atan2(dy) } else { dy.atan2(dx) };
                worst = worst.max(slope.to_degrees());
            }
        }
        worst
    }

    /// The slope (degrees) of a segment away from vertical or horizontal after `fix`.
    fn slope_after(fix: &Rectify, s: &[f32; 4], vertical: bool) -> f32 {
        let m = fix.matrix();
        let (a, b) = (apply(&m, s[0], s[1]), apply(&m, s[2], s[3]));
        let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
        (if vertical { dx.atan2(dy) } else { dy.atan2(dx) }).to_degrees()
    }

    /// A scene line as the camera off by `view` drew it.
    fn seen(view: &Rectify, x0: f32, y0: f32, x1: f32, y1: f32) -> [f32; 4] {
        let m = view.inverse();
        let (a, b) = (apply(&m, x0, y0), apply(&m, x1, y1));
        [a.0, a.1, b.0, b.1]
    }

    const W: usize = 1200;
    const H: usize = 800;
    /// The focal length the test scenes are shot at (about 24 mm), unlike the default.
    const SHOT: f32 = 1.1;

    fn views() -> Vec<Rectify> {
        vec![
            rectify(8.0, 0.0, 0.0, SHOT),
            rectify(15.0, 0.0, 0.0, SHOT),
            rectify(15.0, 10.0, 3.0, SHOT),
            rectify(8.0, -10.0, -3.0, SHOT),
            rectify(-10.0, 12.0, 2.0, SHOT),
        ]
    }

    // ---- 1. algebra ----------------------------------------------------------------------

    #[test]
    fn none_is_the_identity() {
        assert!(Rectify::NONE.is_none());
        assert_eq!(Rectify::NONE.matrix(), IDENTITY);
        assert_eq!(Rectify::NONE.inverse(), IDENTITY);
        assert!(!rectify(0.0, 0.0, 0.1, 1.0).is_none());
        assert_eq!(Rectify::NONE.focal, DEFAULT_FOCAL);
    }

    #[test]
    fn matrix_and_inverse_cancel() {
        for r in [
            rectify(12.0, 0.0, 0.0, 1.3),
            rectify(0.0, -17.0, 0.0, 0.8),
            rectify(0.0, 0.0, 9.0, 1.3),
            rectify(25.0, 14.0, -6.0, 1.1),
            rectify(-38.0, 33.0, 15.0, 2.4),
        ] {
            let (m, inv) = (r.matrix(), r.inverse());
            assert_close(&multiply(&m, &inv), &IDENTITY, 2e-5);
            assert_close(&multiply(&inv, &m), &IDENTITY, 2e-5);
            let general = invert(&m).expect("a correction is invertible");
            assert_close(&multiply(&m, &general), &IDENTITY, 2e-5);
            for (x, y) in [(0.3, -0.2), (-0.7, 0.5), (0.0, 0.0)] {
                let (u, v) = apply(&m, x, y);
                let (bx, by) = apply(&inv, u, v);
                assert!((bx - x).abs() < 1e-5 && (by - y).abs() < 1e-5, "{r:?}");
            }
        }
        assert!(invert(&[[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 1.0, 1.0]]).is_none());
        assert_close(&multiply(&IDENTITY, &IDENTITY), &IDENTITY, 0.0);
    }

    #[test]
    fn centre_stays_put_at_unit_scale() {
        for r in [
            rectify(12.0, 0.0, 0.0, 1.3),
            rectify(0.0, -17.0, 0.0, 0.8),
            rectify(25.0, 14.0, -6.0, 1.1),
            rectify(-38.0, 33.0, 15.0, 2.4),
        ] {
            for m in [r.matrix(), r.inverse()] {
                let (cx, cy) = apply(&m, 0.0, 0.0);
                assert!(cx.abs() < 1e-6 && cy.abs() < 1e-6, "{r:?} moves the centre to {cx}, {cy}");
                // The Jacobian at the centre, by central differences.
                let e = 1e-3;
                let (px, mx) = (apply(&m, e, 0.0), apply(&m, -e, 0.0));
                let (py, my) = (apply(&m, 0.0, e), apply(&m, 0.0, -e));
                let j = [
                    [(px.0 - mx.0) / (2.0 * e), (py.0 - my.0) / (2.0 * e)],
                    [(px.1 - mx.1) / (2.0 * e), (py.1 - my.1) / (2.0 * e)],
                ];
                let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
                assert!((det - 1.0).abs() < 2e-3, "{r:?}: scale at the centre {det}");
            }
            // Exactly, from the matrix: with the centre fixed and m[2][2] = 1 the Jacobian is
            // the upper-left 2×2.
            let m = r.matrix();
            assert_eq!((m[0][2], m[1][2], m[2][2]), (0.0, 0.0, 1.0));
            assert!((m[0][0] * m[1][1] - m[0][1] * m[1][0] - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn roll_alone_is_a_rotation() {
        let (s, c) = 30.0f32.to_radians().sin_cos();
        // Clockwise on screen (y down): the +x axis swings towards +y.
        let turn = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
        for focal in [0.7, 1.3, 3.0] {
            assert_close(&rectify(0.0, 0.0, 30.0, focal).matrix(), &turn, 1e-6);
        }
        let (x, y) = apply(&rectify(0.0, 0.0, 30.0, 1.3).matrix(), 1.0, 0.0);
        assert!(x > 0.0 && y > 0.0);
    }

    #[test]
    fn signs_are_as_documented() {
        // Positive pitch enlarges the top of the picture (it spreads verticals that lean
        // together towards the top), positive yaw enlarges the right.
        let m = rectify(15.0, 0.0, 0.0, 1.3).matrix();
        let width = |y: f32| apply(&m, 0.1, y).0 - apply(&m, -0.1, y).0;
        assert!(width(-0.4) > width(0.0) && width(0.0) > width(0.4));
        let m = rectify(0.0, 15.0, 0.0, 1.3).matrix();
        let height = |x: f32| apply(&m, x, 0.1).1 - apply(&m, x, -0.1).1;
        assert!(height(0.4) > height(0.0) && height(0.0) > height(-0.4));
        // A camera tilted up by 20° sees the world's verticals meet above the frame at
        // (0, -f / tan 20°); pitch 20 stands the lines to that point upright.
        let f = 1.3f32;
        let above = -f / 20.0f32.to_radians().tan();
        let fix = rectify(20.0, 0.0, 0.0, f);
        for x in [-0.6f32, 0.2, 0.7] {
            let leaning = [x, 0.4, x + 0.5 * (0.0 - x), 0.4 + 0.5 * (above - 0.4)];
            assert!(slope_after(&fix, &leaning, true) < 0.01);
        }
        // One turned right by 20° sees horizontals meet to the right, at (f / tan 20°, 0).
        let right = f / 20.0f32.to_radians().tan();
        let fix = rectify(0.0, 20.0, 0.0, f);
        for y in [-0.5f32, 0.1, 0.4] {
            let closing = [-0.4, y, -0.4 + 0.5 * (right + 0.4), y + 0.5 * (0.0 - y)];
            assert!(slope_after(&fix, &closing, false) < 0.01);
        }
        // One rolled clockwise by 20° sees the horizon run up to the right.
        let (s, c) = 20.0f32.to_radians().sin_cos();
        assert!(slope_after(&rectify(0.0, 0.0, 20.0, f), &[-0.5 * c, 0.5 * s, 0.5 * c, -0.5 * s], false) < 0.01);
    }

    // ---- 2. synthetic building -----------------------------------------------------------

    #[test]
    fn vertical_stands_the_building_upright() {
        for (n, view) in views().iter().enumerate() {
            let luma = render(W, H, building, view, 0.015, 11 + n as u64);
            let before = worst_slope(view, &Rectify::NONE, W, H, true);
            for focal in [Some(SHOT), None] {
                let fix = upright(Mode::Vertical, &luma, W, H, focal).expect("a building has verticals");
                let after = worst_slope(view, &fix, W, H, true);
                println!(
                    "Vertical  view p{:>5.1} y{:>5.1} r{:>4.1}  focal {:?}: verticals {before:.2}° -> {after:.3}°  \
                     (pitch {:.2}, roll {:.2}, f {:.3})",
                    view.pitch, view.yaw, view.roll, focal, fix.pitch, fix.roll, fix.focal
                );
                assert_eq!(fix.yaw, 0.0);
                assert!(after < 0.5, "verticals still lean {after}° for {view:?}, focal {focal:?}");
                if focal.is_some() {
                    assert!((fix.pitch - view.pitch).abs() < 0.5 && (fix.roll - view.roll).abs() < 0.3);
                }
            }
        }
    }

    #[test]
    fn full_squares_the_building() {
        for (n, view) in views().iter().enumerate() {
            let luma = render(W, H, building, view, 0.015, 23 + n as u64);
            for focal in [Some(SHOT), None] {
                let fix = upright(Mode::Full, &luma, W, H, focal).expect("a building has lines");
                let (v, hz) = (worst_slope(view, &fix, W, H, true), worst_slope(view, &fix, W, H, false));
                println!(
                    "Full      view p{:>5.1} y{:>5.1} r{:>4.1}  focal {:?}: verticals {v:.3}°, horizontals {hz:.3}°  \
                     (pitch {:.2}, yaw {:.2}, roll {:.2}, f {:.3})",
                    view.pitch, view.yaw, view.roll, focal, fix.pitch, fix.yaw, fix.roll, fix.focal
                );
                assert!(v < 0.5, "verticals still lean {v}° for {view:?}, focal {focal:?}");
                assert!(hz < 0.7, "horizontals still slope {hz}° for {view:?}, focal {focal:?}");
                if focal.is_some() {
                    assert!((fix.pitch - view.pitch).abs() < 0.5, "{fix:?} for {view:?}");
                    assert!((fix.yaw - view.yaw).abs() < 0.7, "{fix:?} for {view:?}");
                    assert!((fix.roll - view.roll).abs() < 0.3, "{fix:?} for {view:?}");
                }
            }
        }
    }

    #[test]
    fn level_returns_roll_only() {
        // A tilted horizon.
        for (n, roll) in [4.0f32, -6.5, 0.0, 12.0].into_iter().enumerate() {
            let view = rectify(0.0, 0.0, roll, SHOT);
            let luma = render(W, H, seascape, &view, 0.015, 31 + n as u64);
            for focal in [Some(SHOT), None] {
                let fix = upright(Mode::Level, &luma, W, H, focal).expect("a horizon is a clear line");
                let left = worst_slope(&view, &fix, W, H, false);
                println!("Level     horizon rolled {roll:>5.1}°, focal {focal:?}: roll {:.3}, left {left:.3}°", fix.roll);
                assert_eq!((fix.pitch, fix.yaw), (0.0, 0.0));
                assert!(left < 0.3, "horizon still slopes {left}°");
            }
        }
        // A building shot off-square: Level gives the camera's roll and nothing else.
        for (n, view) in views().iter().enumerate() {
            let luma = render(W, H, building, view, 0.015, 41 + n as u64);
            for focal in [Some(SHOT), None] {
                let fix = upright(Mode::Level, &luma, W, H, focal).expect("a building has lines");
                println!("Level     view p{:>5.1} y{:>5.1} r{:>4.1}  focal {focal:?}: roll {:.3}", view.pitch, view.yaw, view.roll, fix.roll);
                assert_eq!((fix.pitch, fix.yaw), (0.0, 0.0));
                assert!((fix.roll - view.roll).abs() < 0.3, "{fix:?} for {view:?}");
            }
        }
    }

    #[test]
    fn auto_improves_and_stays_moderate() {
        let mut all = views();
        all.push(rectify(30.0, 0.0, 0.0, SHOT));
        all.push(rectify(28.0, 6.0, 14.0, SHOT));
        all.push(rectify(10.0, 30.0, 0.0, SHOT));
        for (n, view) in all.iter().enumerate() {
            let luma = render(W, H, building, view, 0.015, 53 + n as u64);
            let before = worst_slope(view, &Rectify::NONE, W, H, true);
            for focal in [Some(SHOT), None] {
                let fix = upright(Mode::Auto, &luma, W, H, focal).expect("a building has lines");
                let after = worst_slope(view, &fix, W, H, true);
                println!(
                    "Auto      view p{:>5.1} y{:>5.1} r{:>4.1}  focal {:?}: verticals {before:.2}° -> {after:.2}°  \
                     (pitch {:.2}, yaw {:.2}, roll {:.2}, f {:.3})",
                    view.pitch, view.yaw, view.roll, focal, fix.pitch, fix.yaw, fix.roll, fix.focal
                );
                assert!(fix.pitch.abs() <= 20.0 && fix.yaw.abs() <= 20.0 && fix.roll.abs() <= 10.0, "{fix:?}");
                assert!(after < 0.7 * before, "{before}° -> {after}° for {view:?}");
            }
        }
    }

    // ---- 3. nothing to go by -------------------------------------------------------------

    #[test]
    fn no_clear_lines_gives_none() {
        let (w, h) = (900, 600);
        let mut rng = Rng(7);
        let noise: Vec<f32> = (0..w * h).map(|_| rng.next()).collect();
        let faint: Vec<f32> = (0..w * h).map(|_| 0.5 + 0.06 * (rng.next() - 0.5)).collect();
        let ramp: Vec<f32> = (0..w * h).map(|i| 0.7 * (i % w) as f32 / w as f32 + 0.3 * (i / w) as f32 / h as f32).collect();
        let glow: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = coords(w, h, (i % w) as f32, (i / w) as f32);
                (1.0 - 0.6 * (x * x + y * y)).clamp(0.0, 1.0) + 0.01 * (rng.next() - 0.5)
            })
            .collect();
        let flat = vec![0.4f32; w * h];
        for (name, luma) in [("noise", &noise), ("faint noise", &faint), ("ramp", &ramp), ("glow", &glow), ("flat", &flat)] {
            for mode in [Mode::Level, Mode::Vertical, Mode::Full, Mode::Auto] {
                for focal in [Some(1.3), None] {
                    assert_eq!(upright(mode, luma, w, h, focal), None, "{name}, {mode:?}");
                }
            }
        }
        // Coarser noise, as a 2000 px preview's grain would be after reduction.
        let (w, h) = (2000, 1333);
        let grain: Vec<f32> = (0..w * h).map(|_| rng.next()).collect();
        assert_eq!(upright(Mode::Full, &grain, w, h, None), None);
        // Bad input.
        assert_eq!(upright(Mode::Full, &flat, 0, 10, None), None);
        assert_eq!(upright(Mode::Full, &flat[..10], 900, 600, None), None);
        assert_eq!(upright(Mode::Full, &flat[..64], 8, 8, None), None);
    }

    // ---- 4. guided -----------------------------------------------------------------------

    #[test]
    fn guided_needs_two_segments() {
        assert_eq!(guided(&[], Some(1.3)), None);
        assert_eq!(guided(&[[0.1, -0.4, 0.12, 0.4]], Some(1.3)), None);
        assert_eq!(guided(&[[0.1, -0.4, 0.12, 0.4]], None), None);
        // A segment of no length is no segment.
        assert_eq!(guided(&[[0.1, -0.4, 0.12, 0.4], [0.3, 0.3, 0.3, 0.3]], None), None);
    }

    #[test]
    fn guided_leaves_upright_lines_alone() {
        let fix = guided(&[[-0.5, -0.4, -0.5, 0.4], [0.4, 0.3, 0.4, -0.2]], Some(1.3)).unwrap();
        assert!(fix.pitch.abs() < 1e-3 && fix.yaw == 0.0 && fix.roll.abs() < 1e-3, "{fix:?}");
        let fix = guided(&[[-0.5, -0.3, 0.5, -0.3], [0.4, 0.3, -0.4, 0.3]], None).unwrap();
        assert!(fix.pitch == 0.0 && fix.yaw.abs() < 1e-3 && fix.roll.abs() < 1e-3, "{fix:?}");
        let square = [[-0.5, -0.4, -0.5, 0.4], [0.4, 0.3, 0.4, -0.2], [-0.5, -0.3, 0.5, -0.3], [0.4, 0.3, -0.4, 0.3]];
        for focal in [Some(0.9), None] {
            let fix = guided(&square, focal).unwrap();
            assert!(fix.pitch.abs() < 1e-3 && fix.yaw.abs() < 1e-3 && fix.roll.abs() < 1e-3, "{fix:?}");
        }
        // Parallel but leaning: a turn, and no perspective.
        let lean = 5.0f32.to_radians().tan();
        let fix = guided(&[[-0.3, -0.4, -0.3 + 0.8 * lean, 0.4], [0.2, -0.4, 0.2 + 0.8 * lean, 0.4]], None).unwrap();
        assert!(fix.pitch.abs() < 1e-3 && fix.yaw == 0.0 && (fix.roll - 5.0).abs() < 1e-3, "{fix:?}");
    }

    #[test]
    fn guided_one_of_each_is_a_roll() {
        let view = rectify(0.0, 0.0, 7.0, 1.3);
        let segments = [seen(&view, -0.3, -0.4, -0.3, 0.4), seen(&view, -0.5, 0.2, 0.5, 0.2)];
        for focal in [Some(1.3), None] {
            let fix = guided(&segments, focal).unwrap();
            assert_eq!((fix.pitch, fix.yaw), (0.0, 0.0));
            assert!((fix.roll - 7.0).abs() < 0.01, "{fix:?}");
            assert!(slope_after(&fix, &segments[0], true) < 0.2 && slope_after(&fix, &segments[1], false) < 0.2);
        }
        // Lines that disagree split the difference.
        let fix = guided(&[seen(&rectify(0.0, 0.0, 2.0, 1.3), 0.0, -0.4, 0.0, 0.4), seen(&rectify(0.0, 0.0, 6.0, 1.3), -0.4, 0.0, 0.4, 0.0)], None).unwrap();
        assert!((fix.roll - 4.0).abs() < 0.01, "{fix:?}");
    }

    #[test]
    fn guided_pairs_fix_their_own_angles() {
        for view in [rectify(14.0, 0.0, 0.0, 1.1), rectify(-22.0, 0.0, 4.0, 1.6), rectify(31.0, 0.0, -9.0, 0.8)] {
            let segments = [seen(&view, -0.5, -0.4, -0.5, 0.4), seen(&view, 0.4, 0.3, 0.4, -0.3)];
            let fix = guided(&segments, Some(view.focal)).unwrap();
            println!("Guided 2V {view:?} -> {fix:?}");
            assert!(fix.yaw == 0.0 && (fix.pitch - view.pitch).abs() < 0.02 && (fix.roll - view.roll).abs() < 0.02);
            assert!(segments.iter().all(|s| slope_after(&fix, s, true) < 0.2));
            // Without the focal length the lines still come out vertical.
            let fix = guided(&segments, None).unwrap();
            assert!(segments.iter().all(|s| slope_after(&fix, s, true) < 0.2), "{fix:?}");
        }
        for view in [rectify(0.0, 12.0, 0.0, 1.1), rectify(0.0, -25.0, 5.0, 1.6), rectify(0.0, 33.0, -8.0, 0.8)] {
            let segments = [seen(&view, -0.5, -0.3, 0.5, -0.3), seen(&view, 0.4, 0.35, -0.4, 0.35)];
            let fix = guided(&segments, Some(view.focal)).unwrap();
            println!("Guided 2H {view:?} -> {fix:?}");
            assert!(fix.pitch == 0.0 && (fix.yaw - view.yaw).abs() < 0.02 && (fix.roll - view.roll).abs() < 0.02);
            assert!(segments.iter().all(|s| slope_after(&fix, s, false) < 0.2));
            let fix = guided(&segments, None).unwrap();
            assert!(segments.iter().all(|s| slope_after(&fix, s, false) < 0.2), "{fix:?}");
        }
    }

    #[test]
    fn guided_solves_all_three() {
        for view in [rectify(15.0, 10.0, 3.0, 1.1), rectify(-12.0, 24.0, -5.0, 1.7), rectify(26.0, -18.0, 7.0, 0.8)] {
            let v = [seen(&view, -0.5, -0.4, -0.5, 0.4), seen(&view, 0.4, 0.3, 0.4, -0.3)];
            let hz = [seen(&view, -0.5, -0.3, 0.5, -0.3), seen(&view, 0.4, 0.35, -0.4, 0.35)];
            let all = [v[0], v[1], hz[0], hz[1]];
            let check = |fix: &Rectify, label: &str| {
                println!("Guided {label} {view:?} -> {fix:?}");
                assert!((fix.pitch - view.pitch).abs() < 0.05, "{label}: {fix:?}");
                assert!((fix.yaw - view.yaw).abs() < 0.05, "{label}: {fix:?}");
                assert!((fix.roll - view.roll).abs() < 0.05, "{label}: {fix:?}");
                assert!(v.iter().all(|s| slope_after(fix, s, true) < 0.2), "{label}");
                assert!(hz.iter().all(|s| slope_after(fix, s, false) < 0.2), "{label}");
            };
            // Both pairs, focal known.
            check(&guided(&all, Some(view.focal)).unwrap(), "2V+2H");
            // Both pairs, focal recovered from the two vanishing points.
            let fix = guided(&all, None).unwrap();
            assert!((fix.focal - view.focal).abs() < 0.01 * view.focal, "focal {} for {}", fix.focal, view.focal);
            check(&fix, "2V+2H, focal recovered");
            // A pair and one of the other kind, in any order.
            check(&guided(&[v[0], hz[1], v[1]], Some(view.focal)).unwrap(), "2V+1H");
            check(&guided(&[hz[0], v[1], hz[1]], Some(view.focal)).unwrap(), "1V+2H");
        }
    }

    #[test]
    fn guided_with_the_wrong_focal_favours_the_verticals() {
        // Lines shot at one focal length, solved with another: the two directions are then not
        // at right angles, and no rotation can square both.
        let view = rectify(18.0, 14.0, 4.0, 0.8);
        let v = [seen(&view, -0.5, -0.4, -0.5, 0.4), seen(&view, 0.4, 0.3, 0.4, -0.3)];
        let hz = [seen(&view, -0.5, -0.3, 0.5, -0.3), seen(&view, 0.4, 0.35, -0.4, 0.35)];
        let fix = guided(&[v[0], v[1], hz[0], hz[1]], Some(1.6)).unwrap();
        let slopes = [slope_after(&fix, &hz[0], false), slope_after(&fix, &hz[1], false)];
        println!("Guided wrong focal: {fix:?}, horizontals left sloping {slopes:?}");
        assert_eq!(fix.focal, 1.6);
        // The verticals come out vertical; the horizontals parallel, sharing what slope is left.
        assert!(v.iter().all(|s| slope_after(&fix, s, true) < 0.2));
        assert!((slopes[0] - slopes[1]).abs() < 0.2 && slopes[0] > 0.5, "{slopes:?}");
    }

    #[test]
    fn guided_focal_recovery_needs_a_sane_answer() {
        // Verticals that meet and horizontals that are parallel leave the focal undetermined.
        let view = rectify(15.0, 0.0, 0.0, 0.9);
        let all = [
            seen(&view, -0.5, -0.4, -0.5, 0.4),
            seen(&view, 0.4, 0.3, 0.4, -0.3),
            seen(&view, -0.5, -0.3, 0.5, -0.3),
            seen(&view, 0.4, 0.35, -0.4, 0.35),
        ];
        let fix = guided(&all, None).unwrap();
        assert_eq!(fix.focal, DEFAULT_FOCAL);
        assert!(all[..2].iter().all(|s| slope_after(&fix, s, true) < 0.2));
        assert!(all[2..].iter().all(|s| slope_after(&fix, s, false) < 0.2));
        // Vanishing points on the same side of the centre fit no focal length at all.
        let odd = [[-0.3, -0.4, -0.2, 0.4], [0.3, -0.4, 0.2, 0.4], [-0.4, 0.1, 0.4, 0.2], [-0.4, 0.5, 0.4, 0.3]];
        let fix = guided(&odd, None).unwrap();
        assert_eq!(fix.focal, DEFAULT_FOCAL);
        assert!(odd[..2].iter().all(|s| slope_after(&fix, s, true) < 0.2), "{fix:?}");
    }

    // ---- harder pictures ------------------------------------------------------------------

    /// Full with the focal length unknown, checked against the scene.
    fn check_full(label: &str, luma: &[f32], w: usize, h: usize, view: &Rectify) -> Rectify {
        let fix = upright(Mode::Full, luma, w, h, None).unwrap_or_else(|| panic!("{label}: no lines found"));
        let (v, hz) = (worst_slope(view, &fix, w, h, true), worst_slope(view, &fix, w, h, false));
        println!(
            "Full      {label:<22}: verticals {v:.3}°, horizontals {hz:.3}°  (pitch {:.2}, yaw {:.2}, roll {:.2}, f {:.3})",
            fix.pitch, fix.yaw, fix.roll, fix.focal
        );
        assert!(v < 0.5, "{label}: verticals still lean {v}°");
        assert!(hz < 0.7, "{label}: horizontals still slope {hz}°");
        fix
    }

    #[test]
    fn any_size_and_shape() {
        let view = rectify(15.0, 10.0, 3.0, SHOT);
        for (w, h) in [(300, 200), (640, 427), (800, 1200), (1000, 1000), (3000, 2000)] {
            let luma = render(w, h, building, &view, 0.015, 61);
            check_full(&format!("{w}x{h}"), &luma, w, h, &view);
        }
    }

    #[test]
    fn grain_haze_and_clutter() {
        let view = rectify(15.0, 10.0, 3.0, SHOT);
        // Heavy grain.
        let luma = render(W, H, building, &view, 0.1, 62);
        check_full("noise ±0.1", &luma, W, H, &view);
        // A tenth of the contrast, under the usual noise.
        let luma = render(W, H, |x, y| 0.5 + 0.1 * (building(x, y) - 0.5), &view, 0.015, 63);
        check_full("contrast × 0.1", &luma, W, H, &view);
        // Slanting stripes laid over everything.
        let striped = |x: f32, y: f32| {
            let a = 0.5 + 0.5 * (60.0 * (0.8 * x + 0.6 * y)).sin();
            let b = 0.5 + 0.5 * (45.0 * (0.5 * x - 0.87 * y)).sin();
            0.7 * building(x, y) + 0.15 * smooth(4.0 * a - 1.5) + 0.15 * smooth(4.0 * b - 1.5)
        };
        let luma = render(W, H, striped, &view, 0.015, 64);
        check_full("slanting stripes", &luma, W, H, &view);
        // The building in the left third only.
        let partial = |x: f32, y: f32| if x < -0.25 { building(x, y) } else { 0.80 + 0.12 * y };
        let luma = render(W, H, partial, &view, 0.015, 65);
        check_full("left third only", &luma, W, H, &view);
    }

    #[test]
    fn other_lenses_and_steeper_views() {
        // With the focal length unknown, Full works it out from the two vanishing points.
        for focal in [0.6f32, 2.0, 4.0] {
            let view = rectify(15.0, 10.0, 3.0, focal);
            let luma = render(W, H, building, &view, 0.015, 66);
            let fix = check_full(&format!("shot at f {focal}"), &luma, W, H, &view);
            assert!((fix.focal - focal).abs() < 0.03 * focal, "focal {} for {focal}", fix.focal);
            assert!((fix.pitch - view.pitch).abs() < 0.5 && (fix.yaw - view.yaw).abs() < 0.7);
        }
        for view in [rectify(35.0, 0.0, 0.0, SHOT), rectify(0.0, 35.0, 0.0, SHOT), rectify(30.0, 30.0, 10.0, SHOT), rectify(2.0, 1.0, 0.5, SHOT), rectify(0.0, 0.0, 18.0, SHOT)] {
            let luma = render(W, H, building, &view, 0.015, 67);
            check_full(&format!("p{} y{} r{}", view.pitch, view.yaw, view.roll), &luma, W, H, &view);
        }
        // Past the limits the answer is the limit, not nonsense.
        let view = rectify(47.0, 0.0, 0.0, SHOT);
        let luma = render(W, H, building, &view, 0.015, 68);
        let fix = upright(Mode::Vertical, &luma, W, H, Some(SHOT)).unwrap();
        assert!(fix.pitch == 40.0 && fix.roll.abs() < 0.3, "{fix:?}");
        assert!(worst_slope(&view, &fix, W, H, true) < worst_slope(&view, &Rectify::NONE, W, H, true));
    }

    #[test]
    fn lines_that_are_not_uprights_are_left_alone() {
        let modes = [Mode::Level, Mode::Vertical, Mode::Full, Mode::Auto];
        // Rings, and a building turned 45°: nothing near upright to go by.
        let rings = |x: f32, y: f32| 0.5 + 0.3 * smooth(3.0 * (40.0 * (x * x + y * y).sqrt()).sin());
        let k = std::f32::consts::FRAC_1_SQRT_2;
        let diamond = |x: f32, y: f32| building(k * (x + y), k * (y - x));
        for (name, luma) in [("rings", render(W, H, rings, &Rectify::NONE, 0.015, 71)), ("diamond", render(W, H, diamond, &Rectify::NONE, 0.015, 72))] {
            for mode in modes {
                assert_eq!(upright(mode, &luma, W, H, None), None, "{name}, {mode:?}");
            }
        }
        // A road running to a vanishing point inside the frame, under a level horizon: its
        // edges are not verticals, so there is nothing to correct.
        let road = |x: f32, y: f32| {
            if y < -0.05 {
                return 0.80 + 0.10 * y;
            }
            let u = (x / (y + 0.05).max(1e-4)).abs();
            0.35 + 0.40 * (band(u, 0.9, 1.0) + band(u, -1.0, 0.03))
        };
        let luma = render(W, H, road, &Rectify::NONE, 0.015, 73);
        for mode in modes {
            for focal in [Some(SHOT), None] {
                let fix = upright(mode, &luma, W, H, focal).expect("the horizon is a clear line");
                println!("Road      {mode:?}, focal {focal:?}: {fix:?}");
                assert!(fix.pitch.abs() < 0.5 && fix.yaw.abs() < 0.5 && fix.roll.abs() < 0.3, "{mode:?}: {fix:?}");
            }
        }
    }

    // ---- 5. speed ------------------------------------------------------------------------

    #[test]
    fn full_is_fast_on_a_preview() {
        let (w, h) = (2000, 1333);
        let view = rectify(15.0, 10.0, 3.0, SHOT);
        let luma = render(w, h, building, &view, 0.015, 97);
        let mut best = f64::INFINITY;
        let mut fix = None;
        for _ in 0..3 {
            let start = Instant::now();
            fix = upright(Mode::Full, &luma, w, h, None);
            best = best.min(start.elapsed().as_secs_f64());
        }
        let fix = fix.expect("a building has lines");
        let (v, hz) = (worst_slope(&view, &fix, w, h, true), worst_slope(&view, &fix, w, h, false));
        println!("Speed     upright(Full) on {w}x{h}: {:.1} ms (best of 3); verticals {v:.3}°, horizontals {hz:.3}°, {fix:?}", best * 1e3);
        assert!(v < 0.5 && hz < 0.7);
        assert!(best < 1.5, "upright(Full) took {best} s");
    }
}
