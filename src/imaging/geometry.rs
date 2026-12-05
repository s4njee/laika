//! The geometry stage: lens distortion, chromatic aberration, Upright and the manual
//! transform, then straighten and crop.
//!
//! Everything here moves pixels, and all of it is one resampling: for each pixel of the output,
//! [`Warp`] says where on the photo as shot it comes from. Going from the output back to the
//! photo, the steps are:
//!
//! 1. the straighten angle, about the centre of the canvas (the canvas is the photo's size);
//! 2. the manual transform (offset, scale, aspect, rotate, vertical and horizontal) and
//!    Upright, as one homography;
//! 3. lens distortion, the manual amount and then the profile's, each a change of radius
//!    about the centre;
//! 4. lateral chromatic aberration: red and blue each a touch nearer to or further from the
//!    centre than green.
//!
//! The crop is an upright rectangle on the canvas, in fractions of its width and height, so
//! 0,0–1,1 with no angle is the whole canvas. A crop must stay on the photo: once the photo is
//! turned or bent, parts of the canvas are empty, and [`Crop::fit`] keeps the rectangle clear
//! of them.
//!
//! Positive angles turn the photo clockwise.

use super::develop::{Developed, HISTOGRAM_BINS, Histogram, Param, Settings};
use super::lensfun::Correction;
use super::par_rows;
use super::perspective::{self, IDENTITY, Mat3, Rectify};

/// The largest straightening angle, either way.
pub const MAX_ANGLE: f32 = 45.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Degrees, clockwise.
    pub angle: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Crop { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0, angle: 0.0 }
    }
}

/// Where a point of the canvas comes from on the photo (both in pixels), for a turn alone.
fn to_photo(x: f32, y: f32, w: f32, h: f32, (sin, cos): (f32, f32)) -> (f32, f32) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (dx, dy) = (x - cx, y - cy);
    // The inverse of a clockwise turn (y points down).
    (cx + dx * cos + dy * sin, cy - dx * sin + dy * cos)
}

/// The focal length the manual Vertical and Horizontal sliders assume, in half-diagonals
/// (about a 35 mm lens on full frame). It is fixed so the same slider value does the same to
/// every photo.
const MANUAL_FOCAL: f32 = 1.6;
/// How far the camera is turned back at ±100 on Vertical or Horizontal, in degrees.
const MANUAL_TILT: f32 = 30.0;
/// The manual Distortion slider at ±100: the change of radius at the corner.
const MANUAL_DISTORTION: f32 = 0.25;
/// How far out the table for undoing the radius change reaches, in half-diagonals.
const RADIUS_REACH: f32 = 3.0;
const RADIUS_STEPS: usize = 3072;

/// Where every point of the canvas comes from on the photo as shot, apart from the straighten
/// angle (which belongs to the crop and is given with each point).
#[derive(Clone, Debug)]
pub struct Warp {
    pub(crate) w: f32,
    pub(crate) h: f32,
    /// Half the diagonal, in pixels: the unit the lens and perspective maths work in.
    pub(crate) norm: f32,
    /// Corrected to uncorrected (the manual transform undone, then Upright), and back.
    pub(crate) back: Mat3,
    pub(crate) forward: Mat3,
    /// Upright alone, photo as shot to corrected: Guided's lines are kept in its input.
    upright: Mat3,
    upright_back: Mat3,
    pub(crate) projective: bool,
    /// Changes of radius, corrected to as shot: the manual amount, then the profile's.
    pub(crate) radial: Vec<[f32; 5]>,
    /// The inverse of the radius changes: for a radius as shot, the corrected one over it.
    pub(crate) unradial: Vec<f32>,
    /// Red and blue against green.
    pub(crate) tca: Option<[[f32; 5]; 2]>,
    /// Nothing but the straighten angle moves a pixel.
    pub(crate) plain: bool,
    /// Constrain Crop, or nothing that could leave the canvas empty beyond a plain turn.
    constrain: bool,
}

fn poly(c: &[f32; 5], x: f32) -> f32 {
    c[0] + x * (c[1] + x * (c[2] + x * (c[3] + x * c[4])))
}

/// `c` zoomed in by `z`: the same change of radius seen at `z` times the scale.
fn zoomed(c: &[f32; 5], z: f32) -> [f32; 5] {
    let mut out = [0.0; 5];
    let mut power = z;
    for (o, c) in out.iter_mut().zip(c) {
        *o = c * power;
        power *= z;
    }
    out
}

/// The largest zoom (at most 1) at which a change of radius leaves no part of an `a` × `b`
/// half-sized frame empty: a correction that pulls the edges in is enlarged until they fill it.
fn fill_zoom(c: &[f32; 5], a: f32, b: f32) -> f32 {
    let covered = |z: f32| {
        let edge = |x: f32, y: f32| {
            let k = z * poly(c, (x * x + y * y).sqrt() * z);
            (x * k).abs() <= a * 1.0005 && (y * k).abs() <= b * 1.0005
        };
        (0..=8).all(|i| {
            let t = i as f32 / 8.0;
            edge(a * t, b) && edge(a, b * t)
        })
    };
    if covered(1.0) {
        return 1.0;
    }
    let (mut lo, mut hi) = (0.5f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if covered(mid) { lo = mid } else { hi = mid }
    }
    lo
}

impl Warp {
    /// A canvas of `w` × `h` pixels on which nothing but the straighten angle moves a pixel.
    pub fn plain(w: f32, h: f32) -> Warp {
        Warp {
            w,
            h,
            norm: (w * w + h * h).sqrt().max(1.0) / 2.0,
            back: IDENTITY,
            forward: IDENTITY,
            upright: IDENTITY,
            upright_back: IDENTITY,
            projective: false,
            radial: Vec::new(),
            unradial: Vec::new(),
            tca: None,
            plain: true,
            constrain: true,
        }
    }

    /// The warp `settings` ask for on a `w` × `h` photo, with the lens profile's `correction`
    /// for this shot when there is one. `fringe` is the chromatic aberration measured from the
    /// photo itself, used when the profile has none.
    pub fn new(settings: &Settings, correction: Option<&Correction>, fringe: Option<[[f32; 5]; 2]>, w: f32, h: f32) -> Warp {
        let mut warp = Warp::plain(w, h);
        let (a, b) = (w / 2.0 / warp.norm, h / 2.0 / warp.norm);
        let lens = &settings.lens;
        if lens.on {
            let manual = settings.get(Param::LensDistortion) / 100.0;
            if manual != 0.0 {
                // Positive straightens lines that bow outwards (barrel distortion): the corners
                // are pushed out, and the frame stays full. Negative pulls the corners in.
                let k = -manual * MANUAL_DISTORTION;
                warp.radial.push([1.0, 0.0, k, 0.0, 0.0]);
            }
            let profile = correction.filter(|_| lens.profile);
            let amount = settings.get(Param::LensProfileDistortion) / 100.0;
            if let Some(c) = profile.and_then(|c| c.distortion)
                && amount != 0.0
            {
                // Part of the correction (or more than all of it) by scaling its change of radius.
                let mut scaled = c;
                scaled[0] = 1.0 + (c[0] - 1.0) * amount;
                for k in &mut scaled[1..] {
                    *k *= amount;
                }
                warp.radial.push(zoomed(&scaled, fill_zoom(&scaled, a, b)));
            }
            if lens.remove_ca {
                warp.tca = profile.and_then(|c| c.tca).or(fringe);
            }
        }
        let transform = &settings.transform;
        if transform.on {
            let upright = transform.upright_rectify().map(|rectify| (rectify.matrix(), rectify.inverse()));
            let manual = manual_transform(settings, a, b);
            if let Some((matrix, inverse)) = upright {
                (warp.upright, warp.upright_back) = (matrix, inverse);
            }
            if upright.is_some() || manual.is_some() {
                let (manual, manual_back) = manual.unwrap_or((IDENTITY, IDENTITY));
                warp.forward = perspective::multiply(&manual, &warp.upright);
                warp.back = perspective::multiply(&warp.upright_back, &manual_back);
                warp.projective = true;
            }
        }
        warp.plain = warp.radial.is_empty() && warp.tca.is_none() && !warp.projective;
        // A plain turn is always kept clear of its empty corners; anything more only when
        // Constrain Crop asks.
        warp.constrain = warp.plain || transform.constrain;
        if !warp.radial.is_empty() {
            warp.unradial = warp.build_unradial();
        }
        warp
    }

    pub fn is_plain(&self) -> bool {
        self.plain
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    /// The radius as shot for a corrected radius, as a factor on it.
    fn radial_factor(&self, r: f32) -> f32 {
        let (mut r, mut factor) = (r, 1.0);
        for c in &self.radial {
            let k = poly(c, r);
            r *= k;
            factor *= k;
        }
        factor
    }

    /// For radii as shot from 0 to [`RADIUS_REACH`], the corrected radius over it.
    fn build_unradial(&self) -> Vec<f32> {
        // Walk the corrected radius outwards and note where each radius as shot is passed. The
        // change of radius is monotonic over any frame a lens fills.
        let step = RADIUS_REACH / RADIUS_STEPS as f32;
        let mut table = vec![1.0f32; RADIUS_STEPS + 1];
        let fine = step / 4.0;
        let (mut ru, mut rd_before, mut next) = (0.0f32, 0.0f32, 1usize);
        while next <= RADIUS_STEPS && ru < RADIUS_REACH * 4.0 {
            ru += fine;
            let rd = ru * self.radial_factor(ru);
            if rd <= rd_before {
                break; // Folded back: past any real frame.
            }
            while next <= RADIUS_STEPS && rd >= next as f32 * step {
                let target = next as f32 * step;
                let at = ru - fine * (rd - target) / (rd - rd_before);
                table[next] = at / target;
                next += 1;
            }
            rd_before = rd;
        }
        for i in next..=RADIUS_STEPS {
            table[i] = table[next.saturating_sub(1)];
        }
        table[0] = table[1];
        table
    }

    fn unradial_factor(&self, rd: f32) -> f32 {
        if self.unradial.is_empty() {
            return 1.0;
        }
        let at = (rd / RADIUS_REACH * RADIUS_STEPS as f32).clamp(0.0, RADIUS_STEPS as f32 - 1.0);
        let (i, f) = (at.floor() as usize, at.fract());
        self.unradial[i] * (1.0 - f) + self.unradial[i + 1] * f
    }

    /// Where the canvas point `(x, y)` comes from on the photo, in pixels, for a straighten
    /// turn given as its sine and cosine.
    #[inline]
    pub fn to_photo(&self, x: f32, y: f32, rot: (f32, f32)) -> (f32, f32) {
        let (px, py) = to_photo(x, y, self.w, self.h, rot);
        if self.plain {
            return (px, py);
        }
        let (cx, cy) = (self.w / 2.0, self.h / 2.0);
        let (mut nx, mut ny) = ((px - cx) / self.norm, (py - cy) / self.norm);
        if self.projective {
            (nx, ny) = perspective::apply(&self.back, nx, ny);
        }
        if !self.radial.is_empty() {
            let k = self.radial_factor((nx * nx + ny * ny).sqrt());
            (nx, ny) = (nx * k, ny * k);
        }
        (cx + nx * self.norm, cy + ny * self.norm)
    }

    /// [`Self::to_photo`] for a straighten angle in degrees.
    pub fn to_photo_at(&self, x: f32, y: f32, angle: f32) -> (f32, f32) {
        self.to_photo(x, y, angle.to_radians().sin_cos())
    }

    /// Where red and blue come from, given where green does: each a little nearer to or
    /// further from the centre.
    #[inline]
    fn fringes(&self, (px, py): (f32, f32)) -> Option<[(f32, f32); 2]> {
        let tca = self.tca.as_ref()?;
        let (cx, cy) = (self.w / 2.0, self.h / 2.0);
        let (nx, ny) = ((px - cx) / self.norm, (py - cy) / self.norm);
        let r = (nx * nx + ny * ny).sqrt();
        Some([0, 1].map(|c| {
            let k = poly(&tca[c], r);
            (cx + nx * k * self.norm, cy + ny * k * self.norm)
        }))
    }

    /// Where the photo's pixel `(px, py)` lands on the canvas turned by `angle` degrees: the
    /// inverse of [`Self::to_photo`].
    pub fn to_canvas(&self, px: f32, py: f32, angle: f32) -> (f32, f32) {
        self.to_canvas_turned(px, py, angle.to_radians().sin_cos())
    }

    #[inline]
    pub fn to_canvas_turned(&self, px: f32, py: f32, (sin, cos): (f32, f32)) -> (f32, f32) {
        let (cx, cy) = (self.w / 2.0, self.h / 2.0);
        let (mut x, mut y) = (px, py);
        if !self.plain {
            let (mut nx, mut ny) = ((px - cx) / self.norm, (py - cy) / self.norm);
            let k = self.unradial_factor((nx * nx + ny * ny).sqrt());
            (nx, ny) = (nx * k, ny * k);
            if self.projective {
                (nx, ny) = perspective::apply(&self.forward, nx, ny);
            }
            (x, y) = (cx + nx * self.norm, cy + ny * self.norm);
        }
        let (dx, dy) = (x - cx, y - cy);
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    }

    /// A canvas point (upright canvas, pixels) in the coordinates Guided Upright's lines are
    /// kept in: the photo before Upright, from its centre, in half-diagonals.
    pub fn canvas_to_guide(&self, x: f32, y: f32, angle: f32) -> (f32, f32) {
        let (px, py) = to_photo(x, y, self.w, self.h, angle.to_radians().sin_cos());
        let (nx, ny) = ((px - self.w / 2.0) / self.norm, (py - self.h / 2.0) / self.norm);
        if self.projective { perspective::apply(&self.back, nx, ny) } else { (nx, ny) }
    }

    /// The inverse of [`Self::canvas_to_guide`].
    pub fn guide_to_canvas(&self, gx: f32, gy: f32, angle: f32) -> (f32, f32) {
        let (nx, ny) = if self.projective { perspective::apply(&self.forward, gx, gy) } else { (gx, gy) };
        let (cx, cy) = (self.w / 2.0, self.h / 2.0);
        let (sin, cos) = angle.to_radians().sin_cos();
        let (dx, dy) = (nx * self.norm, ny * self.norm);
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    }

    /// The canvas point `(x, y)` shows part of the photo, rather than the empty space a turn
    /// or a transform leaves around it.
    fn covers(&self, x: f32, y: f32, rot: (f32, f32)) -> bool {
        // Room for rounding only, whatever units the canvas is measured in: a fifth of a pixel
        // on a photo a thousand wide.
        let slack = self.w.max(self.h) * 2e-4;
        let (px, py) = if self.constrain { self.to_photo(x, y, rot) } else { to_photo(x, y, self.w, self.h, rot) };
        px.is_finite() && py.is_finite() && px >= -slack && py >= -slack && px <= self.w + slack && py <= self.h + slack
    }
}

/// The manual transform as a homography in half-diagonals, photo to corrected, with its
/// inverse; `None` when every slider is at rest. `a` and `b` are the photo's half width and
/// half height.
fn manual_transform(settings: &Settings, a: f32, b: f32) -> Option<(Mat3, Mat3)> {
    let get = |p: Param| settings.get(p);
    let (vertical, horizontal) = (get(Param::PerspVertical) / 100.0, get(Param::PerspHorizontal) / 100.0);
    let (rotate, aspect) = (get(Param::PerspRotate), get(Param::PerspAspect) / 100.0);
    let (scale, x, y) = (get(Param::PerspScale) / 100.0, get(Param::PerspX) / 100.0, get(Param::PerspY) / 100.0);
    if vertical == 0.0 && horizontal == 0.0 && rotate == 0.0 && aspect == 0.0 && scale == 1.0 && x == 0.0 && y == 0.0 {
        return None;
    }
    // Negative Vertical is for a camera that looked up (verticals that lean in at the top),
    // as in Lightroom; negative Horizontal for one that looked to the right.
    let tilt = Rectify { pitch: -vertical * MANUAL_TILT, yaw: -horizontal * MANUAL_TILT, roll: rotate, focal: MANUAL_FOCAL };
    // Positive Aspect makes the photo taller and narrower.
    let stretch = 2f32.powf(aspect * 0.5).sqrt();
    let (sx, sy) = (scale / stretch, scale * stretch);
    // ±100 on an offset is half the photo's width or height.
    let place: Mat3 = [[sx, 0.0, x * a], [0.0, sy, y * b], [0.0, 0.0, 1.0]];
    let forward = perspective::multiply(&place, &tilt.matrix());
    let back = perspective::invert(&forward)?;
    Some((forward, back))
}

impl Crop {
    pub fn is_full(&self) -> bool {
        *self == Crop::default()
    }

    /// The whole canvas at this crop's angle: what the crop tool shows while editing.
    pub fn uncropped(&self) -> Crop {
        Crop { angle: self.angle, ..Crop::default() }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    /// Width over height in pixels, for a `w`×`h` photo.
    pub fn aspect(&self, w: f32, h: f32) -> f32 {
        (self.width() * w) / (self.height() * h).max(1e-6)
    }

    /// The output size in pixels for a `w`×`h` photo.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        (((self.width() * w as f32).round() as u32).max(1), ((self.height() * h as f32).round() as u32).max(1))
    }

    /// The whole rectangle lies on the photo: its corners, and along its edges too where a
    /// lens correction or a transform bends the photo's own edge.
    pub fn is_inside(&self, warp: &Warp) -> bool {
        if self.width() <= 0.0 || self.height() <= 0.0 {
            return false;
        }
        let (w, h) = warp.size();
        let rot = self.angle.to_radians().sin_cos();
        let steps = if warp.is_plain() { 1 } else { 8 };
        (0..=steps).all(|i| {
            let t = i as f32 / steps as f32;
            let (x, y) = (self.left + self.width() * t, self.top + self.height() * t);
            warp.covers(x * w, self.top * h, rot)
                && warp.covers(x * w, self.bottom * h, rot)
                && warp.covers(self.left * w, y * h, rot)
                && warp.covers(self.right * w, y * h, rot)
        })
    }

    /// This rectangle, shrunk about its centre (and drawn toward the middle if need be) until
    /// it's clear of the empty parts of the canvas. Already clear, it's unchanged.
    pub fn fit(&self, warp: &Warp) -> Crop {
        if self.is_inside(warp) {
            return *self;
        }
        let (cx, cy) = ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0);
        let (hw, hh) = (self.width() / 2.0, self.height() / 2.0);
        let at = |t: f32, s: f32| {
            // `t` pulls the centre toward the middle of the canvas, `s` scales the size.
            let (mx, my) = (cx + (0.5 - cx) * t, cy + (0.5 - cy) * t);
            Crop { left: mx - hw * s, right: mx + hw * s, top: my - hh * s, bottom: my + hh * s, angle: self.angle }
        };
        let mut best = None;
        for step in 0..=10 {
            let t = step as f32 / 10.0;
            if !at(t, 0.0001).is_inside(warp) {
                continue;
            }
            let (mut lo, mut hi) = (0.0001f32, 1.0f32);
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                if at(t, mid).is_inside(warp) { lo = mid } else { hi = mid }
            }
            best = Some(at(t, lo));
            if lo > 0.0 {
                break;
            }
        }
        best.unwrap_or_else(|| at(1.0, 0.01))
    }

    /// The largest rectangle of `aspect` (width over height, in pixels) centred on the canvas
    /// that fits the photo turned by `angle`.
    pub fn largest(aspect: f32, angle: f32, warp: &Warp) -> Crop {
        // Start with the biggest rectangle of that shape on the canvas, then fit it.
        let (w, h) = warp.size();
        let canvas = w / h;
        let (fw, fh) = if aspect >= canvas { (1.0, canvas / aspect) } else { (aspect / canvas, 1.0) };
        Crop { left: 0.5 - fw / 2.0, right: 0.5 + fw / 2.0, top: 0.5 - fh / 2.0, bottom: 0.5 + fh / 2.0, angle }.fit(warp)
    }

    /// The largest rectangle of `aspect` inside this one, sharing its centre.
    pub fn with_aspect(&self, aspect: f32, warp: &Warp) -> Crop {
        let (w, h) = warp.size();
        let (cx, cy) = ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0);
        let (pw, ph) = (self.width() * w, self.height() * h);
        let (nw, nh) = if pw / ph > aspect { (ph * aspect, ph) } else { (pw, pw / aspect) };
        let (hw, hh) = (nw / w / 2.0, nh / h / 2.0);
        Crop { left: cx - hw, right: cx + hw, top: cy - hh, bottom: cy + hh, angle: self.angle }.fit(warp)
    }

    /// The same area turned on its side (X in Lightroom): the aspect ratio inverted about the
    /// same centre, as large as fits.
    pub fn swapped(&self, warp: &Warp) -> Crop {
        let (w, h) = warp.size();
        let aspect = 1.0 / self.aspect(w, h);
        let (cx, cy) = ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0);
        // Keep the area, then let fit() pull it in.
        let area = self.width() * w * self.height() * h;
        let nh = (area / aspect).sqrt();
        let nw = nh * aspect;
        let (hw, hh) = ((nw / w / 2.0).min(0.5), (nh / h / 2.0).min(0.5));
        let (cx, cy) = (cx.clamp(hw, 1.0 - hw), cy.clamp(hh, 1.0 - hh));
        Crop { left: cx - hw, right: cx + hw, top: cy - hh, bottom: cy + hh, angle: self.angle }.with_aspect(aspect, warp)
    }

    /// The vignette's frame: maps a photo pixel to the crop's own coordinates, -1 to 1 across
    /// and down.
    pub fn frame<'a>(&self, warp: &'a Warp) -> VignetteFrame<'a> {
        let (w, h) = warp.size();
        VignetteFrame {
            warp,
            rot: self.angle.to_radians().sin_cos(),
            crop_centre: ((self.left + self.right) / 2.0 * w, (self.top + self.bottom) / 2.0 * h),
            half: ((self.width() * w / 2.0).max(1.0), (self.height() * h / 2.0).max(1.0)),
        }
    }
}

/// See [`Crop::frame`].
#[derive(Clone, Copy, Debug)]
pub struct VignetteFrame<'a> {
    pub(crate) warp: &'a Warp,
    pub(crate) rot: (f32, f32),
    pub(crate) crop_centre: (f32, f32),
    pub(crate) half: (f32, f32),
}

impl VignetteFrame<'_> {
    /// The crop's width over its height.
    pub fn aspect(&self) -> f32 {
        self.half.0 / self.half.1
    }

    pub fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (cx, cy) = self.warp.to_canvas_turned(x, y, self.rot);
        ((cx - self.crop_centre.0) / self.half.0, (cy - self.crop_centre.1) / self.half.1)
    }
}

/// How much of a pixel grid there is at a point: all of it on the grid, none of it a pixel or
/// more beyond, and in between falling off evenly, so half of it half a pixel out.
///
/// The fall is what lets two ways of working out the same place agree. Were the grid to end at
/// a line, a place a rounding error either side of the line would be the edge's colour one way
/// and empty the other: the GPU's pass and this one differed by a whole pixel like that.
#[inline]
fn cover(sw: usize, sh: usize, x: f32, y: f32) -> f32 {
    let along = |at: f32, size: usize| (at.min(size as f32 - at) + 1.0).clamp(0.0, 1.0);
    along(x, sw) * along(y, sh)
}

/// One channel of a pixel grid at a point between pixels (bilinear). Beyond the grid its
/// edge pixels carry on.
#[inline]
fn read<T: Copy + Into<f32>>(src: &[T], sw: usize, sh: usize, stride: usize, channel: usize, x: f32, y: f32) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let mut out = 0.0f32;
    for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
        for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
            // Clamp at the photo's own edges.
            let (cx, cy) = ((x0 as i64 + dx).clamp(0, sw as i64 - 1) as usize, (y0 as i64 + dy).clamp(0, sh as i64 - 1) as usize);
            out += src[(cy * sw + cx) * stride + channel].into() * wx * wy;
        }
    }
    out
}

/// One channel of a pixel grid at a point between pixels, fading out over the pixel past the
/// grid's edge (see [`cover`]). `None` beyond that: the empty space a turn or a transform
/// leaves, which stays black.
#[inline]
fn sample<T: Copy + Into<f32>>(src: &[T], sw: usize, sh: usize, stride: usize, channel: usize, x: f32, y: f32) -> Option<f32> {
    let cover = cover(sw, sh, x, y);
    (cover > 0.0).then(|| read(src, sw, sh, stride, channel, x, y) * cover)
}

/// The three channels of the output pixel whose centre is the canvas point `(x, y)`, in the
/// source's own channel order. `red` and `blue` are the source's channel indices for them.
#[inline]
#[allow(clippy::too_many_arguments)]
fn resample<T: Copy + Into<f32>>(
    src: &[T],
    (sw, sh): (usize, usize),
    stride: usize,
    (red, blue): (usize, usize),
    warp: &Warp,
    rot: (f32, f32),
    x: f32,
    y: f32,
) -> [f32; 3] {
    let green = warp.to_photo(x, y, rot);
    let mut out = [0.0f32; 3];
    // As much of the photo as there is where green is, for all three: a fringe never reaches
    // past the photo on its own, nor stops short of its edge.
    let cover = cover(sw, sh, green.0, green.1);
    if cover > 0.0 {
        let mut at = [green; 3];
        if let Some([r, b]) = warp.fringes(green) {
            (at[red], at[blue]) = (r, b);
        }
        for (c, o) in out.iter_mut().enumerate() {
            *o = read(src, sw, sh, stride, c, at[c].0, at[c].1) * cover;
        }
    }
    out
}

/// Where the centre of pixel `(x, y)` of a `w` × `h` photo, as `crop` and `warp` leave it,
/// comes from on the photo itself (in pixels, a pixel's centre at its index plus a half).
/// It is the green channel's place: a chromatic aberration fix moves red and blue by less
/// than a pixel around it.
pub fn source_point(crop: &Crop, warp: &Warp, (w, h): (u32, u32), x: f32, y: f32) -> (f32, f32) {
    warp.to_photo_at(crop.left * w as f32 + x + 0.5, crop.top * h as f32 + y + 0.5, crop.angle)
}

/// The photo's own light at a place on it (see [`source_point`]): `rgb` holds three values a
/// pixel. `None` off the photo.
pub fn light_at<T: Copy + Into<f32>>(rgb: &[T], (w, h): (u32, u32), (x, y): (f32, f32)) -> Option<[f32; 3]> {
    if !(x >= 0.0 && y >= 0.0 && x <= w as f32 && y <= h as f32) {
        return None;
    }
    let mut out = [0.0f32; 3];
    for (c, o) in out.iter_mut().enumerate() {
        *o = sample(rgb, w as usize, h as usize, 3, c, x, y)?;
    }
    Some(out)
}

/// A brightness map as `warp` leaves it, uncropped and unturned: the photo Upright looks at.
pub fn bend(luma: &[f32], w: usize, h: usize, warp: &Warp) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let threads = super::cores().min(h.max(1));
    let band = h.div_ceil(threads).max(1);
    super::scope(|scope| {
        for (i, rows) in out.chunks_mut(band * w).enumerate() {
            scope.spawn(move || {
                for (j, row) in rows.chunks_mut(w).enumerate() {
                    let y = (i * band + j) as f32 + 0.5;
                    for (x, value) in row.iter_mut().enumerate() {
                        let (px, py) = warp.to_photo(x as f32 + 0.5, y, (0.0, 1.0));
                        *value = sample(luma, w, h, 1, 0, px, py).unwrap_or(0.0);
                    }
                }
            });
        }
    });
    out
}

/// Apply the geometry to a developed photo: bend, turn and cut out the crop's rectangle.
/// The histogram is counted again over what's left.
pub fn apply(developed: &Developed, crop: &Crop, warp: &Warp) -> Developed {
    let (w, h) = (developed.width as f32, developed.height as f32);
    let (ow, oh) = crop.output_size(developed.width, developed.height);
    let rot = crop.angle.to_radians().sin_cos();
    let src = &developed.bgra;
    let size = (developed.width as usize, developed.height as usize);
    let mut bgra = vec![0u8; ow as usize * oh as usize * 4];
    let (x0, y0) = (crop.left * w, crop.top * h);
    par_rows(&mut bgra, ow as usize * 4, |first, band| {
        for (r, row) in band.chunks_mut(ow as usize * 4).enumerate() {
            let y = y0 + (first + r) as f32 + 0.5;
            for x in 0..ow as usize {
                // BGRA: red is channel 2, blue channel 0.
                let v = resample(src, size, 4, (2, 0), warp, rot, x0 + x as f32 + 0.5, y);
                let o = &mut row[x * 4..x * 4 + 4];
                for c in 0..3 {
                    o[c] = (v[c] + 0.5).min(255.0) as u8;
                }
                o[3] = 255;
            }
        }
    });
    let histogram = histogram_of(&bgra);
    Developed { width: ow, height: oh, bgra, histogram }
}

/// The histogram of finished pixels (blue, green, red, alpha), with its clipping flags.
pub(crate) fn histogram_of(bgra: &[u8]) -> Histogram {
    // Counted a band at a time on all cores, then added up.
    let threads = super::cores();
    let band = (bgra.len() / 4).div_ceil(threads).max(1) * 4;
    let parts: Vec<([[u32; HISTOGRAM_BINS]; 3], usize, usize)> = super::scope(|scope| {
        let handles: Vec<_> = bgra
            .chunks(band)
            .map(|part| {
                scope.spawn(move || {
                    let (mut counts, mut low, mut high) = ([[0u32; HISTOGRAM_BINS]; 3], 0usize, 0usize);
                    for p in part.chunks_exact(4) {
                        let (b, g, r) = (p[0], p[1], p[2]);
                        counts[0][r as usize >> 2] += 1;
                        counts[1][g as usize >> 2] += 1;
                        counts[2][b as usize >> 2] += 1;
                        low += usize::from(r == 0 && g == 0 && b == 0);
                        high += usize::from(r == 255 || g == 255 || b == 255);
                    }
                    (counts, low, high)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("histogram band")).collect()
    });
    let mut histogram = Histogram::empty();
    let (mut low, mut high) = (0usize, 0usize);
    for (counts, part_low, part_high) in parts {
        for i in 0..HISTOGRAM_BINS {
            histogram.r[i] += counts[0][i];
            histogram.g[i] += counts[1][i];
            histogram.b[i] += counts[2][i];
        }
        low += part_low;
        high += part_high;
    }
    // Flag clipping once more than 0.2% of the frame is pinned.
    let limit = (bgra.len() / 4) as f32 * 0.002;
    histogram.clipped_shadows = low as f32 > limit;
    histogram.clipped_highlights = high as f32 > limit;
    histogram
}

/// [`apply`] for a 16-bit RGB photo (export).
pub fn apply16(developed: &super::develop::Developed16, crop: &Crop, warp: &Warp) -> super::develop::Developed16 {
    let (w, h) = (developed.width as f32, developed.height as f32);
    let (ow, oh) = crop.output_size(developed.width, developed.height);
    let rot = crop.angle.to_radians().sin_cos();
    let size = (developed.width as usize, developed.height as usize);
    let src = &developed.rgb;
    let mut out = vec![0u16; ow as usize * oh as usize * 3];
    let (x0, y0) = (crop.left * w, crop.top * h);
    let rows: Vec<Vec<u16>> = super::scope(|scope| {
        let threads = super::cores();
        let band = (oh as usize).div_ceil(threads).max(1);
        let handles: Vec<_> = (0..oh as usize)
            .step_by(band)
            .map(|start| {
                scope.spawn(move || {
                    let mut part = Vec::with_capacity(band * ow as usize * 3);
                    for oy in start..(start + band).min(oh as usize) {
                        let y = y0 + oy as f32 + 0.5;
                        for ox in 0..ow as usize {
                            let v = resample(src, size, 3, (0, 2), warp, rot, x0 + ox as f32 + 0.5, y);
                            part.extend(v.map(|c| (c + 0.5).min(65535.0) as u16));
                        }
                    }
                    part
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("crop band")).collect()
    });
    let mut at = 0;
    for part in rows {
        out[at..at + part.len()].copy_from_slice(&part);
        at += part.len();
    }
    super::develop::Developed16 { width: ow, height: oh, rgb: out }
}

/// Auto straighten: the angle that levels the photo's dominant near-horizontal or near-vertical
/// lines (a horizon, buildings), or `None` when there's no clear one. Looks within ±15°.
pub fn auto_straighten(luma: &[f32], w: usize, h: usize) -> Option<f32> {
    const RANGE: f32 = 15.0;
    const BINS: usize = 301; // 0.1° steps
    // A light blur first: an edge only a pixel or two wide otherwise reads as a staircase.
    let smooth = super::blur(luma, w, h, 2);
    let at = |x: usize, y: usize| smooth[y * w + x];
    // Sobel gradients, and the direction of the edge each runs across, as a tilt from level or
    // plumb.
    let mut edges = Vec::new();
    let mut strongest = 0.0f32;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let gx = (at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1))
                - (at(x - 1, y - 1) + 2.0 * at(x - 1, y) + at(x - 1, y + 1));
            let gy = (at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1))
                - (at(x - 1, y - 1) + 2.0 * at(x, y - 1) + at(x + 1, y - 1));
            let m = gx * gx + gy * gy;
            if m < 0.01 {
                continue;
            }
            let edge = gy.atan2(gx).to_degrees() + 90.0;
            let tilt = (edge + 45.0).rem_euclid(90.0) - 45.0;
            if tilt.abs() <= RANGE {
                strongest = strongest.max(m);
                edges.push((tilt, m));
            }
        }
    }
    // Only strong edges vote: where an edge fades into flat tone the stencil reads it as more
    // level than it is.
    let floor = strongest * 0.25;
    let mut votes = vec![0.0f32; BINS];
    for &(tilt, m) in edges.iter().filter(|e| e.1 >= floor) {
        votes[(((tilt + RANGE) * 10.0).round() as usize).min(BINS - 1)] += m;
    }
    let total: f32 = votes.iter().sum();
    if total <= 0.0 {
        return None;
    }
    // Smooth over ±0.3°, take the strongest direction, then refine it with the weighted mean
    // of the votes within a degree of it.
    let smoothed: Vec<f32> = (0..BINS)
        .map(|i| (i.saturating_sub(3)..(i + 4).min(BINS)).map(|j| votes[j]).sum())
        .collect();
    let (best, &peak) = smoothed.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let mean = smoothed.iter().sum::<f32>() / BINS as f32;
    if peak < mean * 4.0 {
        return None;
    }
    let window = best.saturating_sub(10)..(best + 11).min(BINS);
    let weight: f32 = votes[window.clone()].iter().sum();
    let tilt = window.map(|i| (i as f32 / 10.0 - RANGE) * votes[i]).sum::<f32>() / weight.max(1e-6);
    // An edge tilted clockwise (down to the right) is levelled by turning anticlockwise.
    Some(-tilt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn developed(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Developed {
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                bgra.extend_from_slice(&[v, v, v, 255]);
            }
        }
        Developed { width: w, height: h, bgra, histogram: Histogram::empty() }
    }

    #[test]
    fn an_upright_crop_cuts_exactly() {
        let d = developed(100, 50, |x, y| (x + y) as u8);
        let crop = Crop { left: 0.2, top: 0.2, right: 0.6, bottom: 0.8, angle: 0.0 };
        let out = apply(&d, &crop, &Warp::plain(100.0, 50.0));
        assert_eq!((out.width, out.height), (40, 30));
        // Output (0, 0) is photo pixel (20, 10).
        assert_eq!(out.bgra[0], 30);
        assert_eq!(out.histogram.r.iter().sum::<u32>(), 40 * 30);
    }

    /// The photo ends in a fall a pixel wide, not at a line: all of it on the photo, half of
    /// it half a pixel out, nothing a pixel out, and nowhere two places a little apart further
    /// apart in value than that fall makes them. (At a line, a rounding error in where a pixel
    /// comes from is the whole of the edge's colour.)
    #[test]
    fn the_photo_ends_in_a_fall_not_a_step() {
        let (w, h) = (8usize, 6usize);
        let white = vec![255u8; w * h];
        let at = |x: f32, y: f32| sample(&white, w, h, 1, 0, x, y).unwrap_or(0.0);
        assert_eq!((at(0.0, 3.0), at(4.3, 0.0), at(8.0, 6.0)), (255.0, 255.0, 255.0));
        assert_eq!((at(-0.5, 3.0), at(4.3, 6.5), at(8.5, -0.5)), (127.5, 127.5, 63.75));
        assert_eq!((sample(&white, w, h, 1, 0, -1.0, 3.0), sample(&white, w, h, 1, 0, 4.3, 7.0)), (None, None));
        // Across each edge and through a corner, a 64th of a pixel at a time.
        let step = 1.0 / 64.0;
        for (from, by) in [((-2.0, 3.3), (step, 0.0)), ((4.3, -2.0), (0.0, step)), ((-2.0, -2.0), (step, step)), ((10.0, 3.0), (-step, step / 3.0))] {
            let mut before = at(from.0, from.1);
            for i in 1..=(12 * 64) {
                let now = at(from.0 + by.0 * i as f32, from.1 + by.1 * i as f32);
                assert!((now - before).abs() <= 255.0 * 2.0 * step + 1e-3, "a step of {} at {i} from {from:?}", now - before);
                before = now;
            }
        }
    }

    #[test]
    fn a_turned_crop_is_kept_off_the_empty_corners() {
        let warp = Warp::plain(3000.0, 2000.0);
        let turned = Crop { angle: 5.0, ..Crop::default() };
        assert!(!turned.is_inside(&warp));
        let fitted = turned.fit(&warp);
        assert!(fitted.is_inside(&warp));
        // As large as it can be: a little bigger no longer fits.
        let grown = Crop {
            left: fitted.left - 0.002,
            right: fitted.right + 0.002,
            top: fitted.top - 0.002,
            bottom: fitted.bottom + 0.002,
            ..fitted
        };
        assert!(!grown.is_inside(&warp));
        // And nothing black survives into the output.
        let d = developed(300, 200, |_, _| 200);
        let small = Warp::plain(300.0, 200.0);
        let out = apply(&d, &Crop::largest(1.5, 5.0, &small), &small);
        assert!(out.bgra.chunks_exact(4).all(|p| p[0] >= 190), "an empty corner showed");
    }

    #[test]
    fn aspect_and_swap() {
        let (w, h) = (6000.0, 4000.0);
        let warp = Warp::plain(w, h);
        let square = Crop::default().with_aspect(1.0, &warp);
        assert!((square.aspect(w, h) - 1.0).abs() < 1e-3);
        let tall = Crop::largest(1.5, 0.0, &warp).swapped(&warp);
        assert!((tall.aspect(w, h) - 2.0 / 3.0).abs() < 1e-3, "{}", tall.aspect(w, h));
        assert!(tall.is_inside(&warp));
    }

    #[test]
    fn vignette_frame_follows_the_crop() {
        let crop = Crop { left: 0.5, top: 0.0, right: 1.0, bottom: 1.0, angle: 0.0 };
        let warp = Warp::plain(200.0, 100.0);
        let f = crop.frame(&warp);
        // The crop's centre is (150, 50): its own centre, and its right edge is +1.
        assert_eq!(f.at(150.0, 50.0), (0.0, 0.0));
        assert_eq!(f.at(200.0, 50.0), (1.0, 0.0));
    }

    /// A horizon tilted by a few degrees reads as that tilt, and turning by the answer levels it.
    #[test]
    fn auto_straighten_finds_a_tilted_horizon() {
        for (tilt, softness) in [(-4.0f32, 6.0f32), (2.5, 6.0), (-4.0, 2.0), (1.0, 3.0)] {
            let (w, h) = (400usize, 300usize);
            let slope = tilt.to_radians().tan();
            // Bright sky over dark ground, the boundary tilted by `tilt` (clockwise positive).
            let luma: Vec<f32> = (0..w * h)
                .map(|i| {
                    let (x, y) = ((i % w) as f32, (i / w) as f32);
                    let horizon = h as f32 / 2.0 + (x - w as f32 / 2.0) * slope;
                    // A soft edge, as a lens draws one (a hard step reads as a staircase).
                    let t = ((horizon - y) / softness + 0.5).clamp(0.0, 1.0);
                    0.2 + 0.65 * t
                })
                .collect();
            let angle = auto_straighten(&luma, w, h).expect("a clear horizon");
            assert!((angle + tilt).abs() < 0.3, "tilt {tilt}: got {angle}");
        }
        // Noise has no dominant line.
        let noise: Vec<f32> = (0..200 * 200).map(|i| ((i * 7919 % 101) as f32) / 100.0).collect();
        let _ = auto_straighten(&noise, 200, 200);
    }

    // ------------------------------------------------------------ lens corrections and transform

    use crate::imaging::lens::UprightMode;
    use crate::imaging::{DEFAULT_WHITE, Prepared, SourceImage, develop};
    use std::sync::Arc;

    /// A facade: pale wall, rows of dark windows, and two dark pilasters the full height at
    /// x = ±0.35 (in half-diagonals from the centre). Soft-edged, as a lens draws.
    fn facade(x: f32, y: f32) -> f32 {
        let soft = |d: f32| ((d / 0.004).clamp(-1.0, 1.0) + 1.0) / 2.0;
        let band = |v: f32, period: f32, lo: f32, hi: f32| {
            let t = (v / period).rem_euclid(1.0);
            soft((t - lo) * period) * soft((hi - t) * period)
        };
        let window = band(x, 0.14, 0.25, 0.75) * band(y, 0.16, 0.3, 0.7);
        let pilaster = soft(0.012 - (x.abs() - 0.35).abs());
        // The pilasters are darker than the windows, so they can be told apart.
        0.78 - (0.5 * window).max(0.68 * pilaster)
    }

    /// The facade as a camera saw it whose view `shot` puts right, as a grey source photo.
    fn photographed(w: u32, h: u32, shot: Option<Rectify>, bend: Option<[f32; 5]>) -> SourceImage {
        let norm = ((w * w + h * h) as f32).sqrt() / 2.0;
        let matrix = shot.map(|shot| shot.matrix());
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for py in 0..h {
            for px in 0..w {
                let (mut x, mut y) = ((px as f32 + 0.5 - w as f32 / 2.0) / norm, (py as f32 + 0.5 - h as f32 / 2.0) / norm);
                if let Some(c) = &bend {
                    // The photo's point at radius rd shows what belongs at ru, with rd = ru·P(ru).
                    let rd = (x * x + y * y).sqrt();
                    let mut ru = rd;
                    for _ in 0..12 {
                        ru = rd / poly(c, ru);
                    }
                    let k = if rd > 0.0 { ru / rd } else { 1.0 };
                    (x, y) = (x * k, y * k);
                }
                if let Some(matrix) = &matrix {
                    (x, y) = perspective::apply(matrix, x, y);
                }
                let v = (facade(x, y) * 255.0 + 0.5) as u8;
                rgb.extend([v, v, v]);
            }
        }
        SourceImage { width: w, height: h, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }
    }

    /// Where the darkest stretch of a developed row lies between two columns: a pilaster's middle.
    fn dark_centre(d: &Developed, row: u32, from: u32, to: u32) -> f32 {
        let (mut weight, mut sum) = (0.0f32, 0.0f32);
        for x in from..to {
            let dark = (100.0 - d.bgra[((row * d.width + x) * 4 + 1) as usize] as f32).max(0.0);
            weight += dark;
            sum += dark * (x as f32 + 0.5);
        }
        sum / weight.max(1e-6)
    }

    /// How far from plumb the right-hand pilaster stands in a developed photo, in degrees,
    /// measured between rows clear of the windows' rows of the same darkness.
    fn lean(d: &Developed) -> f32 {
        let (top, bottom) = (d.height / 10, d.height * 9 / 10);
        let (from, to) = (d.width * 3 / 5, d.width * 41 / 50);
        let (a, b) = (dark_centre(d, top, from, to), dark_centre(d, bottom, from, to));
        ((a - b) / (bottom - top) as f32).atan().to_degrees()
    }

    /// The backlog's check: a building photographed looking up is made vertical by Upright
    /// Vertical, and with Constrain Crop the crop keeps to what the correction leaves.
    #[test]
    fn upright_vertical_stands_a_building_up_and_the_crop_keeps_to_the_photo() {
        let shot = Rectify { pitch: 12.0, yaw: 0.0, roll: 1.5, focal: 1.1 };
        let source = photographed(900, 600, Some(shot), None);
        let prepared = Prepared::new(Arc::new(source));
        let before = develop(&prepared, &Settings::default(), DEFAULT_WHITE);
        assert!(lean(&before).abs() > 2.0, "the pilaster leans as shot: {}°", lean(&before));

        let found = perspective::upright(perspective::Mode::Vertical, &prepared.luma, 900, 600, Some(1.1)).expect("a building has lines");
        let mut settings = Settings::default();
        settings.transform.upright = UprightMode::Vertical;
        settings.transform.rectify = found;
        let upright = develop(&prepared, &settings, DEFAULT_WHITE);
        assert_eq!((upright.width, upright.height), (900, 600));
        assert!(lean(&upright).abs() < 0.5, "the pilaster stands within half a degree: {}°", lean(&upright));
        // Standing it up leaves the canvas empty at the sides, black, and a crop may take it in.
        let empty = |d: &Developed| d.bgra.chunks_exact(4).filter(|p| p[1] < 20).count();
        assert!(empty(&upright) > 2000, "{} empty pixels", empty(&upright));
        let warp = prepared.warp(&settings);
        assert!(Crop::default().is_inside(&warp), "unconstrained, the whole canvas is a crop");

        // Constrain Crop: the same crop is pulled in until none of it is empty.
        settings.transform.constrain = true;
        let warp = prepared.warp(&settings);
        assert!(!Crop::default().is_inside(&warp));
        settings.crop = Crop::default().fit(&warp);
        assert!(settings.crop.is_inside(&warp) && settings.crop.width() < 0.97 && settings.crop.width() > 0.5, "{:?}", settings.crop);
        let constrained = develop(&prepared, &settings, DEFAULT_WHITE);
        assert_eq!(empty(&constrained), 0, "nothing empty is left in the crop");
        assert!(lean(&constrained).abs() < 0.5);
        // As large as fits: a little more on every side takes in empty canvas again.
        let c = settings.crop;
        let grown = Crop { left: c.left - 0.01, right: c.right + 0.01, top: c.top - 0.01, bottom: c.bottom + 0.01, ..c };
        assert!(!grown.is_inside(&warp));
        // The panel's switch puts the photo back as shot.
        settings.transform.on = false;
        settings.crop = Crop::default();
        assert_eq!(develop(&prepared, &settings, DEFAULT_WHITE).bgra, before.bgra);
        // The 16-bit export stands it up too.
        settings.transform.on = true;
        let deep = crate::imaging::develop16(&prepared, &settings, DEFAULT_WHITE);
        let pixel = (300 * 900 + 450) * 3;
        let same = develop(&prepared, &settings, DEFAULT_WHITE);
        assert!((deep.rgb[pixel + 1] as f32 / 257.0 - same.bgra[(300 * 900 + 450) * 4 + 1] as f32).abs() <= 1.5);
    }

    /// A profile's distortion straightens a facade a lens bowed, fills the frame, and its
    /// amount scales it; the manual slider bends the same way by hand.
    #[test]
    fn distortion_is_undone_and_the_frame_stays_full() {
        // Barrel distortion: points are drawn nearer the centre the further out they are.
        let barrel = [1.02, 0.0, -0.07, 0.0, 0.0];
        let source = photographed(900, 600, None, Some(barrel));
        let prepared = Prepared::new(Arc::new(source));
        let bowed = develop(&prepared, &Settings::default(), DEFAULT_WHITE);
        // The pilaster bows: its middle sits further out than its ends.
        let bow = |d: &Developed| {
            let (from, to) = (d.width * 3 / 5, d.width * 41 / 50);
            let ends = (dark_centre(d, d.height / 12, from, to) + dark_centre(d, d.height * 11 / 12, from, to)) / 2.0;
            dark_centre(d, d.height / 2, from, to) - ends
        };
        assert!(bow(&bowed) > 2.0, "bowed by {} px", bow(&bowed));
        let correction = Correction { distortion: Some(barrel), ..Correction::default() };
        let mut settings = Settings::default();
        settings.lens.profile = true;
        let warp = Warp::new(&settings, Some(&correction), None, 900.0, 600.0);
        let straight = apply(&bowed, &Crop::default(), &warp);
        assert!(bow(&straight).abs() < 0.4, "straight to within {} px", bow(&straight));
        assert!(straight.bgra.chunks_exact(4).all(|p| p[1] > 20), "the frame is full");
        // Half the amount leaves half the bow; the panel's switch all of it.
        settings.set(Param::LensProfileDistortion, 50.0);
        let half = apply(&bowed, &Crop::default(), &Warp::new(&settings, Some(&correction), None, 900.0, 600.0));
        assert!(bow(&half) > bow(&bowed) * 0.3 && bow(&half) < bow(&bowed) * 0.7, "{} of {}", bow(&half), bow(&bowed));
        settings.lens.on = false;
        assert!(Warp::new(&settings, Some(&correction), None, 900.0, 600.0).is_plain());
        // By hand: positive Distortion straightens the same bow, negative makes it worse.
        let mut manual = Settings::default();
        manual.set(Param::LensDistortion, 30.0);
        let by_hand = apply(&bowed, &Crop::default(), &Warp::new(&manual, None, None, 900.0, 600.0));
        assert!(bow(&by_hand) < bow(&bowed) * 0.6, "{} against {}", bow(&by_hand), bow(&bowed));
        manual.set(Param::LensDistortion, -30.0);
        let worse = apply(&bowed, &Crop::default(), &Warp::new(&manual, None, None, 900.0, 600.0));
        assert!(bow(&worse) > bow(&bowed) * 1.3);
        // A correction the other way (pincushion) pulls the edges in: it is enlarged to fill.
        let pincushion = Correction { distortion: Some([0.97, 0.0, 0.08, 0.0, 0.0]), ..Correction::default() };
        let mut settings = Settings::default();
        settings.lens.profile = true;
        let filled = apply(&bowed, &Crop::default(), &Warp::new(&settings, Some(&pincushion), None, 900.0, 600.0));
        assert!(filled.bgra.chunks_exact(4).all(|p| p[1] > 20), "no empty edge");
    }

    /// Every step of the warp can be walked back: a canvas point's place on the photo leads
    /// back to the canvas point, and the guides' coordinates likewise.
    #[test]
    fn the_warp_inverts_through_every_step() {
        let mut settings = Settings::default().with(&[
            (Param::LensDistortion, 25.0),
            (Param::PerspVertical, -30.0),
            (Param::PerspHorizontal, 12.0),
            (Param::PerspRotate, 2.5),
            (Param::PerspAspect, 20.0),
            (Param::PerspScale, 90.0),
            (Param::PerspX, 8.0),
            (Param::PerspY, -5.0),
        ]);
        settings.lens.profile = true;
        settings.transform.upright = UprightMode::Full;
        settings.transform.rectify = Rectify { pitch: 6.0, yaw: -4.0, roll: 1.0, focal: 1.4 };
        let correction = Correction { distortion: Some([1.01, 0.02, -0.05, 0.01, 0.0]), ..Correction::default() };
        let warp = Warp::new(&settings, Some(&correction), None, 3000.0, 2000.0);
        assert!(!warp.is_plain());
        for (x, y) in [(1500.0, 1000.0), (200.0, 300.0), (2700.0, 1800.0), (2900.0, 150.0), (1000.0, 1900.0)] {
            let (px, py) = warp.to_photo_at(x, y, 3.0);
            let (bx, by) = warp.to_canvas(px, py, 3.0);
            assert!((bx - x).abs() < 0.3 && (by - y).abs() < 0.3, "({x}, {y}) came back as ({bx}, {by})");
            let (gx, gy) = warp.canvas_to_guide(x, y, 3.0);
            let (cx, cy) = warp.guide_to_canvas(gx, gy, 3.0);
            assert!((cx - x).abs() < 0.05 && (cy - y).abs() < 0.05);
        }
        // The same warp on a preview a quarter the size puts the same point in the same place.
        let small = Warp::new(&settings, Some(&correction), None, 750.0, 500.0);
        let (a, b) = (warp.to_photo_at(2000.0, 600.0, 0.0), small.to_photo_at(500.0, 150.0, 0.0));
        assert!((a.0 / 4.0 - b.0).abs() < 0.01 && (a.1 / 4.0 - b.1).abs() < 0.01);
        // At rest, nothing moves.
        assert!(Warp::new(&Settings::default(), Some(&correction), None, 3000.0, 2000.0).is_plain());
    }

    /// The Transform sliders do what their names say, with Lightroom's signs.
    #[test]
    fn the_manual_transform_moves_the_photo_as_named() {
        let at = |settings: &Settings, x: f32, y: f32| Warp::new(settings, None, None, 600.0, 400.0).to_canvas(x, y, 0.0);
        let set = |param: Param, value: f32| Settings::default().with(&[(param, value)]);
        // Scale about the centre.
        let (x, y) = at(&set(Param::PerspScale, 50.0), 600.0, 400.0);
        assert!((x - 450.0).abs() < 0.5 && (y - 300.0).abs() < 0.5, "({x}, {y})");
        // Offsets: +100 is half the photo's width to the right, or half its height down.
        let (x, y) = at(&set(Param::PerspX, 50.0), 300.0, 200.0);
        assert!((x - 450.0).abs() < 0.5 && (y - 200.0).abs() < 0.5, "({x}, {y})");
        let (_, y) = at(&set(Param::PerspY, -50.0), 300.0, 200.0);
        assert!((y - 100.0).abs() < 0.5);
        // Rotate clockwise: the right-hand middle goes down.
        let (_, y) = at(&set(Param::PerspRotate, 5.0), 600.0, 200.0);
        assert!(y > 220.0, "{y}");
        // Aspect: positive is taller and narrower.
        let (x, y) = at(&set(Param::PerspAspect, 100.0), 600.0, 400.0);
        assert!(x < 590.0 && y > 410.0, "({x}, {y})");
        // Vertical: negative is for a camera that looked up, so the top is spread out.
        let top = |settings: &Settings| at(settings, 500.0, 20.0).0 - at(settings, 100.0, 20.0).0;
        let bottom = |settings: &Settings| at(settings, 500.0, 380.0).0 - at(settings, 100.0, 380.0).0;
        let up = set(Param::PerspVertical, -40.0);
        assert!(top(&up) > 420.0 && bottom(&up) < 390.0, "top {} bottom {}", top(&up), bottom(&up));
        // Horizontal: negative spreads the right-hand side out.
        let right = |settings: &Settings| at(settings, 580.0, 350.0).1 - at(settings, 580.0, 50.0).1;
        let left = |settings: &Settings| at(settings, 20.0, 350.0).1 - at(settings, 20.0, 50.0).1;
        let turned = set(Param::PerspHorizontal, -40.0);
        assert!(right(&turned) > 315.0 && left(&turned) < 290.0, "right {} left {}", right(&turned), left(&turned));
        // The middle stays in the middle through a tilt.
        let (x, y) = at(&up, 300.0, 200.0);
        assert!((x - 300.0).abs() < 0.5 && (y - 200.0).abs() < 0.5);
    }

    /// Chromatic aberration: red and blue come back over green.
    #[test]
    fn fringes_are_closed_up() {
        let (w, h) = (600u32, 400u32);
        let (red, blue) = (1.004f32, 0.997f32);
        let scene = |x: f32, y: f32| facade((x - 300.0) / 360.0, (y - 200.0) / 360.0);
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 + 0.5 - 300.0, y as f32 + 0.5 - 200.0);
                let at = |k: f32| (scene(300.0 + dx / k, 200.0 + dy / k) * 255.0 + 0.5) as u8;
                bgra.extend([at(blue), at(1.0), at(red), 255]);
            }
        }
        let fringed = Developed { width: w, height: h, bgra, histogram: Histogram::empty() };
        let colour = |d: &Developed| {
            d.bgra.chunks_exact(4).map(|p| (p[2] as i32 - p[1] as i32).abs() + (p[0] as i32 - p[1] as i32).abs()).sum::<i32>() as f32
                / (d.width * d.height) as f32
        };
        let mut settings = Settings::default();
        settings.lens.remove_ca = true;
        let measured = Some([[red, 0.0, 0.0, 0.0, 0.0], [blue, 0.0, 0.0, 0.0, 0.0]]);
        let warp = Warp::new(&settings, None, measured, w as f32, h as f32);
        assert!(!warp.is_plain());
        let closed = apply(&fringed, &Crop::default(), &warp);
        // (Not to nothing: moving red and blue softens them a little against green.)
        assert!(colour(&closed) < colour(&fringed) * 0.4, "{} of {}", colour(&closed), colour(&fringed));
        // Unticked, nothing moves.
        settings.lens.remove_ca = false;
        assert!(Warp::new(&settings, None, measured, w as f32, h as f32).is_plain());
    }

    #[test]
    fn canvas_and_photo_coordinates_invert() {
        let warp = Warp::plain(300.0, 200.0);
        let (x, y) = warp.to_canvas(120.0, 40.0, 7.0);
        let back = warp.to_photo_at(x, y, 7.0);
        assert!((back.0 - 120.0).abs() < 1e-3 && (back.1 - 40.0).abs() < 1e-3);
    }
}
