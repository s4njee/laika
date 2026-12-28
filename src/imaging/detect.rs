//! Finding things in photos for masks (L27) and the catalog People index (W22).
//!
//! The mask tools find the subject, the sky, the background, people
//! and their parts, and an object in a box. Each answer is a coverage map of the photo.
//!
//! Where macOS ships a model for the job, it is asked through the Vision framework, with the
//! photo's own pixels so the map lines up with them: the subject and the background
//! (`VNGenerateForegroundInstanceMaskRequest`), a whole person
//! (`VNGeneratePersonSegmentationRequest` at its accurate level), and the face, eyes and lips
//! (`VNDetectFaceLandmarksRequest`, its outlines filled in). Nothing is downloaded and
//! nothing leaves the Mac. Vision's classes are looked up when they are first wanted, so a
//! Mac without one says so through [`supported`] instead of failing to start.
//!
//! The rest is worked out here from the pixels, and is an approximation:
//!
//! - **Sky.** macOS has no public model for it, so this is a classical detector, worked out
//!   at about 512 pixels. Each pixel is judged for sky by its colour, its smoothness and its
//!   height in the frame. What is surely sky (smooth and sky-coloured from the top of the
//!   frame down to the first edge) and surely ground (under the first solid run of what
//!   can't be sky) give the photo's own colours for each. Under a sharp drop in brightness,
//!   only the sky's own colours still count as sky. A skyline is then drawn across the
//!   photo where all of that turns over, along the photo's edges, and the mask is snapped
//!   to those edges at the map's size. It knows nothing of what things are. The sky has to
//!   reach the top of the frame, and each column has one skyline: sky under a roof or an
//!   arch, or seen through the twigs of a bare tree, is missed. Still water, mist, snow or a
//!   pale wall that reaches the top of the frame passes for sky; a dark bank of cloud lying
//!   on the horizon is taken for land, and a far ridge fading into haze for sky; where a
//!   horizon is lost in haze a strip of sea may come with the sky.
//! - **Skin and hair.** Skin is the part of a person coloured like their own face; hair is
//!   the part around and above the face coloured like what lies just over the forehead. Both
//!   are colour rules, not models: clothes the colour of skin count as skin, a hat counts as
//!   hair, fair hair close to the skin's colour is split badly, and a bald head has no hair
//!   to find but its crown may be offered as hair all the same.
//! - **The face's outline.** Vision marks the jaw from temple to temple; the forehead is
//!   closed over with an arc in the face's proportions, which a fringe or a hat does not move.
//! - **An object in a box.** Vision's subjects are tried first, in the whole photo and then
//!   in the box alone. Only when it sees nothing there is the box cut out by colour (inside
//!   the box against a band around it), which is the weaker way: it needs the thing to
//!   differ in colour from its surroundings.
//! - **Depth** is only read ([`depth_in`]), never guessed: a file has it or it doesn't.

use std::path::Path;

use super::SourceImage;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use super::face_index::{DIMENSIONS, PeopleDetector};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use super::image_index::{IMAGE_DIMENSIONS, ImageDescriptor, ImageEncoder};

/// The long edge of a coverage map. The same as a brush's map, so every mask of a photo is
/// equally fine.
pub const MAP_EDGE: u32 = 1024;
/// Cutouts keep the scaled Vision matte at the size of the detector input.
pub(crate) const CUTOUT_EDGE: u32 = 3072;

/// A part of a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// All of them.
    Whole,
    Face,
    /// Bare skin: the face and whatever else shows.
    Skin,
    Hair,
    Eyes,
    Lips,
}

impl Part {
    pub const ALL: [Part; 6] = [Part::Whole, Part::Face, Part::Skin, Part::Hair, Part::Eyes, Part::Lips];

    pub fn id(self) -> &'static str {
        match self {
            Part::Whole => "whole",
            Part::Face => "face",
            Part::Skin => "skin",
            Part::Hair => "hair",
            Part::Eyes => "eyes",
            Part::Lips => "lips",
        }
    }

    pub fn from_id(id: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Part::Whole => "Whole person",
            Part::Face => "Face",
            Part::Skin => "Skin",
            Part::Hair => "Hair",
            Part::Eyes => "Eyes",
            Part::Lips => "Lips",
        }
    }
}

/// What to find in a photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detect {
    /// What the photo is of: the people, animals or things that stand out.
    Subject,
    /// The higher-resolution subject component that defines a cutout.
    CutoutSubject,
    Sky,
    /// Everything that isn't the subject.
    Background,
    /// The people in the photo, or one part of them.
    Person(Part),
    /// The thing inside a box drawn on the photo: left, top, right, bottom, as fractions of
    /// the source image.
    Object { rect: [f32; 4] },
}

impl Detect {
    /// A stable name for what is asked for, for caches and for the catalog.
    pub fn key(&self) -> String {
        match self {
            Detect::Subject => "subject".into(),
            Detect::CutoutSubject => "cutout-subject".into(),
            Detect::Sky => "sky".into(),
            Detect::Background => "background".into(),
            Detect::Person(part) => format!("person-{}", part.id()),
            Detect::Object { rect } => {
                // To a ten-thousandth of the photo: finer would be no other object.
                let q = rect.map(|v| (v.clamp(0.0, 1.0) * 10_000.0).round() as u32);
                format!("object-{}-{}-{}-{}", q[0], q[1], q[2], q[3])
            }
        }
    }

    /// The inverse of [`Detect::key`].
    pub fn from_key(key: &str) -> Option<Detect> {
        match key {
            "subject" => Some(Detect::Subject),
            "cutout-subject" => Some(Detect::CutoutSubject),
            "sky" => Some(Detect::Sky),
            "background" => Some(Detect::Background),
            _ => {
                if let Some(part) = key.strip_prefix("person-") {
                    return Part::from_id(part).map(Detect::Person);
                }
                let mut numbers = key.strip_prefix("object-")?.split('-').map(|n| n.parse::<u32>().ok());
                let mut rect = [0.0f32; 4];
                for value in &mut rect {
                    *value = numbers.next()?? as f32 / 10_000.0;
                }
                numbers.next().is_none().then_some(Detect::Object { rect })
            }
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Detect::Subject => "Subject",
            Detect::CutoutSubject => "Cutout subject",
            Detect::Sky => "Sky",
            Detect::Background => "Background",
            Detect::Person(Part::Whole) => "People",
            Detect::Person(Part::Face) => "Face",
            Detect::Person(Part::Skin) => "Skin",
            Detect::Person(Part::Hair) => "Hair",
            Detect::Person(Part::Eyes) => "Eyes",
            Detect::Person(Part::Lips) => "Lips",
            Detect::Object { .. } => "Object",
        }
    }
}

/// Where something is in a photo: 0 is none of it, 255 all of it. Rows run from the top;
/// the map has the source image's shape, with its long edge at most [`MAP_EDGE`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

const NO_SUBJECT: &str = "No subject was found in this photo";
const NO_PERSON: &str = "No person was found in this photo";
const NO_FACE: &str = "No face was found in this photo";
const NO_SKY: &str = "No sky was found in this photo";
const NO_OBJECT: &str = "Nothing stands out in that box";

/// Less of the photo than this is not worth a mask: a speck, or nothing at all.
const LEAST_COVER: f32 = 0.002;

/// Whether the system has the frameworks needed to find `what`.
pub(crate) fn empty_region(reason: &str) -> bool {
    matches!(reason, NO_SKY | NO_SUBJECT)
}

pub fn supported(what: &Detect) -> bool {
    match what {
        // Worked out here from the pixels (an object, when Vision is missing or sees nothing).
        Detect::Sky | Detect::Object { .. } => true,
        Detect::Subject | Detect::CutoutSubject | Detect::Background => vision::finds_subjects(),
        Detect::Person(Part::Whole) => vision::finds_people(),
        Detect::Person(_) => vision::finds_people() && vision::finds_faces(),
    }
}

/// Find `what` in `source`. An `Err` is a sentence for the person: nothing was found, or
/// the system can't look for it.
pub fn detect(what: &Detect, source: &SourceImage) -> Result<Map, String> {
    let (w, h) = (source.width as usize, source.height as usize);
    if w == 0 || h == 0 || source.rgb.len() != w * h * 3 {
        return Err("This photo has no pixels to look at".into());
    }
    if !supported(what) {
        return Err(format!("Automatic {} masking is unavailable on this device. Use a brush or gradient to mask the area.", what.label().to_lowercase()));
    }
    let (mw, mh) = map_size(w, h);
    let at_map_size = |plane: Plane| plane.resized(mw, mh);
    let plane = match *what {
        Detect::Sky => sky::find(&Picture::of(source, mw, mh))?,
        Detect::Subject => at_map_size(vision::subject(&source.rgb, w, h)?.ok_or(NO_SUBJECT)?),
        Detect::CutoutSubject => {
            let matte = vision::subject(&source.rgb, w, h)?.ok_or(NO_SUBJECT)?;
            let scale = (CUTOUT_EDGE as f32 / w.max(h) as f32).min(1.0);
            matte.resized((w as f32 * scale).round().max(1.0) as usize, (h as f32 * scale).round().max(1.0) as usize)
        }
        Detect::Background => {
            let mut subject = at_map_size(vision::subject(&source.rgb, w, h)?.ok_or(NO_SUBJECT)?);
            subject.v.iter_mut().for_each(|v| *v = 1.0 - *v);
            subject
        }
        Detect::Object { rect } => object(source, rect, mw, mh)?,
        Detect::Person(part) => {
            let (person, faces) = vision::people(&source.rgb, w, h, part != Part::Whole, (mw, mh))?;
            let person = at_map_size(person);
            // A face Vision marks where its people model saw nobody still has its parts.
            if person.cover() < LEAST_COVER && faces.is_empty() {
                return Err(NO_PERSON.into());
            }
            match part {
                Part::Whole => person,
                _ => people::part(part, &Picture::of(source, mw, mh), &person, &faces)?,
            }
        }
    };
    if plane.cover() < LEAST_COVER {
        return Err(match what {
            Detect::Sky => NO_SKY,
            Detect::Subject | Detect::CutoutSubject | Detect::Background => NO_SUBJECT,
            Detect::Object { .. } => NO_OBJECT,
            Detect::Person(Part::Whole) => NO_PERSON,
            Detect::Person(Part::Hair) => "No hair was found in this photo",
            Detect::Person(_) => NO_FACE,
        }
        .into());
    }
    Ok(plane.into_map())
}

/// The depth map a photo's file carries (a Portrait-mode HEIC, say), oriented as the photo:
/// 0 is nearest, 255 farthest. `None` when the file has none.
pub fn depth_in(path: &Path) -> Option<Map> {
    stored::depth(path)
}

/// The thing in a box: Vision's subjects that lie in it, or failing those what Vision makes
/// of the box alone, or failing that the box cut out by colour.
fn object(source: &SourceImage, rect: [f32; 4], mw: usize, mh: usize) -> Result<Plane, String> {
    let (w, h) = (source.width as usize, source.height as usize);
    let rect = tidy_rect(rect).ok_or("That box is empty")?;
    let mut overlapping = None;
    if vision::finds_subjects() {
        match vision::subject_in(&source.rgb, w, h, rect)? {
            vision::InBox::Inside(plane) => return Ok(plane.resized(mw, mh)),
            vision::InBox::Across(plane) => overlapping = Some(plane),
            vision::InBox::Nothing => {}
        }
        // Looked at on its own, with a margin, what the box holds is the subject.
        let (x0, y0, x1, y1) = grown(rect, 0.2, w, h);
        let (cw, ch) = (x1 - x0, y1 - y0);
        if cw >= 16 && ch >= 16 && (cw < w || ch < h) {
            let mut crop = Vec::with_capacity(cw * ch * 3);
            for y in y0..y1 {
                crop.extend_from_slice(&source.rgb[(y * w + x0) * 3..(y * w + x1) * 3]);
            }
            let inner = [
                (rect[0] * w as f32 - x0 as f32) / cw as f32,
                (rect[1] * h as f32 - y0 as f32) / ch as f32,
                (rect[2] * w as f32 - x0 as f32) / cw as f32,
                (rect[3] * h as f32 - y0 as f32) / ch as f32,
            ];
            if let vision::InBox::Inside(found) = vision::subject_in(&crop, cw, ch, inner)? {
                // Back into the photo, at map size.
                let scale = (mw as f32 / w as f32, mh as f32 / h as f32);
                let (px0, py0) = ((x0 as f32 * scale.0).round() as usize, (y0 as f32 * scale.1).round() as usize);
                let (pw, ph) = (((cw as f32 * scale.0).round() as usize).clamp(1, mw - px0.min(mw - 1)), ((ch as f32 * scale.1).round() as usize).clamp(1, mh - py0.min(mh - 1)));
                let small = found.resized(pw, ph);
                let mut plane = Plane::new(mw, mh);
                for y in 0..ph.min(mh.saturating_sub(py0)) {
                    for x in 0..pw.min(mw.saturating_sub(px0)) {
                        plane.v[(py0 + y) * mw + px0 + x] = small.v[y * pw + x];
                    }
                }
                return Ok(plane);
            }
        }
    }
    if let Some(across) = overlapping {
        // A subject that spills out of the box: the part of it in the box.
        let mut plane = across.resized(mw, mh);
        let soft = soft_box(rect, mw, mh);
        plane.v.iter_mut().zip(&soft.v).for_each(|(v, inside)| *v *= inside);
        if plane.cover() >= LEAST_COVER {
            return Ok(plane);
        }
    }
    cut::object(&Picture::of(source, mw, mh), rect).ok_or_else(|| NO_OBJECT.into())
}

/// A box with its corners in order and inside the photo, or `None` if it has no area.
fn tidy_rect(rect: [f32; 4]) -> Option<[f32; 4]> {
    if rect.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let (l, r) = (rect[0].min(rect[2]).clamp(0.0, 1.0), rect[0].max(rect[2]).clamp(0.0, 1.0));
    let (t, b) = (rect[1].min(rect[3]).clamp(0.0, 1.0), rect[1].max(rect[3]).clamp(0.0, 1.0));
    (r - l > 1e-4 && b - t > 1e-4).then_some([l, t, r, b])
}

/// The pixels of a `w` × `h` image a box covers once it is grown by `by` of its size on
/// every side: left, top, right, bottom, the last two exclusive.
fn grown(rect: [f32; 4], by: f32, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let (bw, bh) = ((rect[2] - rect[0]) * by, (rect[3] - rect[1]) * by);
    let x0 = (((rect[0] - bw) * w as f32).floor().max(0.0) as usize).min(w - 1);
    let y0 = (((rect[1] - bh) * h as f32).floor().max(0.0) as usize).min(h - 1);
    let x1 = (((rect[2] + bw) * w as f32).ceil() as usize).clamp(x0 + 1, w);
    let y1 = (((rect[3] + bh) * h as f32).ceil() as usize).clamp(y0 + 1, h);
    (x0, y0, x1, y1)
}

/// A box as a map: 1 inside, falling to 0 over a few pixels at its sides.
fn soft_box(rect: [f32; 4], w: usize, h: usize) -> Plane {
    let mut plane = Plane::new(w, h);
    let soft = (w.max(h) as f32 / 200.0).max(1.0);
    let (l, t, r, b) = (rect[0] * w as f32, rect[1] * h as f32, rect[2] * w as f32, rect[3] * h as f32);
    for y in 0..h {
        let fy = y as f32 + 0.5;
        let inside_y = ((fy - t).min(b - fy) / soft + 0.5).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = x as f32 + 0.5;
            plane.v[y * w + x] = inside_y * ((fx - l).min(r - fx) / soft + 0.5).clamp(0.0, 1.0);
        }
    }
    plane
}

// ---------------------------------------------------------------------------------------------
// Planes of numbers, and the few things done to them
// ---------------------------------------------------------------------------------------------

/// The size of the map of a `w` × `h` photo: its shape, the long edge at most [`MAP_EDGE`].
fn map_size(w: usize, h: usize) -> (usize, usize) {
    let long = w.max(h);
    if long <= MAP_EDGE as usize {
        return (w, h);
    }
    let scale = MAP_EDGE as f64 / long as f64;
    (((w as f64 * scale).round() as usize).max(1), ((h as f64 * scale).round() as usize).max(1))
}

/// One number a pixel, rows from the top. As a mask: 0 is none of it, 1 all of it.
#[derive(Clone, Debug)]
struct Plane {
    w: usize,
    h: usize,
    v: Vec<f32>,
}

impl Plane {
    fn new(w: usize, h: usize) -> Plane {
        Plane { w, h, v: vec![0.0; w * h] }
    }

    fn resized(self, w: usize, h: usize) -> Plane {
        if (self.w, self.h) == (w, h) {
            return self;
        }
        Plane { w, h, v: resample(self.w, self.h, 1, w, h, |i| self.v[i]) }
    }

    /// How much of the frame the mask covers, 0–1.
    fn cover(&self) -> f32 {
        self.v.iter().map(|v| v.clamp(0.0, 1.0)).sum::<f32>() / self.v.len().max(1) as f32
    }

    fn into_map(self) -> Map {
        let data = self.v.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect();
        Map { width: self.w as u32, height: self.h as u32, data }
    }
}

/// The photo at a working size: sRGB as it is stored (gamma-encoded), 0–1, three numbers a
/// pixel.
struct Picture {
    w: usize,
    h: usize,
    rgb: Vec<f32>,
}

impl Picture {
    fn of(source: &SourceImage, w: usize, h: usize) -> Picture {
        let rgb = resample(source.width as usize, source.height as usize, 3, w, h, |i| source.rgb[i] as f32 / 255.0);
        Picture { w, h, rgb }
    }

    fn shrunk(&self, w: usize, h: usize) -> Picture {
        Picture { w, h, rgb: resample(self.w, self.h, 3, w, h, |i| self.rgb[i]) }
    }

    fn at(&self, i: usize) -> [f32; 3] {
        [self.rgb[i * 3], self.rgb[i * 3 + 1], self.rgb[i * 3 + 2]]
    }
}

/// Brightness as the eye weighs the stored (gamma-encoded) channels.
fn brightness(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// For every sample of a line resized from `from` to `to` samples: the first sample it is
/// made of, and their weights. Shrinking averages the samples a new one covers; enlarging
/// blends the two nearest.
fn taps(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    (0..to)
        .map(|i| {
            if to >= from {
                let at = ((i as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
                let first = (at.floor() as usize).min(from.saturating_sub(2));
                let t = at - first as f32;
                if from == 1 { (0, vec![1.0]) } else { (first, vec![1.0 - t, t]) }
            } else {
                let (start, end) = (i as f32 * from as f32 / to as f32, (i + 1) as f32 * from as f32 / to as f32);
                let first = start.floor() as usize;
                let last = ((end.ceil() as usize).max(first + 1)).min(from);
                let weights: Vec<f32> = (first..last).map(|s| ((s + 1) as f32).min(end) - (s as f32).max(start)).collect();
                let sum: f32 = weights.iter().sum();
                (first, weights.iter().map(|w| w / sum.max(1e-6)).collect())
            }
        })
        .collect()
}

/// Resize an image of `channels` numbers a pixel, read through `at`, to `dw` × `dh`.
fn resample(sw: usize, sh: usize, channels: usize, dw: usize, dh: usize, at: impl Fn(usize) -> f32) -> Vec<f32> {
    let (across, down) = (taps(sw, dw), taps(sh, dh));
    let mut wide = vec![0.0f32; dw * sh * channels];
    for y in 0..sh {
        for (x, (first, weights)) in across.iter().enumerate() {
            for c in 0..channels {
                let mut sum = 0.0;
                for (k, weight) in weights.iter().enumerate() {
                    sum += weight * at((y * sw + first + k) * channels + c);
                }
                wide[(y * dw + x) * channels + c] = sum;
            }
        }
    }
    let row = dw * channels;
    let mut out = vec![0.0f32; dw * dh * channels];
    for (y, (first, weights)) in down.iter().enumerate() {
        let line = &mut out[y * row..(y + 1) * row];
        for (k, weight) in weights.iter().enumerate() {
            let from = &wide[(first + k) * row..(first + k + 1) * row];
            line.iter_mut().zip(from).for_each(|(to, v)| *to += weight * v);
        }
    }
    out
}

/// Average every pixel with its neighbours up to `r` away, along rows and then columns.
/// The frame's edge pixels stand in for what lies beyond it.
fn box_blur(v: &mut [f32], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let norm = 1.0 / (2 * r + 1) as f32;
    let mut line = vec![0.0f32; w.max(h)];
    for row in v.chunks_exact_mut(w) {
        line[..w].copy_from_slice(row);
        let at = |i: isize| line[i.clamp(0, w as isize - 1) as usize];
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for (x, out) in row.iter_mut().enumerate() {
            *out = sum * norm;
            sum += at(x as isize + r as isize + 1) - at(x as isize - r as isize);
        }
    }
    // Down the columns, a row at a time so memory is walked in order.
    let source = v.to_vec();
    let row_at = |y: isize| {
        let y = y.clamp(0, h as isize - 1) as usize;
        &source[y * w..(y + 1) * w]
    };
    let mut sums = vec![0.0f32; w];
    for y in -(r as isize)..=r as isize {
        sums.iter_mut().zip(row_at(y)).for_each(|(s, v)| *s += v);
    }
    for y in 0..h {
        v[y * w..(y + 1) * w].iter_mut().zip(&sums).for_each(|(out, s)| *out = s * norm);
        let (add, drop) = (row_at(y as isize + r as isize + 1), row_at(y as isize - r as isize));
        for x in 0..w {
            sums[x] += add[x] - drop[x];
        }
    }
}

fn smoothstep(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Snap a rough mask to the picture's own edges (a guided filter, He et al. 2010, with the
/// picture's three channels as the guide). Within `r` pixels the mask comes to follow
/// whatever colour boundary lies there; `eps` is how faint a boundary still counts (as a
/// variance of 0–1 values).
fn snapped(picture: &Picture, mask: &[f32], r: usize, eps: f32) -> Vec<f32> {
    let (w, h, n) = (picture.w, picture.h, picture.w * picture.h);
    let mean = |values: Vec<f32>| {
        let mut values = values;
        box_blur(&mut values, w, h, r);
        values
    };
    let channel = |c: usize| -> Vec<f32> { (0..n).map(|i| picture.rgb[i * 3 + c]).collect() };
    let guide = [channel(0), channel(1), channel(2)];
    // The six products of the guide's channels, the three of guide and mask, and the plain
    // means, each averaged over the window. They don't depend on one another, so they are
    // worked out side by side.
    const PAIRS: [(usize, usize); 6] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let mut jobs: Vec<Box<dyn FnOnce() -> Vec<f32> + Send + '_>> = Vec::new();
    for c in 0..3 {
        let guide = &guide;
        jobs.push(Box::new(move || mean(guide[c].clone())));
    }
    jobs.push(Box::new(|| mean(mask.to_vec())));
    for c in 0..3 {
        let guide = &guide;
        jobs.push(Box::new(move || mean(guide[c].iter().zip(mask).map(|(g, m)| g * m).collect())));
    }
    for (a, b) in PAIRS {
        let guide = &guide;
        jobs.push(Box::new(move || mean(guide[a].iter().zip(&guide[b]).map(|(p, q)| p * q).collect())));
    }
    let done = side_by_side(jobs);
    let (mean_guide, mean_mask, mean_both, mean_pairs) = (&done[0..3], &done[3], &done[4..7], &done[7..13]);

    // In every window, the straight line from colour to mask that fits best.
    let mut slope = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
    let mut offset = vec![0.0f32; n];
    for i in 0..n {
        let m = [mean_guide[0][i], mean_guide[1][i], mean_guide[2][i]];
        let cov = |k: usize| mean_pairs[k][i] - m[PAIRS[k].0] * m[PAIRS[k].1];
        let (a, b, c, d, e, f) = (cov(0) + eps, cov(1), cov(2), cov(3) + eps, cov(4), cov(5) + eps);
        let with_mask = [mean_both[0][i] - m[0] * mean_mask[i], mean_both[1][i] - m[1] * mean_mask[i], mean_both[2][i] - m[2] * mean_mask[i]];
        // The inverse of the symmetric matrix [a b c; b d e; c e f].
        let (i00, i01, i02) = (d * f - e * e, c * e - b * f, b * e - c * d);
        let det = a * i00 + b * i01 + c * i02;
        let (i11, i12, i22) = (a * f - c * c, b * c - a * e, a * d - b * b);
        let inv = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
        let s = [
            (i00 * with_mask[0] + i01 * with_mask[1] + i02 * with_mask[2]) * inv,
            (i01 * with_mask[0] + i11 * with_mask[1] + i12 * with_mask[2]) * inv,
            (i02 * with_mask[0] + i12 * with_mask[1] + i22 * with_mask[2]) * inv,
        ];
        offset[i] = mean_mask[i] - s[0] * m[0] - s[1] * m[1] - s[2] * m[2];
        for c in 0..3 {
            slope[c][i] = s[c];
        }
    }
    let [s0, s1, s2] = slope;
    let jobs: Vec<Box<dyn FnOnce() -> Vec<f32> + Send + '_>> =
        vec![Box::new(|| mean(s0)), Box::new(|| mean(s1)), Box::new(|| mean(s2)), Box::new(|| mean(offset))];
    let lines = side_by_side(jobs);
    (0..n)
        .map(|i| (lines[0][i] * guide[0][i] + lines[1][i] * guide[1][i] + lines[2][i] * guide[2][i] + lines[3][i]).clamp(0.0, 1.0))
        .collect()
}

/// Run jobs that don't depend on one another on as many cores as there are, and give their
/// results back in order.
fn side_by_side<'a, T: Send>(jobs: Vec<Box<dyn FnOnce() -> T + Send + 'a>>) -> Vec<T> {
    let threads = super::cores().clamp(1, 8);
    let count = jobs.len();
    let queue = std::sync::Mutex::new(jobs.into_iter().enumerate().collect::<Vec<_>>());
    let done = std::sync::Mutex::new((0..count).map(|_| None).collect::<Vec<Option<T>>>());
    super::scope(|scope| {
        for _ in 0..threads.min(count) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop();
                    let Some((i, job)) = next else { break };
                    let result = job();
                    done.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(result);
                }
            });
        }
    });
    done.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|r| r.expect("every job ran")).collect()
}

/// Fill a closed outline into a mask (keeping whatever is already there), with the pixels
/// its edge crosses covered in proportion. Points are in pixels, x across and y down.
fn fill_polygon(plane: &mut Plane, points: &[[f32; 2]]) {
    const LINES: usize = 4;
    if points.len() < 3 || plane.w == 0 || plane.h == 0 {
        return;
    }
    let top = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
    let bottom = (points.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max).ceil().max(0.0) as usize).min(plane.h);
    let mut cover = vec![0.0f32; plane.w];
    let mut crossings = Vec::new();
    for y in top..bottom {
        cover.fill(0.0);
        for line in 0..LINES {
            let at = y as f32 + (line as f32 + 0.5) / LINES as f32;
            crossings.clear();
            for (i, a) in points.iter().enumerate() {
                let b = points[(i + 1) % points.len()];
                if (a[1] <= at) != (b[1] <= at) {
                    crossings.push(a[0] + (at - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
            crossings.sort_by(f32::total_cmp);
            for span in crossings.chunks_exact(2) {
                let (from, to) = (span[0].clamp(0.0, plane.w as f32), span[1].clamp(0.0, plane.w as f32));
                let (first, last) = (from.floor() as usize, (to.ceil() as usize).min(plane.w));
                for (x, covered) in cover.iter_mut().enumerate().take(last).skip(first) {
                    *covered += (to.min(x as f32 + 1.0) - from.max(x as f32)).max(0.0) / LINES as f32;
                }
            }
        }
        for (out, c) in plane.v[y * plane.w..(y + 1) * plane.w].iter_mut().zip(&cover) {
            *out = out.max(c.min(1.0));
        }
    }
}

/// Soften a mask's edge over about `r` pixels.
fn feather(plane: &mut Plane, r: usize) {
    for _ in 0..2 {
        box_blur(&mut plane.v, plane.w, plane.h, r);
    }
}

/// The pixels that can be reached from `seeds` through pixels that `pass`, stepping to the
/// four neighbours.
fn reach(w: usize, h: usize, seeds: impl Iterator<Item = usize>, pass: impl Fn(usize) -> bool) -> Vec<bool> {
    let mut reached = vec![false; w * h];
    let mut queue: Vec<usize> = Vec::new();
    for seed in seeds {
        if !reached[seed] && pass(seed) {
            reached[seed] = true;
            queue.push(seed);
        }
    }
    while let Some(i) = queue.pop() {
        let (x, y) = (i % w, i / w);
        let mut step = |to: usize| {
            if !reached[to] && pass(to) {
                reached[to] = true;
                queue.push(to);
            }
        };
        if x > 0 {
            step(i - 1);
        }
        if x + 1 < w {
            step(i + 1);
        }
        if y > 0 {
            step(i - w);
        }
        if y + 1 < h {
            step(i + w);
        }
    }
    reached
}

// ---------------------------------------------------------------------------------------------
// Sky
// ---------------------------------------------------------------------------------------------

/// The sky, found without a model. See the module's notes for what that means.
mod sky {
    use super::{LEAST_COVER, NO_SKY, Picture, Plane, box_blur, brightness, reach, resample, smoothstep, snapped};

    /// The long edge the skyline is looked for at. The mask is then taken back up to the map's
    /// size against the picture's edges.
    const WORK_EDGE: usize = 512;
    /// How rough (fine detail, as a share of full brightness) a patch is before it stops
    /// looking like sky: clouds are soft at this scale, rock and leaves are not.
    const ROUGH: f32 = 0.012;
    /// What a skyline costs for every row it climbs or drops between neighbouring columns
    /// where the photo has no edge to climb along. Up a wall or a trunk it costs next to
    /// nothing.
    const STIFF: f32 = 6.0;
    /// How much an edge under the skyline is worth, next to one pixel's evidence, and the
    /// colour step (of 0–1) at which an edge is worth half of it.
    const EDGE_PULL: f32 = 12.0;
    const EDGE_HALF: f32 = 0.04;
    /// How much that speaks against sky a column may hold above its skyline: a bird, a wire,
    /// a twig. More than this and the sky has ended, whatever lies further down.
    const LET_PASS: f32 = 10.0;
    /// A drop in brightness, as a share of the brightness above it, sharp enough (over two
    /// rows) to be where the sky gives way to something darker.
    const DARKER: f32 = 0.12;
    /// The same over `WIDE` rows either side, for a horizon that fades in.
    const DARKER_WIDE: f32 = 0.18;
    const WIDE: usize = 5;
    /// What it is worth to a pixel that no such drop lies between it and the top of the frame.
    const CLEAR: f32 = 0.8;
    /// Less sky than this share of the frame is no sky.
    const LEAST_SKY: f32 = 0.015;

    pub(super) fn find(picture: &Picture) -> Result<Plane, String> {
        let long = picture.w.max(picture.h);
        let scale = (WORK_EDGE as f32 / long as f32).min(1.0);
        let (w, h) = (((picture.w as f32 * scale).round() as usize).max(1), ((picture.h as f32 * scale).round() as usize).max(1));
        let small = if scale < 1.0 { picture.shrunk(w, h) } else { Picture { w, h, rgb: picture.rgb.clone() } };
        let rough = Work::of(&small).sky().ok_or(NO_SKY)?;

        // Up to the map's size, and onto the picture's own edges: ridges, roofs and leaves.
        let mask = resample(w, h, 1, picture.w, picture.h, |i| rough[i]);
        let r = (long / 100).max(2);
        let mut fine = snapped(picture, &mask, r, 4e-4);
        // The filter leaves a ramp as wide as its window where there is no edge to follow:
        // firm it up to a pixel or two.
        fine.iter_mut().for_each(|v| *v = smoothstep(0.3, 0.7, *v));
        let plane = Plane { w: picture.w, h: picture.h, v: fine };
        if plane.cover() < LEAST_SKY.max(LEAST_COVER) {
            return Err(NO_SKY.into());
        }
        Ok(plane)
    }

    /// The picture at working size, with what the skyline is judged by.
    struct Work {
        w: usize,
        h: usize,
        rgb: Vec<f32>,
        /// Brightness, very slightly blurred.
        luma: Vec<f32>,
        /// Fine detail around each pixel: the brightness that a small blur takes away.
        rough: Vec<f32>,
        /// How strong a boundary lies just above each row (between it and the row before), 0–1.
        edge: Vec<f32>,
        /// The same between each column and the one before.
        side: Vec<f32>,
        /// How much darker each row is than the one before, as a share of that one's
        /// brightness (0 where it is not darker); and the same over some ten rows, for a
        /// horizon lost in haze.
        darker: Vec<f32>,
        darker_wide: Vec<f32>,
        /// How sharp a drop in brightness (over two rows and over ten), and how strong an
        /// edge, this photo's sky has within itself (cloud against cloud): what gives way to
        /// ground is sharper.
        within: (f32, f32, f32),
    }

    impl Work {
        fn of(picture: &Picture) -> Work {
            let (w, h) = (picture.w, picture.h);
            let luma: Vec<f32> = (0..w * h).map(|i| brightness(picture.at(i))).collect();
            let mut soft = luma.clone();
            box_blur(&mut soft, w, h, 1);
            let mut rough: Vec<f32> = luma.iter().zip(&soft).map(|(a, b)| (a - b).abs()).collect();
            box_blur(&mut rough, w, h, 3);

            // The step from the two rows above to the two rows below: in colour for an edge
            // of any kind, in brightness for one that darkens.
            let mut edge = vec![0.0f32; w * h];
            let mut side = vec![0.0f32; w * h];
            let mut darker = vec![0.0f32; w * h];
            for y in 0..h {
                for x in 1..w {
                    let columns = [x.saturating_sub(2), x - 1, x, (x + 1).min(w - 1)];
                    let mut step = 0.0;
                    for c in 0..3 {
                        let at = |column: usize| picture.rgb[(y * w + column) * 3 + c];
                        step += ((at(columns[0]) + at(columns[1])) / 2.0 - (at(columns[2]) + at(columns[3])) / 2.0).abs();
                    }
                    let step = step / 3.0;
                    side[y * w + x] = step / (step + EDGE_HALF);
                }
            }
            for y in 1..h {
                let rows = [y.saturating_sub(2), y - 1, y, (y + 1).min(h - 1)];
                for x in 0..w {
                    let mut step = 0.0;
                    for c in 0..3 {
                        let at = |row: usize| picture.rgb[(row * w + x) * 3 + c];
                        step += ((at(rows[0]) + at(rows[1])) / 2.0 - (at(rows[2]) + at(rows[3])) / 2.0).abs();
                    }
                    let step = step / 3.0;
                    edge[y * w + x] = step / (step + EDGE_HALF);
                    let above = (soft[rows[0] * w + x] + soft[rows[1] * w + x]) / 2.0;
                    let below = (soft[rows[2] * w + x] + soft[rows[3] * w + x]) / 2.0;
                    darker[y * w + x] = ((above - below) / (above + 0.05)).max(0.0);
                }
            }
            let mut darker_wide = vec![0.0f32; w * h];
            for y in WIDE..h.saturating_sub(WIDE) {
                for x in 0..w {
                    let (above, below) = (soft[(y - WIDE) * w + x], soft[(y + WIDE - 1) * w + x]);
                    darker_wide[y * w + x] = ((above - below) / (above + 0.05)).max(0.0);
                }
            }
            let mut work = Work { w, h, rgb: picture.rgb.clone(), luma: soft, rough, edge, side, darker, darker_wide, within: (0.0, 0.0, 0.0) };
            work.within = work.top_band();
            work
        }

        /// The sharpest drops and edges (all but the top tenth of them) in the top of the
        /// frame, where it is smooth and coloured like sky.
        fn top_band(&self) -> (f32, f32, f32) {
            let (w, h) = (self.w, self.h);
            let rows = (h / 12).max(WIDE + 4).min(h);
            let band: Vec<usize> = (WIDE * w..rows * w).filter(|&i| self.rough[i] < ROUGH * 1.5 && tint(self.at(i)) > -0.5).collect();
            if band.len() < w {
                return (0.0, 0.0, 0.0);
            }
            let ninth = |of: &[f32]| {
                let mut values: Vec<f32> = band.iter().map(|&i| of[i]).collect();
                values.sort_by(f32::total_cmp);
                values[values.len() * 9 / 10]
            };
            (ninth(&self.darker), ninth(&self.darker_wide), ninth(&self.edge))
        }

        fn at(&self, i: usize) -> [f32; 3] {
            [self.rgb[i * 3], self.rgb[i * 3 + 1], self.rgb[i * 3 + 2]]
        }

        /// How much more likely than not each pixel is sky, going by nothing but itself: its
        /// colour, how smooth it is, and how high in the frame. Above zero leans to sky.
        fn prior(&self) -> Vec<f32> {
            let (w, h) = (self.w, self.h);
            (0..w * h)
                .map(|i| {
                    let height = 0.4 * (1.0 - 2.0 * (i / w) as f32 / h.max(1) as f32);
                    let smooth = (1.2 - self.rough[i] / ROUGH).max(-3.0);
                    (tint(self.at(i)) + smooth + height).clamp(-4.0, 4.0)
                })
                .collect()
        }

        /// The sky as a mask at working size, or `None` if there is none to speak of.
        fn sky(&self) -> Option<Vec<f32>> {
            let (w, h) = (self.w, self.h);
            let prior = self.prior();
            // What is surely sky and surely ground, and the colours of each.
            let borrowed = self.borrowed_drops();
            let (sure_sky, sure_ground) = self.sure(&prior, &borrowed);
            if sure_sky.iter().sum::<usize>() < (LEAST_SKY * 0.3 * (w * h) as f32) as usize {
                return None;
            }
            let (colour, seen_to) = self.colours(&sure_sky, &sure_ground);
            let logit = self.judged(&prior, &colour, &seen_to, &borrowed);
            let line = skyline(w, h, &logit, &self.edge, &self.side);
            if line.iter().sum::<usize>() < (LEAST_SKY * (w * h) as f32) as usize {
                return None;
            }
            let mut mask: Vec<f32> = (0..w * h).map(|i| if i / w < line[i % w] { 1.0 } else { 0.0 }).collect();
            self.tidy(&mut mask, &logit, &line);
            Some(mask)
        }

        /// Whether brightness drops at a pixel sharply enough to be where sky gives way.
        fn drops(&self, i: usize) -> bool {
            self.darker[i] > DARKER.max(2.5 * self.within.0) || self.darker_wide[i] > DARKER_WIDE.max(2.5 * self.within.1)
        }

        /// For the columns that have no such drop where the columns round them agree on one,
        /// the row their neighbours have it at: a horizon lost in haze or glare in one column
        /// is still there.
        fn borrowed_drops(&self) -> Vec<Option<usize>> {
            let (w, h) = (self.w, self.h);
            let first: Vec<usize> = (0..w).map(|x| (1..h).find(|&y| self.drops(y * w + x)).unwrap_or(h)).collect();
            let reach = (w / 8).max(4);
            (0..w)
                .map(|x| {
                    let mut near: Vec<usize> = first[x.saturating_sub(reach)..(x + reach + 1).min(w)].to_vec();
                    near.sort_unstable();
                    // Only a line the neighbours all but share: a level horizon, not a slope.
                    let (agreed, spread) = (near[near.len() / 2], near[near.len() * 3 / 4] - near[near.len() / 4]);
                    (agreed < h && spread <= h / 25 && first[x] > agreed + h / 20).then_some(agreed)
                })
                .collect()
        }

        /// For every column, the rows from the top that are surely sky (nothing but smooth,
        /// sky-coloured pixels, down to the first edge), and the row from which all is surely
        /// ground (the first solid run of what can't be sky: nothing under it is sky either).
        fn sure(&self, prior: &[f32], borrowed: &[Option<usize>]) -> (Vec<usize>, Vec<usize>) {
            let (w, h) = (self.w, self.h);
            let mut sky = vec![0usize; w];
            let mut ground = vec![h; w];
            for x in 0..w {
                let mut y = 0;
                while y < h && prior[y * w + x] > 0.0 && self.edge[y * w + x] < (2.5 * self.within.2).clamp(0.3, 0.7) {
                    y += 1;
                }
                // The edge itself is two rows wide.
                sky[x] = if y < h { y.saturating_sub(2) } else { y };
                if let Some(row) = borrowed[x] {
                    sky[x] = sky[x].min(row.saturating_sub(WIDE));
                }
                let mut against = 0;
                for y in 0..h {
                    against = if prior[y * w + x] < -1.0 { against + 1 } else { 0i32.max(against - 1) };
                    if against >= 4 {
                        ground[x] = y.saturating_sub(3);
                        break;
                    }
                }
            }
            // A column's neighbours know better than it does alone.
            let near = |line: &[usize], x: usize| (x.saturating_sub(2)..(x + 3).min(w)).map(|n| line[n]).min().unwrap_or(0);
            let sky: Vec<usize> = (0..w).map(|x| near(&sky, x)).collect();
            (sky, ground)
        }

        /// For every pixel, how much more often its colour turns up in what is surely sky
        /// than in what is surely ground (as a logarithm: above zero is the sky's colour).
        ///
        /// With it, how far down the frame each pixel's colour was seen in what is surely
        /// sky: the navy of the top of a dusk sky is no sky's colour at the horizon.
        fn colours(&self, sky: &[usize], ground: &[usize]) -> (Vec<f32>, Vec<usize>) {
            const BINS: usize = 24;
            let (w, h) = (self.w, self.h);
            // Dark tones are spread out, so a night sky and a night sea land in different bins.
            let bin = |c: [f32; 3]| {
                let q = c.map(|v| ((v.max(0.0).powf(0.7) * BINS as f32) as usize).min(BINS - 1));
                (q[0] * BINS + q[1]) * BINS + q[2]
            };
            let mut counts = [vec![0.0f32; BINS * BINS * BINS], vec![0.0f32; BINS * BINS * BINS]];
            let mut deepest = vec![0usize; BINS * BINS * BINS];
            for y in 0..h {
                for x in 0..w {
                    let side = if y < sky[x] { 0 } else if y >= ground[x] { 1 } else { continue };
                    let b = bin(self.at(y * w + x));
                    counts[side][b] += 1.0;
                    if side == 0 {
                        deepest[b] = y + 1;
                    }
                }
            }
            // A shade off a colour that was seen counts as seen there too.
            for axis in 0..3 {
                let stride = BINS.pow(axis);
                let from = deepest.clone();
                for (i, out) in deepest.iter_mut().enumerate() {
                    let at = (i / stride) % BINS;
                    let before = if at > 0 { from[i - stride] } else { 0 };
                    let after = if at + 1 < BINS { from[i + stride] } else { 0 };
                    *out = from[i].max(before).max(after);
                }
            }
            for count in &mut counts {
                spread(count, BINS);
            }
            // A colour seen on neither side says nothing either way.
            let totals = counts.each_ref().map(|c| c.iter().sum::<f32>().max(1.0));
            let floor = 2e-4;
            let bins: Vec<usize> = (0..w * h).map(|i| bin(self.at(i))).collect();
            let ratio = bins.iter().map(|&b| ((counts[0][b] / totals[0] + floor) / (counts[1][b] / totals[1] + floor)).ln().clamp(-3.0, 3.0)).collect();
            (ratio, bins.iter().map(|&b| deepest[b]).collect())
        }

        /// The prior and the learnt colours together, and then down every column: under a
        /// sharp drop in brightness, whatever stays darker than the sky above the drop
        /// counts against sky, unless it has the sky's own colour at that height (clear sky
        /// under a cloud).
        fn judged(&self, prior: &[f32], colour: &[f32], seen_to: &[usize], borrowed: &[Option<usize>]) -> Vec<f32> {
            let (w, h) = (self.w, self.h);
            let mut logit: Vec<f32> = prior.iter().zip(colour).map(|(p, c)| (0.6 * p + c).clamp(-4.0, 4.0)).collect();
            for x in 0..w {
                // The brightness above the drop this row lies under, and whether the drop is
                // the neighbours' rather than this column's own.
                let mut above: Option<(f32, bool)> = None;
                // Until the first such drop, nothing has yet come between this row and the top.
                let mut clear = true;
                logit[x] += CLEAR;
                // What has been counted against sky since the last drop, should sky's own
                // colours turn up again under it: then it was a cloud, and is given back.
                let mut counted: Vec<(usize, f32)> = Vec::new();
                let mut own_run = 0;
                let borrowed = borrowed[x];
                for y in 1..h {
                    let i = y * w + x;
                    if above.is_none() {
                        if self.darker[i] > DARKER.max(2.5 * self.within.0) {
                            above = Some(((self.luma[i - w] + self.luma[i.saturating_sub(2 * w)]) / 2.0, false));
                        } else if self.darker_wide[i] > DARKER_WIDE.max(2.5 * self.within.1) {
                            above = Some((self.luma[i - WIDE * w], false));
                        } else if borrowed == Some(y) {
                            above = Some((self.luma[i.saturating_sub(WIDE * w)], true));
                        }
                        clear &= above.is_none();
                    }
                    let skys_own = colour[i] > 0.3 && seen_to[i] + (h / 64).max(2) >= y;
                    own_run = if skys_own { own_run + 1 } else { 0 };
                    if own_run >= 4 {
                        for (at, was) in counted.drain(..) {
                            logit[at] = was;
                        }
                    }
                    if let Some((level, borrowed)) = above {
                        let dark = self.luma[i] < level * 0.94;
                        if !dark && !borrowed && colour[i] > 0.3 {
                            // Bright again, and in the colours of the sky: the sky went on.
                            above = None;
                        } else if !skys_own && (dark || borrowed) {
                            counted.push((i, logit[i]));
                            logit[i] = logit[i].min(-1.5);
                        }
                    }
                    if clear {
                        logit[i] += CLEAR;
                    }
                }
            }
            logit
        }

        /// Take out of the sky what stands up into it from the ground: a tree, a mast.
        fn tidy(&self, mask: &mut [f32], logit: &[f32], line: &[usize]) {
            let (w, h) = (self.w, self.h);
            let unlikely = |i: usize| mask[i] > 0.5 && logit[i] < -1.0;
            // Not sky, and joined to the ground under the line.
            let seeds = (0..w).filter(|&x| line[x] > 0 && line[x] < h).map(|x| (line[x] - 1) * w + x);
            let standing = reach(w, h, seeds, unlikely);
            for (v, standing) in mask.iter_mut().zip(&standing) {
                if *standing {
                    *v = 0.0;
                }
            }
        }
    }

    /// Smooth a histogram of colours over neighbouring bins, so a colour a shade off one that
    /// was seen counts as seen.
    fn spread(count: &mut [f32], bins: usize) {
        for axis in 0..3 {
            let stride = bins.pow(axis);
            let from = count.to_vec();
            for (i, out) in count.iter_mut().enumerate() {
                let at = (i / stride) % bins;
                let before = if at > 0 { from[i - stride] } else { from[i] };
                let after = if at + 1 < bins { from[i + stride] } else { from[i] };
                *out = 0.25 * before + 0.5 * from[i] + 0.25 * after;
            }
        }
    }

    /// What a colour alone says for sky (above zero) or against it.
    fn tint(c: [f32; 3]) -> f32 {
        let [r, g, b] = c;
        let top = r.max(g).max(b);
        let low = r.min(g).min(b);
        let saturation = if top > 0.0 { (top - low) / top } else { 0.0 };
        let mut score = 0.0;
        // Blue, from a pale noon sky to the navy of dusk.
        let blue = (b - r) / (top + 0.05);
        if b >= g * 0.95 {
            score += 1.2 * (blue / 0.3).clamp(0.0, 1.0);
        }
        // Bright and colourless: cloud, haze, an overcast day.
        if saturation < 0.2 {
            score += 0.8 * ((top - 0.55) / 0.3).clamp(0.0, 1.0) * (1.0 - saturation / 0.2);
        }
        // Green is leaves and grass.
        let green = (g - r.max(b)) / (top + 0.05);
        score -= 2.0 * ((green - 0.04) / 0.1).clamp(0.0, 1.0);
        // Warm: glowing at dusk when bright, earth and rock when dark.
        if r > b && saturation > 0.15 {
            score += if top > 0.6 { 0.3 } else { -1.2 * ((0.6 - top) / 0.3).min(1.0) };
        }
        // Dark and colourless: shadow.
        if top < 0.2 && blue < 0.15 {
            score -= 0.8;
        }
        score
    }

    /// For every column, how many rows from the top are sky: the line across the photo that
    /// best keeps what leans to sky above it and what leans against below, runs along
    /// edges, and doesn't wander (a shortest path, found column by column).
    fn skyline(w: usize, h: usize, logit: &[f32], edge: &[f32], side: &[f32]) -> Vec<usize> {
        const NEVER: f32 = -1e6;
        let states = h + 1;
        let worth = |x: usize, out: &mut [f32]| {
            let (mut sum, mut against, mut ended) = (0.0f32, 0.0f32, false);
            out[0] = 0.0;
            for y in 0..h {
                let value = logit[y * w + x];
                sum += value;
                // Sky doesn't start again under a solid run of what isn't.
                against = if value < -1.0 { against - value } else { (against - 1.0).max(0.0) };
                ended |= against > LET_PASS;
                out[y + 1] = if ended { NEVER } else { 2.0 * sum + if y + 1 < h { EDGE_PULL * edge[(y + 1) * w + x] } else { 0.0 } };
            }
        };
        // What it costs the line to pass row `y` going from the column before to column `x`.
        let step = |x: usize, y: usize| {
            let free = 1.0 - side[y * w + x];
            0.2 + STIFF * free * free
        };
        let mut best = vec![0.0f32; states];
        worth(0, &mut best);
        let mut from = vec![0u32; w * states];
        let mut here = vec![0.0f32; states];
        let mut carried = vec![0.0f32; states];
        let mut source = vec![0u32; states];
        for x in 1..w {
            carried.copy_from_slice(&best);
            source.iter_mut().enumerate().for_each(|(b, s)| *s = b as u32);
            for b in 1..states {
                let cost = step(x, b - 1);
                if carried[b - 1] - cost > carried[b] {
                    carried[b] = carried[b - 1] - cost;
                    source[b] = source[b - 1];
                }
            }
            for b in (0..states - 1).rev() {
                let cost = step(x, b);
                if carried[b + 1] - cost > carried[b] {
                    carried[b] = carried[b + 1] - cost;
                    source[b] = source[b + 1];
                }
            }
            worth(x, &mut here);
            for b in 0..states {
                best[b] = carried[b] + here[b];
                from[x * states + b] = source[b];
            }
        }
        let mut line = vec![0usize; w];
        let mut at = (0..states).max_by(|a, b| best[*a].total_cmp(&best[*b])).unwrap_or(0);
        for x in (0..w).rev() {
            line[x] = at;
            at = from[x * states + at] as usize;
        }
        line
    }
}

// ---------------------------------------------------------------------------------------------
// An object in a box, by colour
// ---------------------------------------------------------------------------------------------

/// Cutting the thing in a box out by colour, for when Vision sees no subject there. The
/// weaker way: it knows only that the middle of the box is probably the thing and that a
/// band around the box is probably not.
mod cut {
    use super::{Picture, Plane, box_blur, grown, reach, resample, smoothstep, snapped};

    /// The long edge the cut is worked out at.
    const WORK_EDGE: usize = 192;
    const BINS: usize = 12;

    pub(super) fn object(picture: &Picture, rect: [f32; 4]) -> Option<Plane> {
        let (x0, y0, x1, y1) = grown(rect, 0.3, picture.w, picture.h);
        let (cw, ch) = (x1 - x0, y1 - y0);
        if cw < 8 || ch < 8 {
            return None;
        }
        let scale = (WORK_EDGE as f32 / cw.max(ch) as f32).min(1.0);
        let (w, h) = (((cw as f32 * scale).round() as usize).max(4), ((ch as f32 * scale).round() as usize).max(4));
        let rgb = resample(cw, ch, 3, w, h, |i| {
            let (pixel, c) = (i / 3, i % 3);
            picture.rgb[((y0 + pixel / cw) * picture.w + x0 + pixel % cw) * 3 + c]
        });
        // The box, in the working crop's pixels.
        let inner = [
            (rect[0] * picture.w as f32 - x0 as f32) * w as f32 / cw as f32,
            (rect[1] * picture.h as f32 - y0 as f32) * h as f32 / ch as f32,
            (rect[2] * picture.w as f32 - x0 as f32) * w as f32 / cw as f32,
            (rect[3] * picture.h as f32 - y0 as f32) * h as f32 / ch as f32,
        ];
        let small = Picture { w, h, rgb };
        let found = cut(&small, inner)?;

        // Back into the photo, and onto its edges there.
        let fine = resample(w, h, 1, cw, ch, |i| found[i]);
        let mut plane = Plane::new(picture.w, picture.h);
        for y in 0..ch {
            plane.v[(y0 + y) * picture.w + x0..(y0 + y) * picture.w + x1].copy_from_slice(&fine[y * cw..(y + 1) * cw]);
        }
        let r = (cw.max(ch) / 60).max(2);
        let mut v = snapped(picture, &plane.v, r, 1e-3);
        v.iter_mut().for_each(|v| *v = smoothstep(0.3, 0.7, *v));
        Some(Plane { w: picture.w, h: picture.h, v })
    }

    /// The thing in the box `inner` of a small picture: 1 where it is, 0 elsewhere.
    fn cut(picture: &Picture, inner: [f32; 4]) -> Option<Vec<f32>> {
        let (w, h, n) = (picture.w, picture.h, picture.w * picture.h);
        let in_box = |i: usize, shrink: f32| {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let (mx, my) = ((inner[2] - inner[0]) * shrink, (inner[3] - inner[1]) * shrink);
            x >= inner[0] + mx && x <= inner[2] - mx && y >= inner[1] + my && y <= inner[3] - my
        };
        let boxed = (0..n).filter(|&i| in_box(i, 0.0)).count();
        // With the box against the photo's edge there may be no band: its own rim stands in.
        let band = n - boxed;
        let rim = if band * 12 < n { 0.08 } else { 0.0 };
        let bin = |i: usize| {
            let q = picture.at(i).map(|v| ((v * BINS as f32) as usize).min(BINS - 1));
            (q[0] * BINS + q[1]) * BINS + q[2]
        };
        let bins: Vec<usize> = (0..n).map(bin).collect();
        let histogram = |member: &dyn Fn(usize) -> bool| {
            let mut count = vec![0.0f32; BINS * BINS * BINS];
            (0..n).filter(|&i| member(i)).for_each(|i| count[bins[i]] += 1.0);
            spread(&mut count);
            let total: f32 = count.iter().sum::<f32>().max(1.0);
            count.iter_mut().for_each(|c| *c /= total);
            count
        };
        let mut ground = histogram(&|i| !in_box(i, rim));
        let mut thing = histogram(&|i| in_box(i, 0.25));
        // The middle of the box coloured like its surroundings: nothing to tell apart.
        let alike: f32 = thing.iter().zip(&ground).map(|(a, b)| (a * b).sqrt()).sum();
        if alike > 0.85 {
            return None;
        }
        let mut mask = vec![false; n];
        for _ in 0..4 {
            let mut leaning: Vec<f32> =
                (0..n).map(|i| ((thing[bins[i]] + 1e-4) / (ground[bins[i]] + 1e-4)).ln().clamp(-4.0, 4.0)).collect();
            box_blur(&mut leaning, w, h, 1);
            let likely = |i: usize| in_box(i, 0.0) && leaning[i] > 0.0;
            // Only what hangs together with the middle of the box.
            mask = reach(w, h, (0..n).filter(|&i| in_box(i, 0.3)), likely);
            let size = mask.iter().filter(|m| **m).count();
            if size * 40 < boxed.max(1) {
                return None;
            }
            thing = histogram(&|i| mask[i]);
            ground = histogram(&|i| !mask[i]);
        }
        // A cut whose outline runs where the picture has no edge is the box itself, not a
        // thing in it.
        let differs = |a: usize, b: usize| (0..3).map(|c| (picture.rgb[a * 3 + c] - picture.rgb[b * 3 + c]).abs()).sum::<f32>() / 3.0 > 0.05;
        let on_edge = |i: usize| {
            let (x, y) = (i % w, i / w);
            differs(y * w + x.saturating_sub(2), y * w + (x + 2).min(w - 1)) || differs(y.saturating_sub(2) * w + x, (y + 2).min(h - 1) * w + x)
        };
        let outline: Vec<usize> = (0..n)
            .filter(|&i| mask[i] && (i % w == 0 || !mask[i - 1] || i % w == w - 1 || !mask[i + 1] || i < w || !mask[i - w] || i + w >= n || !mask[i + w]))
            .collect();
        if outline.iter().filter(|&&i| on_edge(i)).count() * 2 < outline.len().max(1) {
            return None;
        }
        // Holes in it are part of it: whatever the outside can't be reached from.
        let border = (0..n).filter(|i| i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1);
        let outside = reach(w, h, border, |i| !mask[i]);
        Some(outside.iter().map(|out| if *out { 0.0 } else { 1.0 }).collect())
    }

    /// Smooth a histogram of colours over neighbouring bins.
    fn spread(count: &mut [f32]) {
        for axis in 0..3 {
            let stride = BINS.pow(axis);
            let from = count.to_vec();
            for (i, out) in count.iter_mut().enumerate() {
                let at = (i / stride) % BINS;
                let before = if at > 0 { from[i - stride] } else { from[i] };
                let after = if at + 1 < BINS { from[i + stride] } else { from[i] };
                *out = 0.25 * before + 0.5 * from[i] + 0.25 * after;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The parts of a person
// ---------------------------------------------------------------------------------------------

/// A person's parts, from where Vision marks a face and from colour. Everything here is in
/// the map's pixels: x across, y down.
mod people {
    use super::{NO_FACE, Part, Picture, Plane, brightness, feather, fill_polygon, reach, smoothstep};

    /// A face as Vision marks it. An outline it didn't give is empty.
    #[derive(Clone, Debug, Default)]
    pub(super) struct Face {
        /// Left, top, right, bottom of the box Vision puts round the face.
        pub bounds: [f32; 4],
        /// The jaw: from one temple down round the chin to the other.
        pub contour: Vec<[f32; 2]>,
        pub eyes: [Vec<[f32; 2]>; 2],
        pub brows: [Vec<[f32; 2]>; 2],
        pub lips: Vec<[f32; 2]>,
    }

    /// A face's own directions, from its jaw line (or its box, when Vision gave no jaw).
    struct Frame {
        /// Midway between the temples.
        centre: [f32; 2],
        /// From the centre to one temple.
        side: [f32; 2],
        /// A step of length 1 from the chin towards the crown.
        up: [f32; 2],
        /// How far the chin lies below the centre, and how far the forehead rises above it.
        chin: f32,
        brow: f32,
    }

    impl Face {
        fn width(&self) -> f32 {
            (self.bounds[2] - self.bounds[0]).abs().max(1.0)
        }

        fn frame(&self) -> Frame {
            if self.contour.len() >= 3 {
                let (a, b) = (self.contour[0], self.contour[self.contour.len() - 1]);
                let centre = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                let side = [b[0] - centre[0], b[1] - centre[1]];
                let length = (side[0] * side[0] + side[1] * side[1]).sqrt().max(1e-3);
                let mut up = [side[1] / length, -side[0] / length];
                // The chin is the jaw's farthest point from the line between the temples.
                let depth = |p: &[f32; 2]| (p[0] - centre[0]) * up[0] + (p[1] - centre[1]) * up[1];
                let far = self.contour.iter().map(depth).fold(0.0f32, |m, d| if d.abs() > m.abs() { d } else { m });
                if far > 0.0 {
                    up = [-up[0], -up[1]];
                }
                let chin = far.abs().max(1.0);
                // A forehead is about half as tall as the face below the temples, and at any
                // rate clears the eyebrows.
                let over_brows = self
                    .brows
                    .iter()
                    .flatten()
                    .map(|p| (p[0] - centre[0]) * up[0] + (p[1] - centre[1]) * up[1])
                    .fold(0.0f32, f32::max);
                Frame { centre, side, up, chin, brow: (0.55 * chin).max(1.8 * over_brows) }
            } else {
                let [l, t, r, b] = self.bounds;
                let middle = t + (b - t) * 0.4;
                Frame { centre: [(l + r) / 2.0, middle], side: [(r - l) / 2.0, 0.0], up: [0.0, -1.0], chin: b - middle, brow: middle - t }
            }
        }

        /// The whole face's outline: the jaw, closed over the forehead with half an ellipse
        /// from temple to temple.
        fn outline(&self) -> Vec<[f32; 2]> {
            let frame = self.frame();
            let arc = |reach: f32, from: f32, to: f32, steps: usize| {
                (0..=steps).map(move |i| from + (to - from) * i as f32 / steps as f32).map(move |angle: f32| {
                    let (c, s) = (angle.cos(), angle.sin() * reach);
                    [frame.centre[0] + frame.side[0] * c + frame.up[0] * s, frame.centre[1] + frame.side[1] * c + frame.up[1] * s]
                })
            };
            let mut outline = self.contour.clone();
            if outline.len() >= 3 {
                outline.extend(arc(frame.brow, 0.0, std::f32::consts::PI, 16).skip(1).take(15));
            } else {
                outline.extend(arc(frame.brow, 0.0, std::f32::consts::PI, 16));
                outline.extend(arc(-frame.chin, std::f32::consts::PI, 0.0, 16).skip(1).take(15));
            }
            outline
        }

        /// Where hair is looked for: a band just over the forehead (`near`), or the whole
        /// region round the head, down to about the shoulders.
        fn hair_zone(&self, near: bool) -> Vec<[f32; 2]> {
            let frame = self.frame();
            let point = |across: f32, upward: f32| {
                [frame.centre[0] + frame.side[0] * across + frame.up[0] * upward, frame.centre[1] + frame.side[1] * across + frame.up[1] * upward]
            };
            if near {
                // Between the forehead's arc and one a little larger.
                let ring = |scale: f32| (0..=12).map(move |i| std::f32::consts::PI * (0.2 + 0.6 * i as f32 / 12.0)).map(move |a: f32| (a.cos() * scale, a.sin() * scale));
                let mut zone: Vec<[f32; 2]> = ring(1.08).map(|(c, s)| point(c, s * frame.brow)).collect();
                let outer: Vec<[f32; 2]> = ring(1.45).map(|(c, s)| point(c, s * frame.brow)).collect();
                zone.extend(outer.into_iter().rev());
                zone
            } else {
                let (top, bottom) = (frame.brow + 1.3 * frame.chin, -2.0 * frame.chin);
                vec![point(-2.3, bottom), point(-2.3, top), point(2.3, top), point(2.3, bottom)]
            }
        }
    }

    /// The outlines of every face, filled: the faces, the eyes, the lips and the eyebrows.
    struct Shapes {
        face: Plane,
        eyes: Plane,
        lips: Plane,
        brows: Plane,
    }

    fn shapes(faces: &[Face], person: &Plane) -> Shapes {
        let (w, h) = (person.w, person.h);
        let mut all = Shapes { face: Plane::new(w, h), eyes: Plane::new(w, h), lips: Plane::new(w, h), brows: Plane::new(w, h) };
        for face in faces {
            let soft = (face.width() / 60.0).round() as usize;
            let mut one = Plane::new(w, h);
            fill_polygon(&mut one, &face.outline());
            feather(&mut one, soft.max(1));
            // Clipped to the person, unless the person's mask knows nothing of this face.
            let whole: f32 = one.v.iter().sum();
            let kept: f32 = one.v.iter().zip(&person.v).map(|(f, p)| f * p).sum();
            let clip = kept > 0.3 * whole;
            for (i, v) in one.v.iter().enumerate() {
                all.face.v[i] = all.face.v[i].max(if clip { v * person.v[i] } else { *v });
            }
            let small = |into: &mut Plane, outlines: &[&Vec<[f32; 2]>], swell: f32| {
                let mut one = Plane::new(w, h);
                for outline in outlines {
                    fill_polygon(&mut one, &swollen(outline, swell));
                }
                feather(&mut one, (soft / 2).max(1));
                into.v.iter_mut().zip(&one.v).for_each(|(a, b)| *a = a.max(*b));
            };
            small(&mut all.eyes, &[&face.eyes[0], &face.eyes[1]], 1.15);
            small(&mut all.lips, &[&face.lips], 1.05);
            small(&mut all.brows, &[&face.brows[0], &face.brows[1]], 1.5);
        }
        all
    }

    /// An outline grown about its own middle.
    fn swollen(outline: &[[f32; 2]], by: f32) -> Vec<[f32; 2]> {
        let n = outline.len().max(1) as f32;
        let middle = outline.iter().fold([0.0, 0.0], |m, p| [m[0] + p[0] / n, m[1] + p[1] / n]);
        outline.iter().map(|p| [middle[0] + (p[0] - middle[0]) * by, middle[1] + (p[1] - middle[1]) * by]).collect()
    }

    /// A colour as brightness and two colour differences. For skin the differences are taken
    /// as a share of the brightness, so the same skin in light and in shade lands together.
    fn tone(c: [f32; 3], relative: bool) -> [f32; 3] {
        let y = brightness(c);
        let scale = if relative { 1.0 / y.max(0.08) } else { 1.0 };
        [y, (c[2] - y) * scale, (c[0] - y) * scale]
    }

    /// A kind of colour learnt from samples: its middle and how far the samples spread.
    #[derive(Clone, Debug)]
    pub(super) struct Colour {
        mean: [f32; 3],
        /// The inverse of the samples' covariance.
        inverse: [[f32; 3]; 3],
    }

    impl Colour {
        /// Learn from samples, each a brightness and two colour differences. `floor` is the
        /// least spread allowed on each (few samples would otherwise make the colour too
        /// exact). Samples far from the rest are left out of the second of two passes.
        pub(super) fn of(samples: &[[f32; 3]], floor: [f32; 3]) -> Option<Colour> {
            if samples.len() < 24 {
                return None;
            }
            let fit = |samples: &[[f32; 3]]| {
                let n = samples.len() as f32;
                let mut mean = [0.0f32; 3];
                samples.iter().for_each(|s| (0..3).for_each(|k| mean[k] += s[k] / n));
                let mut cov = [[0.0f32; 3]; 3];
                for s in samples {
                    for a in 0..3 {
                        for b in 0..3 {
                            cov[a][b] += (s[a] - mean[a]) * (s[b] - mean[b]) / n;
                        }
                    }
                }
                for k in 0..3 {
                    cov[k][k] = cov[k][k].max(floor[k] * floor[k]);
                }
                Colour { mean, inverse: inverse(cov) }
            };
            let rough = fit(samples);
            let kept: Vec<[f32; 3]> = samples.iter().copied().filter(|s| rough.distance(*s) < 2.5).collect();
            Some(if kept.len() >= 24 { fit(&kept) } else { rough })
        }

        /// How many spreads `sample` lies from the middle.
        pub(super) fn distance(&self, sample: [f32; 3]) -> f32 {
            let d = [sample[0] - self.mean[0], sample[1] - self.mean[1], sample[2] - self.mean[2]];
            let mut sum = 0.0;
            for a in 0..3 {
                for b in 0..3 {
                    sum += d[a] * self.inverse[a][b] * d[b];
                }
            }
            sum.max(0.0).sqrt()
        }
    }

    fn inverse(m: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
        let c = |a: usize, b: usize| m[(a + 1) % 3][(b + 1) % 3] * m[(a + 2) % 3][(b + 2) % 3] - m[(a + 1) % 3][(b + 2) % 3] * m[(a + 2) % 3][(b + 1) % 3];
        let det = m[0][0] * c(0, 0) + m[0][1] * c(0, 1) + m[0][2] * c(0, 2);
        let scale = if det.abs() > 1e-30 { 1.0 / det } else { 0.0 };
        let mut out = [[0.0f32; 3]; 3];
        for (b, row) in out.iter_mut().enumerate() {
            for (a, value) in row.iter_mut().enumerate() {
                *value = c(a, b) * scale;
            }
        }
        out
    }

    /// How skin-like a colour is, 0–1, going by a face's own skin. Brightness counts for
    /// little: skin in shade is still skin.
    pub(super) fn skin_like(skin: &Colour, c: [f32; 3]) -> f32 {
        let sample = tone(c, true);
        let dark = smoothstep(0.15, 0.3, sample[0] / skin.mean[0].max(0.05));
        dark * (1.0 - smoothstep(2.2, 3.4, skin.distance(sample)))
    }

    /// The colour of a face's skin: what lies inside the face and is not eye, lip or brow.
    pub(super) fn skin_of(picture: &Picture, inside: impl Fn(usize) -> bool) -> Option<Colour> {
        let samples: Vec<[f32; 3]> = (0..picture.w * picture.h).filter(|&i| inside(i)).map(|i| tone(picture.at(i), true)).collect();
        // Brightness is let range widely (the spread's floor on it is high).
        Colour::of(&samples, [0.25, 0.03, 0.03])
    }

    /// The colour of hair, from samples of it.
    pub(super) fn hair_of(samples: &[[f32; 3]]) -> Option<Colour> {
        let samples: Vec<[f32; 3]> = samples.iter().map(|c| tone(*c, false)).collect();
        Colour::of(&samples, [0.06, 0.02, 0.02])
    }

    pub(super) fn hair_like(hair: &Colour, c: [f32; 3]) -> f32 {
        1.0 - smoothstep(2.5, 4.0, hair.distance(tone(c, false)))
    }

    /// One part of the people in a picture, from their whole mask and their faces.
    pub(super) fn part(part: Part, picture: &Picture, person: &Plane, faces: &[Face]) -> Result<Plane, String> {
        if faces.is_empty() {
            return Err(NO_FACE.into());
        }
        let (w, h, n) = (picture.w, picture.h, picture.w * picture.h);
        // Where the mask of people knows nothing of these faces, the surroundings of each
        // head stand in for it.
        let around_heads;
        let person = if person.cover() < super::LEAST_COVER {
            let mut heads = Plane::new(w, h);
            for face in faces {
                fill_polygon(&mut heads, &face.hair_zone(false));
            }
            around_heads = heads;
            &around_heads
        } else {
            person
        };
        let shapes = shapes(faces, person);
        match part {
            Part::Whole => return Ok(person.clone()),
            Part::Face => return Ok(shapes.face),
            Part::Eyes => return Ok(shapes.eyes),
            Part::Lips => return Ok(shapes.lips),
            Part::Skin | Part::Hair => {}
        }
        // Skin, by each face's own colour.
        let mut skin = Plane::new(w, h);
        for face in faces {
            let mut one = Plane::new(w, h);
            fill_polygon(&mut one, &face.outline());
            let bare = |i: usize| one.v[i] > 0.9 && shapes.eyes.v[i] < 0.05 && shapes.lips.v[i] < 0.05 && shapes.brows.v[i] < 0.05;
            let Some(colour) = skin_of(picture, bare) else { continue };
            for i in 0..n {
                if person.v[i] > 0.02 {
                    skin.v[i] = skin.v[i].max(skin_like(&colour, picture.at(i)));
                }
            }
        }
        if part == Part::Skin {
            for i in 0..n {
                skin.v[i] *= person.v[i] * (1.0 - shapes.eyes.v[i]) * (1.0 - shapes.lips.v[i]);
            }
            // Take the speckle out of it.
            box_blur_once(&mut skin);
            return Ok(skin);
        }
        // Hair, by the colour found just above each forehead, kept where it hangs together
        // with that patch.
        let mut hair = Plane::new(w, h);
        for face in faces {
            let mut near = Plane::new(w, h);
            fill_polygon(&mut near, &face.hair_zone(true));
            let mut around = Plane::new(w, h);
            fill_polygon(&mut around, &face.hair_zone(false));
            let sampled = |i: usize| near.v[i] > 0.5 && person.v[i] > 0.5 && skin.v[i] < 0.5;
            let samples: Vec<[f32; 3]> = (0..n).filter(|&i| sampled(i)).map(|i| picture.at(i)).collect();
            let Some(colour) = hair_of(&samples) else { continue };
            let like: Vec<f32> = (0..n)
                .map(|i| if around.v[i] > 0.5 && person.v[i] > 0.05 { hair_like(&colour, picture.at(i)) * (1.0 - skin.v[i]) } else { 0.0 })
                .collect();
            let joined = reach(w, h, (0..n).filter(|&i| sampled(i)), |i| like[i] > 0.5);
            for i in 0..n {
                if joined[i] {
                    hair.v[i] = hair.v[i].max(like[i] * person.v[i]);
                }
            }
        }
        box_blur_once(&mut hair);
        Ok(hair)
    }

    fn box_blur_once(plane: &mut Plane) {
        super::box_blur(&mut plane.v, plane.w, plane.h, 1);
    }
}

// ---------------------------------------------------------------------------------------------
// Vision
// ---------------------------------------------------------------------------------------------

/// The models macOS ships, asked through the Vision framework. Its classes are looked up by
/// name when wanted, so a Mac without one is told apart at run time.
///
/// Thread safety: every call builds its own image, request handler and requests and shares
/// none of them, and runs inside its own autorelease pool, so calls can be made from any
/// number of background threads at once.
#[cfg(target_os = "macos")]
mod vision {
    use std::ffi::{CStr, c_void};
    use std::sync::Arc;

    use core_graphics::color_space::{CGColorSpace, kCGColorSpaceSRGB};
    use core_graphics::data_provider::CGDataProvider;
    use core_graphics::image::CGImage;
    use foreign_types::ForeignType;
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};

    use super::Plane;
    use super::people::Face;

    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        // Declared here because the crate's wrapper panics when no image can be made.
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: *const c_void,
            bitmap_info: u32,
            provider: *const c_void,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> *mut c_void;
    }

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVPixelBufferLockBaseAddress(buffer: *mut PixelBuffer, flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(buffer: *mut PixelBuffer, flags: u64) -> i32;
        fn CVPixelBufferGetBaseAddress(buffer: *mut PixelBuffer) -> *mut c_void;
        fn CVPixelBufferGetBytesPerRow(buffer: *mut PixelBuffer) -> usize;
        fn CVPixelBufferGetWidth(buffer: *mut PixelBuffer) -> usize;
        fn CVPixelBufferGetHeight(buffer: *mut PixelBuffer) -> usize;
        fn CVPixelBufferGetPixelFormatType(buffer: *mut PixelBuffer) -> u32;
        fn CVPixelBufferRelease(buffer: *mut PixelBuffer);
    }

    /// `CGImage`, as Objective-C spells a pointer to one.
    #[repr(C)]
    struct Image {
        _opaque: [u8; 0],
    }
    // SAFETY: only ever used behind a pointer, with the encoding of `CGImageRef`.
    unsafe impl RefEncode for Image {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

    /// `CVPixelBuffer`, likewise.
    #[repr(C)]
    struct PixelBuffer {
        _opaque: [u8; 0],
    }
    // SAFETY: only ever used behind a pointer, with the encoding of `CVPixelBufferRef`.
    unsafe impl RefEncode for PixelBuffer {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    // SAFETY: the layout and encoding of `CGPoint` on 64-bit macOS.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]);
    }
    unsafe impl RefEncode for Point {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        width: f64,
        height: f64,
    }
    // SAFETY: the layout and encoding of `CGSize` on 64-bit macOS.
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    // SAFETY: the layout and encoding of `CGRect` on 64-bit macOS.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    const HANDLER: &CStr = c"VNImageRequestHandler";
    const FOREGROUND: &CStr = c"VNGenerateForegroundInstanceMaskRequest";
    const PERSON: &CStr = c"VNGeneratePersonSegmentationRequest";
    const LANDMARKS: &CStr = c"VNDetectFaceLandmarksRequest";

    /// `kCVPixelFormatType_OneComponent8`, `…OneComponent32Float` and `…OneComponent16Half`.
    const ONE_BYTE: u32 = u32::from_be_bytes(*b"L008");
    const ONE_FLOAT: u32 = u32::from_be_bytes(*b"L00f");
    const ONE_HALF: u32 = u32::from_be_bytes(*b"L00h");

    fn has(class: &CStr) -> bool {
        AnyClass::get(HANDLER).is_some() && AnyClass::get(class).is_some()
    }

    pub(super) fn finds_subjects() -> bool {
        has(FOREGROUND)
    }

    pub(super) fn finds_people() -> bool {
        has(PERSON)
    }

    pub(super) fn finds_faces() -> bool {
        has(LANDMARKS)
    }

    fn failed(what: &str) -> String {
        format!("This Mac couldn't look at the photo ({what})")
    }

    /// These pixels (8-bit sRGB, three bytes a pixel) as a Core Graphics image.
    pub(super) fn image_of(rgb: &[u8], w: usize, h: usize) -> Result<CGImage, String> {
        // SAFETY: a framework constant.
        let space = CGColorSpace::create_with_name(unsafe { kCGColorSpaceSRGB }).ok_or_else(|| failed("no sRGB colour space"))?;
        // The image keeps its own copy of the pixels: Vision may hold on to it past this call.
        let provider = CGDataProvider::from_buffer(Arc::new(rgb.to_vec()));
        // SAFETY: the provider holds `h` rows of `w * 3` bytes; alpha "none" and default byte
        // order (0) describe packed RGB. The result follows the create rule and is checked.
        unsafe {
            let raw = CGImageCreate(w, h, 8, 24, w * 3, space.as_ptr().cast(), 0, provider.as_ptr().cast(), std::ptr::null(), false, 0);
            if raw.is_null() {
                return Err(failed("no image could be made of it"));
            }
            Ok(CGImage::from_ptr(raw.cast()))
        }
    }

    /// A request handler for these pixels.
    fn handler(rgb: &[u8], w: usize, h: usize) -> Result<Retained<AnyObject>, String> {
        let class = AnyClass::get(HANDLER).ok_or_else(|| failed("Vision is missing"))?;
        let image = image_of(rgb, w, h)?;
        // SAFETY: `alloc` then the designated initialiser, with a live image and an empty
        // options dictionary; the handler retains the image.
        unsafe {
            let options: Retained<AnyObject> = msg_send![class!(NSDictionary), dictionary];
            let fresh: Allocated<AnyObject> = msg_send![class, alloc];
            let handler: Option<Retained<AnyObject>> = msg_send![fresh, initWithCGImage: image.as_ptr().cast::<Image>().cast_const(), options: &*options];
            handler.ok_or_else(|| failed("Vision wouldn't take it"))
        }
    }

    /// A request of `class`, at `revision` when this macOS still has it (and at its own
    /// default otherwise).
    fn request(class: &CStr, revision: usize) -> Result<Retained<AnyObject>, String> {
        let class = AnyClass::get(class).ok_or_else(|| failed("this macOS has no model for it"))?;
        // SAFETY: plain messages to a Vision request class and a fresh instance of it.
        unsafe {
            let request: Option<Retained<AnyObject>> = msg_send![class, new];
            let request = request.ok_or_else(|| failed("the request couldn't be made"))?;
            let known: Option<Retained<AnyObject>> = msg_send![class, supportedRevisions];
            if let Some(known) = known {
                let has: bool = msg_send![&*known, containsIndex: revision];
                if has {
                    let _: () = msg_send![&*request, setRevision: revision];
                }
            }
            Ok(request)
        }
    }

    /// For each of the requests used here: its name, the revision it runs at, and what
    /// Vision says it may run on (the processor, the graphics chip, the Neural Engine).
    #[cfg(test)]
    pub(super) fn described_requests() -> Vec<String> {
        autoreleasepool(|_| {
            [(FOREGROUND, 1), (PERSON, 1), (LANDMARKS, 3)]
                .into_iter()
                .map(|(class, revision)| {
                    let name = class.to_string_lossy();
                    let Ok(request) = request(class, revision) else { return format!("{name}: not on this Mac") };
                    // SAFETY: plain reads on a live request; the dictionary of devices is nil
                    // or an autoreleased object, described as text.
                    unsafe {
                        let revision: usize = msg_send![&*request, revision];
                        let mut error: *mut AnyObject = std::ptr::null_mut();
                        let devices: Option<Retained<AnyObject>> = msg_send![&*request, supportedComputeStageDevicesAndReturnError: &mut error as *mut *mut AnyObject];
                        let devices = devices.map_or_else(|| "unknown".to_string(), |devices| {
                            let text: Option<Retained<AnyObject>> = msg_send![&*devices, description];
                            let Some(text) = text else { return "unknown".into() };
                            let bytes: *const std::ffi::c_char = msg_send![&*text, UTF8String];
                            if bytes.is_null() { "unknown".into() } else { CStr::from_ptr(bytes).to_string_lossy().split_whitespace().collect::<Vec<_>>().join(" ") }
                        });
                        format!("{name}: revision {revision}; may run on {devices}")
                    }
                })
                .collect()
        })
    }

    /// Run requests on a photo, and wait for them.
    fn perform(handler: &AnyObject, requests: &[&AnyObject]) -> Result<(), String> {
        // SAFETY: an array of live requests; the error is an autoreleased `NSError` or nil.
        unsafe {
            let list: Retained<AnyObject> = msg_send![class!(NSMutableArray), array];
            for request in requests {
                let _: () = msg_send![&*list, addObject: *request];
            }
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![handler, performRequests: &*list, error: &mut error as *mut *mut AnyObject];
            if ok { Ok(()) } else { Err(failed(&described(error))) }
        }
    }

    /// What an `NSError` says.
    unsafe fn described(error: *mut AnyObject) -> String {
        // SAFETY: the caller passes nil or a live `NSError`.
        unsafe {
            let Some(error) = error.as_ref() else { return "no reason given".into() };
            let text: Option<Retained<AnyObject>> = msg_send![error, localizedDescription];
            let Some(text) = text else { return "no reason given".into() };
            let bytes: *const std::ffi::c_char = msg_send![&*text, UTF8String];
            if bytes.is_null() { "no reason given".into() } else { CStr::from_ptr(bytes).to_string_lossy().into_owned() }
        }
    }

    /// A request's results, as a list.
    fn results(request: &AnyObject) -> Vec<Retained<AnyObject>> {
        // SAFETY: `results` is nil or an `NSArray` of observations.
        unsafe {
            let list: Option<Retained<AnyObject>> = msg_send![request, results];
            let Some(list) = list else { return Vec::new() };
            let count: usize = msg_send![&*list, count];
            (0..count).filter_map(|i| msg_send![&*list, objectAtIndex: i]).collect()
        }
    }

    /// The numbers in a one-channel pixel buffer, as they are stored (a byte as 0–255).
    unsafe fn numbers(buffer: *mut PixelBuffer) -> Option<(usize, usize, Vec<f32>)> {
        if buffer.is_null() {
            return None;
        }
        const READ_ONLY: u64 = 1;
        // SAFETY: a live pixel buffer, locked for reading while its bytes are copied out; rows
        // are read within the stride the buffer reports.
        unsafe {
            if CVPixelBufferLockBaseAddress(buffer, READ_ONLY) != 0 {
                return None;
            }
            let (w, h) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
            let (base, stride) = (CVPixelBufferGetBaseAddress(buffer) as *const u8, CVPixelBufferGetBytesPerRow(buffer));
            let format = CVPixelBufferGetPixelFormatType(buffer);
            let size = match format {
                ONE_BYTE => 1,
                ONE_HALF => 2,
                ONE_FLOAT => 4,
                _ => 0,
            };
            let mut out = None;
            if !base.is_null() && size > 0 && w > 0 && h > 0 && stride >= w * size {
                let mut values = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = std::slice::from_raw_parts(base.add(y * stride), w * size);
                    match format {
                        ONE_BYTE => values.extend(row.iter().map(|b| *b as f32)),
                        ONE_HALF => values.extend(row.chunks_exact(2).map(|b| super::half(u16::from_ne_bytes([b[0], b[1]])))),
                        _ => values.extend(row.chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))),
                    }
                }
                out = Some((w, h, values));
            }
            CVPixelBufferUnlockBaseAddress(buffer, READ_ONLY);
            out
        }
    }

    /// What Vision makes of a box drawn on a photo.
    pub(super) enum InBox {
        /// Subjects lying mostly inside the box: their mask.
        Inside(Plane),
        /// No subject lies mostly inside it, but this one reaches into it furthest.
        Across(Plane),
        Nothing,
    }

    /// Every subject Vision finds standing out from its background, as one mask the size of
    /// the image. `None` when nothing stands out.
    pub(super) fn subject(rgb: &[u8], w: usize, h: usize) -> Result<Option<Plane>, String> {
        autoreleasepool(|_| {
            let handler = handler(rgb, w, h)?;
            let request = request(FOREGROUND, 1)?;
            perform(&handler, &[&request])?;
            let Some(found) = results(&request).into_iter().next() else { return Ok(None) };
            // SAFETY: an instance mask observation; `allInstances` is an `NSIndexSet`.
            let all: Option<Retained<AnyObject>> = unsafe { msg_send![&*found, allInstances] };
            let Some(all) = all else { return Ok(None) };
            let count: usize = unsafe { msg_send![&*all, count] };
            if count == 0 {
                return Ok(None);
            }
            mask_of(&found, &all, &handler).map(Some)
        })
    }

    /// The subjects in the box `rect` (left, top, right, bottom as fractions of the image).
    pub(super) fn subject_in(rgb: &[u8], w: usize, h: usize, rect: [f32; 4]) -> Result<InBox, String> {
        autoreleasepool(|_| {
            let handler = handler(rgb, w, h)?;
            let request = request(FOREGROUND, 1)?;
            perform(&handler, &[&request])?;
            let Some(found) = results(&request).into_iter().next() else { return Ok(InBox::Nothing) };
            // The label of the subject each pixel belongs to (0: none), at the model's size.
            // SAFETY: `instanceMask` is a one-byte pixel buffer the observation owns.
            let labels = unsafe {
                let buffer: *mut PixelBuffer = msg_send![&*found, instanceMask];
                numbers(buffer)
            };
            let Some((lw, lh, labels)) = labels else { return Ok(InBox::Nothing) };
            let mut area = [0usize; 256];
            let mut inside = [0usize; 256];
            for y in 0..lh {
                let fy = (y as f32 + 0.5) / lh as f32;
                for x in 0..lw {
                    let fx = (x as f32 + 0.5) / lw as f32;
                    let label = labels[y * lw + x] as usize & 255;
                    area[label] += 1;
                    if fx >= rect[0] && fx <= rect[2] && fy >= rect[1] && fy <= rect[3] {
                        inside[label] += 1;
                    }
                }
            }
            let mostly: Vec<usize> = (1..256).filter(|&k| inside[k] > 0 && inside[k] * 2 >= area[k]).collect();
            let across = (1..256).filter(|&k| inside[k] > 0).max_by_key(|&k| inside[k]);
            let (chosen, whole) = match (mostly.is_empty(), across) {
                (false, _) => (mostly, true),
                (true, Some(k)) => (vec![k], false),
                (true, None) => return Ok(InBox::Nothing),
            };
            // SAFETY: a fresh index set of the chosen labels.
            let set: Retained<AnyObject> = unsafe {
                let set: Retained<AnyObject> = msg_send![class!(NSMutableIndexSet), indexSet];
                for k in chosen {
                    let _: () = msg_send![&*set, addIndex: k];
                }
                set
            };
            let plane = mask_of(&found, &set, &handler)?;
            Ok(if whole { InBox::Inside(plane) } else { InBox::Across(plane) })
        })
    }

    /// The mask of some of an observation's subjects, at the image's own size.
    fn mask_of(found: &AnyObject, instances: &AnyObject, handler: &AnyObject) -> Result<Plane, String> {
        // SAFETY: the observation, an index set of its instances and the handler it came from;
        // the buffer is returned retained (create rule) and released here.
        unsafe {
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let buffer: *mut PixelBuffer = msg_send![
                found,
                generateScaledMaskForImageForInstances: instances,
                fromRequestHandler: handler,
                error: &mut error as *mut *mut AnyObject
            ];
            if buffer.is_null() {
                return Err(failed(&described(error)));
            }
            let read = numbers(buffer);
            let byte = CVPixelBufferGetPixelFormatType(buffer) == ONE_BYTE;
            CVPixelBufferRelease(buffer);
            let (w, h, mut v) = read.ok_or_else(|| failed("the mask came back in a form not known here"))?;
            if byte {
                v.iter_mut().for_each(|v| *v /= 255.0);
            }
            v.iter_mut().for_each(|v| *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
            Ok(Plane { w, h, v })
        }
    }

    /// The people in a photo as one mask (at the size Vision's model works at), and, when
    /// `with_faces`, their faces with the outlines in the pixels of an image `to` in size.
    pub(super) fn people(rgb: &[u8], w: usize, h: usize, with_faces: bool, to: (usize, usize)) -> Result<(Plane, Vec<Face>), String> {
        autoreleasepool(|_| {
            let handler = handler(rgb, w, h)?;
            let person = request(PERSON, 1)?;
            // SAFETY: the accurate quality level is 0; the mask is asked for as one byte a pixel.
            unsafe {
                let _: () = msg_send![&*person, setQualityLevel: 0usize];
                let _: () = msg_send![&*person, setOutputPixelFormat: ONE_BYTE];
            }
            let landmarks = if with_faces { Some(request(LANDMARKS, 3)?) } else { None };
            match &landmarks {
                Some(landmarks) => perform(&handler, &[&person, landmarks])?,
                None => perform(&handler, &[&person])?,
            }
            let mask = results(&person).into_iter().next().and_then(|found| {
                // SAFETY: a pixel buffer observation; the buffer is the observation's own.
                unsafe {
                    let buffer: *mut PixelBuffer = msg_send![&*found, pixelBuffer];
                    numbers(buffer)
                }
            });
            let (pw, ph, mut v) = mask.ok_or_else(|| failed("no mask of people came back"))?;
            v.iter_mut().for_each(|v| *v = (*v / 255.0).clamp(0.0, 1.0));
            let faces = landmarks.map_or_else(Vec::new, |request| results(&request).iter().map(|found| face(found, to)).collect());
            Ok((Plane { w: pw, h: ph, v }, faces))
        })
    }

    /// A face observation's box and outlines, in the pixels of an image `to` in size (Vision
    /// counts from the bottom left; here it is from the top left).
    fn face(found: &AnyObject, to: (usize, usize)) -> Face {
        let (w, h) = (to.0 as f64, to.1 as f64);
        // SAFETY: plain property reads on a face observation and its landmark regions; the
        // points belong to the region and are copied out before it goes.
        unsafe {
            let bounds: Rect = msg_send![found, boundingBox];
            let mut face = Face {
                bounds: [
                    (bounds.origin.x * w) as f32,
                    ((1.0 - bounds.origin.y - bounds.size.height) * h) as f32,
                    ((bounds.origin.x + bounds.size.width) * w) as f32,
                    ((1.0 - bounds.origin.y) * h) as f32,
                ],
                ..Face::default()
            };
            let marks: Option<Retained<AnyObject>> = msg_send![found, landmarks];
            let Some(marks) = marks else { return face };
            let outline = |region: Option<Retained<AnyObject>>| -> Vec<[f32; 2]> {
                let Some(region) = region else { return Vec::new() };
                let count: usize = msg_send![&*region, pointCount];
                let points: *const Point = msg_send![&*region, pointsInImageOfSize: Size { width: w, height: h }];
                if points.is_null() || count == 0 {
                    return Vec::new();
                }
                std::slice::from_raw_parts(points, count).iter().map(|p| [p.x as f32, (h - p.y) as f32]).collect()
            };
            face.contour = outline(msg_send![&*marks, faceContour]);
            face.eyes = [outline(msg_send![&*marks, leftEye]), outline(msg_send![&*marks, rightEye])];
            face.brows = [outline(msg_send![&*marks, leftEyebrow]), outline(msg_send![&*marks, rightEyebrow])];
            face.lips = outline(msg_send![&*marks, outerLips]);
            face
        }
    }
}

/// Without Vision there are no models to ask.
#[cfg(not(target_os = "macos"))]
mod vision {
    use super::Plane;
    use super::people::Face;

    pub(super) enum InBox {
        #[allow(dead_code)]
        Inside(Plane),
        #[allow(dead_code)]
        Across(Plane),
        Nothing,
    }

    pub(super) fn finds_subjects() -> bool {
        false
    }

    pub(super) fn finds_people() -> bool {
        false
    }

    pub(super) fn finds_faces() -> bool {
        false
    }

    pub(super) fn subject(_rgb: &[u8], _w: usize, _h: usize) -> Result<Option<Plane>, String> {
        Err("Finding a subject takes macOS".into())
    }

    pub(super) fn subject_in(_rgb: &[u8], _w: usize, _h: usize, _rect: [f32; 4]) -> Result<InBox, String> {
        Ok(InBox::Nothing)
    }

    pub(super) fn people(_rgb: &[u8], _w: usize, _h: usize, _faces: bool, _to: (usize, usize)) -> Result<(Plane, Vec<Face>), String> {
        Err("Finding people takes macOS".into())
    }
}

/// A 16-bit float (IEEE 754 half precision) as an `f32`.
fn half(bits: u16) -> f32 {
    let (sign, exponent, fraction) = ((bits >> 15) as u32, ((bits >> 10) & 0x1f) as u32, (bits & 0x3ff) as u32);
    let value = match exponent {
        0 => fraction as f32 * 2f32.powi(-24),
        31 => {
            if fraction == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1.0 + fraction as f32 / 1024.0) * 2f32.powi(exponent as i32 - 15),
    };
    if sign == 1 { -value } else { value }
}

// ---------------------------------------------------------------------------------------------
// Depth a file carries
// ---------------------------------------------------------------------------------------------

/// What a file's depth data measures.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Measure {
    /// One over distance: larger is nearer.
    Disparity,
    /// Distance: larger is farther.
    Depth,
}

/// A depth map out of stored numbers: 0 for the nearest thing in the photo, 255 for the
/// farthest, evenly spaced in disparity (one over distance), which is how such maps are
/// stored and looked at. A number that isn't one (a hole in the map) counts as far away.
/// `None` when the numbers say nothing: none valid, or all the same.
fn nearness(values: &[f32], w: usize, h: usize, measure: Measure) -> Option<Plane> {
    if w == 0 || h == 0 || values.len() != w * h {
        return None;
    }
    let disparity: Vec<f32> = values
        .iter()
        .map(|&v| match measure {
            Measure::Disparity if v.is_finite() && v >= 0.0 => v,
            Measure::Depth if v.is_finite() && v > 0.0 => 1.0 / v,
            _ => f32::NAN,
        })
        .collect();
    let mut known: Vec<f32> = disparity.iter().copied().filter(|v| v.is_finite()).collect();
    if known.is_empty() {
        return None;
    }
    known.sort_by(f32::total_cmp);
    // A stray pixel or two doesn't set the range.
    let (near, far) = (known[(known.len() - 1) * 995 / 1000], known[(known.len() - 1) * 5 / 1000]);
    if near - far <= f32::EPSILON * near.abs().max(1.0) {
        return None;
    }
    let v = disparity.iter().map(|&d| if d.is_finite() { ((near - d) / (near - far)).clamp(0.0, 1.0) } else { 1.0 }).collect();
    Some(Plane { w, h, v })
}

/// Turn a plane stored as the camera held it the way the photo is shown, by its EXIF
/// orientation (1–8), as the decoder does for the photo itself.
fn upright(plane: Plane, orientation: u32) -> Plane {
    if !(2..=8).contains(&orientation) {
        return plane;
    }
    let (w, h) = (plane.w, plane.h);
    let (ow, oh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = Plane::new(ow, oh);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            out.v[y * ow + x] = plane.v[sy * w + sx];
        }
    }
    out
}

/// Depth and disparity as ImageIO hands them over from a file.
#[cfg(target_os = "macos")]
mod stored {
    use std::ffi::c_void;
    use std::path::Path;

    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::data::CFData;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryGetValue, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use core_foundation::url::{CFURL, CFURLRef};
    use objc2::rc::autoreleasepool;

    use super::{Map, Measure, map_size, nearness, upright};

    type CGImageSourceRef = *const c_void;

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithURL(url: CFURLRef, options: CFDictionaryRef) -> CGImageSourceRef;
        fn CGImageSourceGetCount(isrc: CGImageSourceRef) -> usize;
        fn CGImageSourceGetPrimaryImageIndex(isrc: CGImageSourceRef) -> usize;
        fn CGImageSourceCopyPropertiesAtIndex(isrc: CGImageSourceRef, index: usize, options: CFDictionaryRef) -> CFDictionaryRef;
        fn CGImageSourceCopyAuxiliaryDataInfoAtIndex(isrc: CGImageSourceRef, index: usize, kind: CFStringRef) -> CFDictionaryRef;

        static kCGImageAuxiliaryDataTypeDisparity: CFStringRef;
        static kCGImageAuxiliaryDataTypeDepth: CFStringRef;
        static kCGImageAuxiliaryDataInfoData: CFStringRef;
        static kCGImageAuxiliaryDataInfoDataDescription: CFStringRef;
        static kCGImagePropertyOrientation: CFStringRef;
        static kCGImagePropertyPixelWidth: CFStringRef;
        static kCGImagePropertyPixelHeight: CFStringRef;
    }

    /// `kCVPixelFormatType_DisparityFloat16`, `…DisparityFloat32`, `…DepthFloat16`,
    /// `…DepthFloat32`, and one byte a pixel.
    const DISPARITY_HALF: u32 = u32::from_be_bytes(*b"hdis");
    const DISPARITY_FLOAT: u32 = u32::from_be_bytes(*b"fdis");
    const DEPTH_HALF: u32 = u32::from_be_bytes(*b"hdep");
    const DEPTH_FLOAT: u32 = u32::from_be_bytes(*b"fdep");
    const ONE_BYTE: u32 = u32::from_be_bytes(*b"L008");

    fn value(dict: &CFDictionary, key: CFStringRef) -> Option<CFType> {
        // SAFETY: a live dictionary and key; the value is borrowed, so it is retained here.
        unsafe {
            let v = CFDictionaryGetValue(dict.as_concrete_TypeRef(), key as *const c_void);
            if v.is_null() { None } else { Some(CFType::wrap_under_get_rule(v)) }
        }
    }

    fn number(dict: &CFDictionary, key: CFStringRef) -> Option<f64> {
        value(dict, key)?.downcast::<CFNumber>()?.to_f64()
    }

    /// A number out of the description of the depth data, whose keys are plain words.
    fn described(dict: &CFDictionary, key: &'static str) -> Option<usize> {
        let n = number(dict, CFString::from_static_string(key).as_concrete_TypeRef())?;
        (n >= 0.0 && n.is_finite()).then_some(n as usize)
    }

    pub(super) fn depth(path: &Path) -> Option<Map> {
        autoreleasepool(|_| {
            let url = CFURL::from_path(path, false)?;
            // SAFETY: a valid URL and no options; the result follows the create rule.
            let source = unsafe {
                let raw = CGImageSourceCreateWithURL(url.as_concrete_TypeRef(), std::ptr::null());
                if raw.is_null() {
                    return None;
                }
                CFType::wrap_under_create_rule(raw as CFTypeRef)
            };
            let pointer = source.as_CFTypeRef();
            // SAFETY: a live image source.
            let (count, primary) = unsafe { (CGImageSourceGetCount(pointer), CGImageSourceGetPrimaryImageIndex(pointer)) };
            if count == 0 {
                return None;
            }
            let index = if primary < count { primary } else { 0 };
            // Disparity is what cameras store; depth is the same thing the other way up.
            let kinds = unsafe { [(kCGImageAuxiliaryDataTypeDisparity, Measure::Disparity), (kCGImageAuxiliaryDataTypeDepth, Measure::Depth)] };
            let (info, kind) = kinds.into_iter().find_map(|(kind, measure)| {
                // SAFETY: a live source and a framework constant; the result follows the copy
                // rule and is nil when the file has no such data.
                let info = unsafe { CGImageSourceCopyAuxiliaryDataInfoAtIndex(pointer, index, kind) };
                (!info.is_null()).then(|| (unsafe { CFDictionary::wrap_under_create_rule(info) }, measure))
            })?;
            let data = value(&info, unsafe { kCGImageAuxiliaryDataInfoData })?.downcast::<CFData>()?;
            let about = value(&info, unsafe { kCGImageAuxiliaryDataInfoDataDescription })?.downcast::<CFDictionary>()?;
            let (w, h) = (described(&about, "Width")?, described(&about, "Height")?);
            let (stride, format) = (described(&about, "BytesPerRow")?, described(&about, "PixelFormat")? as u32);
            let values = numbers(data.bytes(), w, h, stride, format)?;
            // What the format says outranks which of the two it was filed under.
            let measure = match format {
                DEPTH_HALF | DEPTH_FLOAT => Measure::Depth,
                DISPARITY_HALF | DISPARITY_FLOAT => Measure::Disparity,
                _ => kind,
            };
            let plane = nearness(&values, w, h, measure)?;

            // Turned as the photo is, and brought to the size of the photo's map.
            // SAFETY: a live source; the properties follow the copy rule.
            let properties = unsafe {
                let p = CGImageSourceCopyPropertiesAtIndex(pointer, index, std::ptr::null());
                (!p.is_null()).then(|| CFDictionary::wrap_under_create_rule(p))
            };
            let read = |key: CFStringRef| properties.as_ref().and_then(|p| number(p, key));
            let orientation = read(unsafe { kCGImagePropertyOrientation }).map_or(1, |o| o as u32);
            let plane = upright(plane, orientation);
            let photo = read(unsafe { kCGImagePropertyPixelWidth }).zip(read(unsafe { kCGImagePropertyPixelHeight }));
            let (pw, ph) = match photo {
                Some((pw, ph)) if pw >= 1.0 && ph >= 1.0 => {
                    if (5..=8).contains(&orientation) {
                        (ph as usize, pw as usize)
                    } else {
                        (pw as usize, ph as usize)
                    }
                }
                _ => (plane.w, plane.h),
            };
            let (mw, mh) = map_size(pw, ph);
            Some(plane.resized(mw, mh).into_map())
        })
    }

    /// Write a grey photo `w` × `h` with `orientation`, carrying `disparity` (`dw` × `dh`,
    /// row by row) as its auxiliary data, as ImageIO itself lays such a file out.
    #[cfg(test)]
    pub(super) fn write_with_disparity(path: &Path, w: usize, h: usize, orientation: u32, disparity: &[f32], dw: usize, dh: usize) -> Result<(), String> {
        use foreign_types::ForeignType;

        #[link(name = "ImageIO", kind = "framework")]
        unsafe extern "C" {
            fn CGImageDestinationCreateWithURL(url: CFURLRef, kind: CFStringRef, count: usize, options: CFDictionaryRef) -> *const c_void;
            fn CGImageDestinationAddImage(destination: *const c_void, image: *const c_void, properties: CFDictionaryRef);
            fn CGImageDestinationAddAuxiliaryDataInfo(destination: *const c_void, kind: CFStringRef, info: CFDictionaryRef);
            fn CGImageDestinationFinalize(destination: *const c_void) -> bool;
        }
        let to_half = |v: f32| -> u16 {
            // Enough for ordinary positive numbers, which is all a test writes.
            let bits = v.to_bits();
            let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
            ((exponent.clamp(1, 30) as u16) << 10) | ((bits >> 13) & 0x3ff) as u16
        };
        autoreleasepool(|_| {
            let image = super::vision::image_of(&vec![128u8; w * h * 3], w, h)?;
            let url = CFURL::from_path(path, false).ok_or("no URL")?;
            let kind = CFString::new(if path.extension().is_some_and(|e| e == "heic") { "public.heic" } else { "public.jpeg" });
            // SAFETY: a valid URL and type; the result follows the create rule.
            let destination = unsafe {
                let raw = CGImageDestinationCreateWithURL(url.as_concrete_TypeRef(), kind.as_concrete_TypeRef(), 1, std::ptr::null());
                if raw.is_null() {
                    return Err("no destination for that type".to_string());
                }
                CFType::wrap_under_create_rule(raw as CFTypeRef)
            };
            let bytes: Vec<u8> = disparity.iter().flat_map(|v| to_half(*v).to_ne_bytes()).collect();
            let number = |n: usize| CFNumber::from(n as i64).as_CFType();
            let about = CFDictionary::from_CFType_pairs(&[
                (CFString::from_static_string("Width"), number(dw)),
                (CFString::from_static_string("Height"), number(dh)),
                (CFString::from_static_string("BytesPerRow"), number(dw * 2)),
                (CFString::from_static_string("PixelFormat"), number(DISPARITY_HALF as usize)),
            ]);
            // SAFETY: framework constants as keys, and live values of the documented types.
            unsafe {
                let key = |k: CFStringRef| CFString::wrap_under_get_rule(k);
                let info = CFDictionary::from_CFType_pairs(&[
                    (key(kCGImageAuxiliaryDataInfoData), CFData::from_buffer(&bytes).as_CFType()),
                    (key(kCGImageAuxiliaryDataInfoDataDescription), about.as_CFType()),
                ]);
                let properties = CFDictionary::from_CFType_pairs(&[(key(kCGImagePropertyOrientation), number(orientation as usize))]);
                CGImageDestinationAddImage(destination.as_CFTypeRef(), image.as_ptr().cast(), properties.as_concrete_TypeRef());
                CGImageDestinationAddAuxiliaryDataInfo(destination.as_CFTypeRef(), kCGImageAuxiliaryDataTypeDisparity, info.as_concrete_TypeRef());
                if CGImageDestinationFinalize(destination.as_CFTypeRef()) { Ok(()) } else { Err("the file couldn't be finished".into()) }
            }
        })
    }

    /// The numbers in depth data of `format`, row by row.
    fn numbers(bytes: &[u8], w: usize, h: usize, stride: usize, format: u32) -> Option<Vec<f32>> {
        let size = match format {
            DISPARITY_HALF | DEPTH_HALF => 2,
            DISPARITY_FLOAT | DEPTH_FLOAT => 4,
            ONE_BYTE => 1,
            _ => return None,
        };
        if w == 0 || h == 0 || stride < w * size || bytes.len() < (h - 1) * stride + w * size {
            return None;
        }
        let mut values = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = &bytes[y * stride..y * stride + w * size];
            match size {
                1 => values.extend(row.iter().map(|b| *b as f32)),
                2 => values.extend(row.chunks_exact(2).map(|b| super::half(u16::from_ne_bytes([b[0], b[1]])))),
                _ => values.extend(row.chunks_exact(4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))),
            }
        }
        Some(values)
    }
}

#[cfg(not(target_os = "macos"))]
mod stored {
    pub(super) fn depth(_path: &std::path::Path) -> Option<super::Map> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    /// Where the pictures a person is meant to look at are written. Not part of the product.
    const LOOK: &str = "/private/tmp/claude-501/-Users-sanjee-projects-laikav2/81136f99-1131-44bc-ad1c-b528d4f1c6c4/scratchpad/l27";
    const RAW_SAMPLES: &str = "/private/tmp/claude-501/-Users-sanjee-projects-laikav2/9cbb996c-ed56-4c69-a7f7-874a0b0a75d4/scratchpad/raw-samples";
    const THUMBNAILS: &str = "/System/Library/Desktop Pictures/.thumbnails";

    fn source_of(w: u32, h: u32, rgb: Vec<u8>) -> SourceImage {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, rgb).expect("three bytes a pixel"));
        SourceImage::from_dynamic(&image, u32::MAX)
    }

    /// A picture from a rule: for each pixel, where it is across and down (0–1) and its
    /// place in pixels.
    fn painted(w: u32, h: u32, colour: impl Fn(f32, f32, u32, u32) -> [f32; 3]) -> SourceImage {
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let c = colour((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, x, y);
                rgb.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
            }
        }
        source_of(w, h, rgb)
    }

    /// The same speck of noise for the same pixel, −0.5 to 0.5.
    fn grain(x: u32, y: u32) -> f32 {
        let mut n = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA6B);
        n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
        n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
        ((n ^ (n >> 15)) & 0xffff) as f32 / 65535.0 - 0.5
    }

    fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
        let t = t.clamp(0.0, 1.0);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
    }

    /// Rough ground: dark, with detail down to the pixel.
    fn ground(base: [f32; 3], x: u32, y: u32) -> [f32; 3] {
        let n = grain(x, y) * 0.16 + grain(x / 3, y / 3) * 0.1;
        base.map(|v| v + n)
    }

    /// Shaded balls on a soft, plain ground: each is centre x, centre y and radius (as
    /// fractions of the width, the height and the height) and a colour.
    fn balls(w: u32, h: u32, balls: &[(f32, f32, f32, [f32; 3])]) -> SourceImage {
        painted(w, h, |fx, fy, _, _| {
            let shade = 0.62 + 0.18 * fy;
            let mut c = [shade * 1.02, shade, shade * 0.95];
            for &(cx, cy, r, colour) in balls {
                let (nx, ny) = ((fx - cx) * w as f32 / (r * h as f32), (fy - cy) / r);
                let d = nx * nx + ny * ny;
                if d < 1.0 {
                    let light = (0.35 + 0.75 * (-0.4 * nx - 0.5 * ny + 0.75 * (1.0 - d).sqrt())).clamp(0.0, 1.2);
                    c = colour.map(|v| v * light);
                } else {
                    // Its shadow on the ground.
                    let (sx, sy) = (nx / 1.1, (fy - cy - r * 1.02) / (r * 0.18));
                    c = c.map(|v| v * (1.0 - 0.35 * (-(sx * sx + sy * sy)).exp()));
                }
            }
            c
        })
    }

    const RED: [f32; 3] = [0.85, 0.15, 0.12];
    const BLUE: [f32; 3] = [0.1, 0.3, 0.85];

    /// How much of the frame a map covers, and how well it agrees with `truth` (the area
    /// both cover over the area either covers).
    fn against(map: &Map, truth: impl Fn(f32, f32) -> bool) -> (f32, f32) {
        let (mut both, mut either, mut cover) = (0.0f32, 0.0f32, 0.0f32);
        for y in 0..map.height {
            for x in 0..map.width {
                let m = map.data[(y * map.width + x) as usize] as f32 / 255.0;
                let t = if truth((x as f32 + 0.5) / map.width as f32, (y as f32 + 0.5) / map.height as f32) { 1.0 } else { 0.0 };
                both += m.min(t);
                either += m.max(t);
                cover += m;
            }
        }
        (cover / (map.width * map.height) as f32, both / either.max(1e-6))
    }

    fn at(map: &Map, fx: f32, fy: f32) -> u8 {
        let (x, y) = (((fx * map.width as f32) as u32).min(map.width - 1), ((fy * map.height as f32) as u32).min(map.height - 1));
        map.data[(y * map.width + x) as usize]
    }

    fn in_ball(fx: f32, fy: f32, (w, h): (u32, u32), (cx, cy, r): (f32, f32, f32)) -> bool {
        let (nx, ny) = ((fx - cx) * w as f32 / (r * h as f32), (fy - cy) / r);
        nx * nx + ny * ny < 1.0
    }

    #[test]
    fn what_is_asked_for_has_a_name_that_reads_back() {
        let all = [Detect::Subject, Detect::Sky, Detect::Background, Detect::Object { rect: [0.1, 0.25, 0.6, 0.9] }];
        for what in all.into_iter().chain(Part::ALL.map(Detect::Person)) {
            assert_eq!(Detect::from_key(&what.key()), Some(what), "{}", what.key());
        }
        assert_eq!(Detect::Object { rect: [0.1, 0.25, 0.6, 0.9] }.key(), "object-1000-2500-6000-9000");
        assert_eq!((Detect::from_key("person-nose"), Detect::from_key("object-1-2-3"), Detect::from_key("object-1-2-3-4-5"), Detect::from_key("")), (None, None, None, None));
    }

    // -- the subject, the background and an object in a box ----------------------------------

    #[test]
    fn a_subject_on_plain_ground_is_found_and_the_background_is_the_rest() {
        if !supported(&Detect::Subject) {
            return;
        }
        let ball = (0.5, 0.5, 0.28);
        let source = balls(900, 600, &[(ball.0, ball.1, ball.2, RED)]);
        let subject = detect(&Detect::Subject, &source).unwrap();
        assert_eq!((subject.width, subject.height), (900, 600));
        let (cover, agreement) = against(&subject, |fx, fy| in_ball(fx, fy, (900, 600), ball));
        println!("subject: covers {:.1}% of the frame, agrees {agreement:.3} with the ball", cover * 100.0);
        assert!(agreement > 0.9, "the subject is the ball and little else: {agreement}");
        assert_eq!((at(&subject, 0.5, 0.5), at(&subject, 0.05, 0.1), at(&subject, 0.95, 0.9)), (255, 0, 0));

        let background = detect(&Detect::Background, &source).unwrap();
        assert_eq!(background.data.len(), subject.data.len());
        for (b, s) in background.data.iter().zip(&subject.data) {
            assert!((*b as i32 + *s as i32 - 255).abs() <= 1, "the background is what the subject is not");
        }
    }

    #[test]
    fn a_box_picks_the_figure_it_is_drawn_round() {
        let what = Detect::Object { rect: [0.05, 0.2, 0.5, 0.8] };
        if !supported(&what) || !supported(&Detect::Subject) {
            return;
        }
        let (left, right) = ((0.27, 0.5, 0.2), (0.74, 0.52, 0.17));
        let source = balls(900, 600, &[(left.0, left.1, left.2, RED), (right.0, right.1, right.2, BLUE)]);
        let one = detect(&what, &source).unwrap();
        let (_, agreement) = against(&one, |fx, fy| in_ball(fx, fy, (900, 600), left));
        assert!(agreement > 0.9, "the box round the red ball finds the red ball: {agreement}");
        assert_eq!((at(&one, left.0, left.1), at(&one, right.0, right.1)), (255, 0));

        let other = detect(&Detect::Object { rect: [0.55, 0.25, 0.95, 0.8] }, &source).unwrap();
        let (_, agreement) = against(&other, |fx, fy| in_ball(fx, fy, (900, 600), right));
        assert!(agreement > 0.9, "and the box round the blue one, the blue one: {agreement}");

        // A box on bare ground holds nothing.
        assert_eq!(detect(&Detect::Object { rect: [0.4, 0.02, 0.6, 0.2] }, &source), Err(NO_OBJECT.into()));
        assert_eq!(detect(&Detect::Object { rect: [0.3, 0.3, 0.3, 0.9] }, &source), Err("That box is empty".into()));
    }

    #[test]
    fn a_box_is_cut_out_by_colour_when_there_is_nothing_else_to_go_by() {
        // A flat orange tile on grey: the colour cut alone, without Vision.
        let tile = |fx: f32, fy: f32| (0.4..0.7).contains(&fx) && (0.3..0.75).contains(&fy);
        let source = painted(600, 400, |fx, fy, x, y| if tile(fx, fy) { [0.9, 0.5, 0.1] } else { [0.5 + grain(x, y) * 0.02; 3] });
        let picture = Picture::of(&source, 600, 400);
        let found = cut::object(&picture, [0.33, 0.22, 0.78, 0.83]).expect("the tile stands out").into_map();
        let (_, agreement) = against(&found, tile);
        assert!(agreement > 0.93, "the cut is the tile: {agreement}");
        // Bare ground in the box: nothing to cut out.
        assert!(cut::object(&picture, [0.05, 0.1, 0.3, 0.6]).is_none());
        // Nor does a slow change of light across a wall make a thing of the box.
        let wall = painted(600, 400, |fx, fy, _, _| [0.55 + 0.3 * fx - 0.1 * fy, 0.52 + 0.3 * fx - 0.1 * fy, 0.45 + 0.3 * fx - 0.1 * fy]);
        assert!(cut::object(&Picture::of(&wall, 600, 400), [0.3, 0.3, 0.7, 0.7]).is_none());
    }

    // -- sky ---------------------------------------------------------------------------------

    /// A ridge across the frame: how far down it is at each place across.
    fn ridge(fx: f32) -> f32 {
        0.55 + 0.08 * (fx * 7.0).sin() + 0.03 * (fx * 23.0 + 1.0).sin()
    }

    fn blue_sky_over_a_ridge(w: u32, h: u32) -> SourceImage {
        painted(w, h, |fx, fy, x, y| {
            if fy < ridge(fx) { mix([0.20, 0.42, 0.80], [0.62, 0.78, 0.95], fy / ridge(fx)) } else { ground([0.16, 0.2, 0.12], x * 1024 / w, y * 1024 / w) }
        })
    }

    #[test]
    fn a_blue_sky_is_found_down_to_the_ridge() {
        let sky = detect(&Detect::Sky, &blue_sky_over_a_ridge(1200, 800)).unwrap();
        assert_eq!((sky.width, sky.height), (1024, 683));
        let (cover, agreement) = against(&sky, |fx, fy| fy < ridge(fx));
        println!("blue sky: covers {:.1}%, agrees {agreement:.3}", cover * 100.0);
        assert!(agreement >= 0.97, "sky above the ridge and none below: {agreement}");
        for fx in [0.1, 0.35, 0.6, 0.9] {
            assert_eq!((at(&sky, fx, ridge(fx) - 0.03), at(&sky, fx, ridge(fx) + 0.03)), (255, 0), "at {fx}");
        }
    }

    #[test]
    fn a_sunset_is_sky_from_navy_to_the_glow_and_the_skyline_stands_out_of_it() {
        // Black land with two towers, under navy turning violet, orange and then pale gold.
        let skyline = |fx: f32| if (0.2..0.3).contains(&fx) { 0.5 } else if (0.6..0.68).contains(&fx) { 0.38 } else { 0.7 };
        let source = painted(900, 600, |fx, fy, x, y| {
            if fy >= skyline(fx) {
                return [0.03 + grain(x, y) * 0.02; 3];
            }
            let t = fy / 0.7;
            match t {
                t if t < 0.5 => mix([0.08, 0.10, 0.30], [0.45, 0.25, 0.50], t / 0.5),
                t if t < 0.8 => mix([0.45, 0.25, 0.50], [0.95, 0.50, 0.25], (t - 0.5) / 0.3),
                t => mix([0.95, 0.50, 0.25], [1.0, 0.85, 0.45], (t - 0.8) / 0.2),
            }
        });
        let sky = detect(&Detect::Sky, &source).unwrap();
        let (cover, agreement) = against(&sky, |fx, fy| fy < skyline(fx));
        println!("sunset: covers {:.1}%, agrees {agreement:.3}", cover * 100.0);
        assert!(agreement >= 0.95, "{agreement}");
        assert_eq!((at(&sky, 0.25, 0.45), at(&sky, 0.25, 0.55), at(&sky, 0.64, 0.5), at(&sky, 0.45, 0.6)), (255, 0, 0, 255));
    }

    #[test]
    fn an_overcast_sky_is_found_over_a_horizon_that_is_not_level() {
        let horizon = |fx: f32| 0.4 + 0.15 * fx;
        let source = painted(900, 600, |fx, fy, x, y| {
            if fy < horizon(fx) {
                let v = 0.84 + 0.02 * (fx * 5.0 + fy * 3.0).sin();
                [v - 0.01, v, v + 0.02]
            } else {
                ground([0.22, 0.27, 0.14], x, y)
            }
        });
        let sky = detect(&Detect::Sky, &source).unwrap();
        let (cover, agreement) = against(&sky, |fx, fy| fy < horizon(fx));
        println!("overcast: covers {:.1}%, agrees {agreement:.3}", cover * 100.0);
        assert!(agreement >= 0.97, "{agreement}");
    }

    #[test]
    fn a_lake_the_colour_of_the_sky_is_not_sky() {
        // Sky, a band of trees, and water below that mirrors the sky.
        let blue = |t: f32| mix([0.25, 0.45, 0.82], [0.6, 0.76, 0.94], t);
        let source = painted(900, 600, |fx, fy, x, y| {
            let trees = 0.4 + 0.02 * (fx * 40.0).sin();
            if fy < trees {
                blue(fy / 0.4)
            } else if fy < 0.55 {
                ground([0.1, 0.2, 0.08], x, y)
            } else {
                blue((1.0 - fy) / 0.45)
            }
        });
        let sky = detect(&Detect::Sky, &source).unwrap();
        let (_, agreement) = against(&sky, |fx, fy| fy < 0.4 + 0.02 * (fx * 40.0).sin());
        assert!(agreement >= 0.95, "{agreement}");
        let lake: u32 = (0..sky.width * sky.height).filter(|i| i / sky.width > sky.height * 6 / 10).map(|i| sky.data[i as usize] as u32).sum();
        assert_eq!(lake, 0, "none of the lake is taken for sky");
    }

    #[test]
    fn a_photo_without_sky_has_none() {
        // Rock to the top of the frame, and a dark room.
        let rock = painted(900, 600, |_, _, x, y| ground([0.45, 0.4, 0.33], x, y));
        assert_eq!(detect(&Detect::Sky, &rock), Err(NO_SKY.into()));
        let leaves = painted(600, 600, |_, _, x, y| ground([0.2, 0.42, 0.12], x, y));
        assert_eq!(detect(&Detect::Sky, &leaves), Err(NO_SKY.into()));
    }

    // -- the map's shape ---------------------------------------------------------------------

    #[test]
    fn a_map_has_the_photos_shape_and_is_no_longer_than_the_map_edge() {
        assert_eq!((map_size(6000, 4000), map_size(4000, 6000), map_size(1024, 768), map_size(300, 200), map_size(5000, 3)), ((1024, 683), (683, 1024), (1024, 768), (300, 200), (1024, 1)));
        // A tall photo gives a tall map, the right way up: sky at the top of it.
        let tall = detect(&Detect::Sky, &blue_sky_over_a_ridge(600, 1500)).unwrap();
        assert_eq!((tall.width, tall.height, tall.data.len()), (410, 1024, 410 * 1024));
        assert_eq!((at(&tall, 0.5, 0.1), at(&tall, 0.5, 0.9)), (255, 0));
        // A small one keeps its own size.
        let small = detect(&Detect::Sky, &blue_sky_over_a_ridge(300, 200)).unwrap();
        assert_eq!((small.width, small.height), (300, 200));
        if supported(&Detect::Subject) {
            let subject = detect(&Detect::Subject, &balls(800, 2000, &[(0.5, 0.3, 0.12, RED)])).unwrap();
            assert_eq!((subject.width, subject.height), (410, 1024));
            assert_eq!((at(&subject, 0.5, 0.3), at(&subject, 0.5, 0.7)), (255, 0), "the ball is in the upper half of the map too");
        }
        let nothing = source_of(0, 0, Vec::new());
        assert!(detect(&Detect::Sky, &nothing).is_err());
    }

    #[test]
    fn resizing_keeps_things_where_they_are() {
        // A bright square shrunk and enlarged stays centred on the same place.
        let (w, h) = (64, 48);
        let square: Vec<f32> = (0..w * h).map(|i| if (16..32).contains(&(i % w)) && (12..24).contains(&(i / w)) { 1.0 } else { 0.0 }).collect();
        for (dw, dh) in [(32, 24), (128, 96), (64, 48), (20, 15)] {
            let out = resample(w, h, 1, dw, dh, |i| square[i]);
            let total: f32 = out.iter().sum();
            let cx = out.iter().enumerate().map(|(i, v)| ((i % dw) as f32 + 0.5) / dw as f32 * v).sum::<f32>() / total;
            let cy = out.iter().enumerate().map(|(i, v)| ((i / dw) as f32 + 0.5) / dh as f32 * v).sum::<f32>() / total;
            assert!((cx - 0.375).abs() < 0.004 && (cy - 0.375).abs() < 0.004, "{dw}×{dh}: centre at {cx}, {cy}");
            assert!((total / (dw * dh) as f32 - 1.0 / 16.0).abs() < 0.003, "{dw}×{dh}: the same share of the frame");
        }
    }

    // -- people ------------------------------------------------------------------------------

    #[test]
    fn an_outline_is_filled_with_soft_edges() {
        let mut plane = Plane::new(32, 32);
        fill_polygon(&mut plane, &[[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]]);
        assert!((plane.v.iter().sum::<f32>() - 100.0).abs() < 1e-3);
        assert_eq!((plane.v[15 * 32 + 15], plane.v[15 * 32 + 9], plane.v[9 * 32 + 15], plane.v[20 * 32 + 20]), (1.0, 0.0, 0.0, 0.0));
        // Half a pixel across: the pixels along that edge are half covered.
        let mut plane = Plane::new(32, 32);
        fill_polygon(&mut plane, &[[10.5, 10.0], [20.0, 10.0], [20.0, 20.0], [10.5, 20.0]]);
        assert!((plane.v[15 * 32 + 10] - 0.5).abs() < 1e-4 && plane.v[15 * 32 + 11] == 1.0);
        // A triangle covers half its box, whichever way round it is drawn, and off-frame parts are left out.
        for points in [[[4.0, 4.0], [28.0, 4.0], [4.0, 28.0]], [[4.0, 28.0], [28.0, 4.0], [4.0, 4.0]]] {
            let mut plane = Plane::new(32, 32);
            fill_polygon(&mut plane, &points);
            assert!((plane.v.iter().sum::<f32>() - 288.0).abs() < 3.0, "{}", plane.v.iter().sum::<f32>());
        }
        let mut plane = Plane::new(32, 32);
        fill_polygon(&mut plane, &[[-10.0, -10.0], [16.0, -10.0], [16.0, 50.0], [-10.0, 50.0]]);
        assert!((plane.v.iter().sum::<f32>() - 16.0 * 32.0).abs() < 1e-2);
        fill_polygon(&mut plane, &[[1.0, 1.0], [2.0, 2.0]]);
        feather(&mut plane, 2);
        assert!(plane.v[16 * 32 + 15] > 0.3 && plane.v[16 * 32 + 15] < 0.7 && plane.v[16 * 32 + 8] > 0.99 && plane.v[16 * 32 + 24] < 0.01);
    }

    #[test]
    fn skin_is_told_by_the_faces_own_colour_in_light_and_in_shade() {
        // A face's worth of skin with some variation, as the face region would give it.
        let skin = [0.86, 0.66, 0.54];
        let source = painted(64, 64, |_, _, x, y| skin.map(|v| v * (1.0 + grain(x, y) * 0.2) + grain(y, x) * 0.02));
        let picture = Picture::of(&source, 64, 64);
        let colour = people::skin_of(&picture, |_| true).unwrap();
        let like = |c: [f32; 3]| people::skin_like(&colour, c);
        assert!(like(skin) > 0.95 && like(skin.map(|v| v * 0.6)) > 0.9, "the same skin in shade: {}", like(skin.map(|v| v * 0.6)));
        assert!(like([0.2, 0.3, 0.7]) < 0.01 && like([0.9, 0.9, 0.9]) < 0.05 && like([0.3, 0.6, 0.2]) < 0.01, "cloth, a wall and leaves are not skin");
        assert!(like([0.02, 0.015, 0.012]) < 0.05, "nor is near-black");
        // Too few samples say nothing.
        assert!(people::skin_of(&picture, |i| i < 10).is_none());

        // Hair is told by brightness as well as colour.
        let hair = [0.2, 0.13, 0.09];
        let samples: Vec<[f32; 3]> = (0..400).map(|i| hair.map(|v| v + grain(i, 7) * 0.05)).collect();
        let colour = people::hair_of(&samples).unwrap();
        assert!(people::hair_like(&colour, hair) > 0.95);
        assert!(people::hair_like(&colour, skin) < 0.01 && people::hair_like(&colour, [0.16, 0.27, 0.55]) < 0.01);
    }

    /// A drawn head and shoulders, 900 × 1100: what is painted where, for the tests to check
    /// against. Not a photograph of anyone.
    struct Portrait {
        source: SourceImage,
        /// Everything that is the person.
        person: Plane,
    }

    const SKIN: [f32; 3] = [0.88, 0.67, 0.54];
    const SHADE: [f32; 3] = [0.77, 0.55, 0.42];
    const HAIR: [f32; 3] = [0.2, 0.13, 0.09];
    const SHIRT: [f32; 3] = [0.16, 0.27, 0.55];

    fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32, from: f32, to: f32) -> Vec<[f32; 2]> {
        (0..=48).map(|i| (from + (to - from) * i as f32 / 48.0).to_radians()).map(|a| [cx + rx * a.cos(), cy + ry * a.sin()]).collect()
    }

    fn portrait() -> Portrait {
        let (w, h) = (900usize, 1100usize);
        let mut rgb = vec![[0.66f32, 0.7, 0.73]; w * h];
        let mut person = Plane::new(w, h);
        let mut paint = |outline: &[[f32; 2]], colour: [f32; 3], of_person: bool| {
            let mut shape = Plane::new(w, h);
            fill_polygon(&mut shape, outline);
            for (i, cover) in shape.v.iter().enumerate() {
                rgb[i] = mix(rgb[i], colour, *cover);
                if of_person {
                    person.v[i] = person.v[i].max(*cover);
                }
            }
        };
        let whole = |cx, cy, rx, ry| ellipse(cx, cy, rx, ry, 0.0, 360.0);
        paint(&whole(450.0, 1110.0, 330.0, 290.0), SHIRT, true);
        paint(&[[370.0, 700.0], [530.0, 700.0], [530.0, 880.0], [370.0, 880.0]], SHADE, true);
        paint(&whole(450.0, 425.0, 220.0, 275.0), HAIR, true);
        paint(&whole(450.0, 495.0, 180.0, 265.0), SKIN, true);
        paint(&whole(270.0, 490.0, 25.0, 50.0), SHADE, true);
        paint(&whole(630.0, 490.0, 25.0, 50.0), SHADE, true);
        // A fringe over the top of the forehead.
        paint(&ellipse(450.0, 365.0, 188.0, 195.0, 180.0, 360.0), HAIR, true);
        paint(&whole(450.0, 360.0, 160.0, 60.0), SKIN, true);
        for (a, b) in [([330.0, 425.0], [415.0, 410.0]), ([485.0, 410.0], [570.0, 425.0])] {
            paint(&[[a[0], a[1] - 7.0], [b[0], b[1] - 7.0], [b[0], b[1] + 7.0], [a[0], a[1] + 7.0]], [0.24, 0.16, 0.12], true);
        }
        for cx in [372.0, 528.0] {
            paint(&whole(cx, 475.0, 43.5, 21.5), [0.35, 0.24, 0.2], true);
            paint(&whole(cx, 475.0, 40.5, 18.5), [0.96, 0.96, 0.96], true);
            paint(&whole(cx, 475.0, 19.0, 19.0), [0.27, 0.39, 0.24], true);
            paint(&whole(cx, 475.0, 8.0, 8.0), [0.04, 0.04, 0.04], true);
        }
        paint(&[[450.0, 480.0], [425.0, 590.0], [475.0, 590.0]], SHADE, true);
        paint(&whole(434.0, 590.0, 12.0, 10.0), [0.59, 0.39, 0.31], true);
        paint(&whole(466.0, 590.0, 12.0, 10.0), [0.59, 0.39, 0.31], true);
        paint(&whole(450.0, 665.0, 65.0, 25.0), [0.75, 0.31, 0.31], true);
        paint(&[[385.0, 663.0], [515.0, 663.0], [515.0, 667.0], [385.0, 667.0]], [0.47, 0.16, 0.16], true);
        // Soften it as a lens would.
        let mut bytes = Vec::with_capacity(w * h * 3);
        let mut channels: Vec<Vec<f32>> = (0..3).map(|c| rgb.iter().map(|p| p[c]).collect()).collect();
        for channel in &mut channels {
            for _ in 0..2 {
                box_blur(channel, w, h, 2);
            }
        }
        for ((r, g), b) in channels[0].iter().zip(&channels[1]).zip(&channels[2]) {
            bytes.extend([r, g, b].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
        Portrait { source: source_of(w as u32, h as u32, bytes), person }
    }

    /// What each part of the drawn portrait must and must not cover: places as fractions
    /// of the frame.
    fn check_portrait(part: Part, map: &Map) {
        let p = |x: f32, y: f32| at(map, x / 900.0, y / 1100.0);
        let (cheek, forehead, chin, eye, lips, crown, temple_hair, neck, ear, shirt, wall) =
            (p(350.0, 570.0), p(450.0, 360.0), p(450.0, 725.0), p(372.0, 475.0), p(450.0, 652.0), p(450.0, 200.0), p(262.0, 330.0), p(450.0, 820.0), p(268.0, 490.0), p(450.0, 1000.0), p(80.0, 200.0));
        println!("{part:?}: cheek {cheek} forehead {forehead} chin {chin} eye {eye} lips {lips} crown {crown} temple hair {temple_hair} neck {neck} ear {ear} shirt {shirt} wall {wall}");
        match part {
            Part::Whole => {}
            Part::Face => {
                assert!(cheek > 240 && chin > 200 && eye > 240 && lips > 240 && forehead > 200, "the face is all of the face");
                assert!(crown == 0 && neck == 0 && shirt == 0 && wall == 0, "and nothing else");
            }
            Part::Eyes => assert!(eye > 200 && p(528.0, 475.0) > 200 && cheek == 0 && lips == 0 && forehead == 0 && crown == 0 && wall == 0),
            Part::Lips => assert!(lips > 200 && cheek == 0 && eye == 0 && chin == 0 && wall == 0),
            Part::Skin => {
                assert!(cheek > 240 && forehead > 240 && chin > 240 && neck > 200 && ear > 150, "skin is the face, the neck and the ears");
                assert!(eye < 40 && lips < 40 && crown == 0 && temple_hair == 0 && shirt == 0 && wall == 0, "less the eyes and lips, and no hair or cloth");
            }
            Part::Hair => {
                assert!(crown > 240 && temple_hair > 200, "hair is the hair");
                assert!(cheek == 0 && forehead == 0 && neck == 0 && shirt == 0 && wall == 0 && eye == 0, "and not the face or the shirt");
            }
        }
    }

    /// The portrait's face as Vision would mark it, from how it was drawn.
    fn drawn_face() -> people::Face {
        people::Face {
            bounds: [270.0, 300.0, 630.0, 760.0],
            // The jaw: round the lower half of the face, temple to temple.
            contour: ellipse(450.0, 495.0, 172.0, 255.0, 180.0, 0.0).into_iter().step_by(4).collect(),
            eyes: [ellipse(372.0, 475.0, 40.0, 18.0, 0.0, 360.0), ellipse(528.0, 475.0, 40.0, 18.0, 0.0, 360.0)],
            brows: [vec![[330.0, 425.0], [372.0, 410.0], [415.0, 410.0]], vec![[485.0, 410.0], [528.0, 410.0], [570.0, 425.0]]],
            lips: ellipse(450.0, 665.0, 65.0, 25.0, 0.0, 360.0),
        }
    }

    #[test]
    fn the_parts_of_a_drawn_face_are_found_from_its_outlines_and_colours() {
        let portrait = portrait();
        let picture = Picture::of(&portrait.source, 900, 1100);
        let face = drawn_face();
        for part in [Part::Face, Part::Eyes, Part::Lips, Part::Skin, Part::Hair] {
            let map = people::part(part, &picture, &portrait.person, std::slice::from_ref(&face)).unwrap().into_map();
            check_portrait(part, &map);
        }
        // A face with nothing but its box still has a face, and nothing asked of no face.
        let boxed = people::Face { bounds: face.bounds, ..people::Face::default() };
        let map = people::part(Part::Face, &picture, &portrait.person, &[boxed]).unwrap().into_map();
        assert!(at(&map, 0.5, 0.5) > 240 && at(&map, 0.5, 0.9) == 0);
        assert_eq!(people::part(Part::Eyes, &picture, &portrait.person, &[]).err(), Some(NO_FACE.into()));
        // Without the mask of people, the surroundings of the head stand in.
        let skin = people::part(Part::Skin, &picture, &Plane::new(900, 1100), std::slice::from_ref(&face)).unwrap().into_map();
        assert!(at(&skin, 350.0 / 900.0, 570.0 / 1100.0) > 240 && at(&skin, 80.0 / 900.0, 200.0 / 1100.0) == 0);
    }

    /// Vision's own face marks on the drawn portrait. Not a real face: this checks that the
    /// marks land where the picture has them (the right way up, in the map's pixels), not
    /// how well real faces are found.
    #[test]
    fn vision_marks_the_drawn_face_where_it_is() {
        if !supported(&Detect::Person(Part::Face)) {
            return;
        }
        let portrait = portrait();
        let parts = [Part::Face, Part::Eyes, Part::Lips, Part::Skin, Part::Hair];
        let found: Vec<_> = parts.iter().map(|part| detect(&Detect::Person(*part), &portrait.source)).collect();
        if found.iter().any(|map| map.is_err()) {
            println!("note: Vision sees no face in the drawing on this macOS ({:?}); nothing checked", found.iter().find_map(|m| m.as_ref().err()));
            return;
        }
        for (part, map) in parts.iter().zip(found) {
            let map = map.unwrap();
            assert_eq!((map.width, map.height), (838, 1024));
            check_portrait(*part, &map);
        }
    }

    #[test]
    fn a_photo_with_nobody_in_it_says_so() {
        if !supported(&Detect::Person(Part::Whole)) {
            return;
        }
        let source = balls(900, 600, &[(0.3, 0.5, 0.2, RED)]);
        assert_eq!(detect(&Detect::Person(Part::Whole), &source), Err(NO_PERSON.into()));
        if supported(&Detect::Person(Part::Face)) {
            for part in [Part::Face, Part::Skin, Part::Hair, Part::Eyes, Part::Lips] {
                assert_eq!(detect(&Detect::Person(part), &source), Err(NO_PERSON.into()), "{part:?}");
            }
            // The requests themselves run: a mask of people (empty) and no faces come back.
            let (person, faces) = vision::people(&source.rgb, 900, 600, true, (900, 600)).unwrap();
            assert!(person.w > 0 && person.h > 0 && person.cover() < LEAST_COVER && faces.is_empty());
        }
    }

    // -- several at once ---------------------------------------------------------------------

    #[test]
    fn four_detections_at_once_give_what_each_gives_alone() {
        let ridge = blue_sky_over_a_ridge(900, 600);
        let two = balls(900, 600, &[(0.27, 0.5, 0.2, RED), (0.74, 0.52, 0.17, BLUE)]);
        let mut jobs: Vec<(Detect, &SourceImage)> = vec![(Detect::Sky, &ridge), (Detect::Object { rect: [0.05, 0.2, 0.5, 0.8] }, &two)];
        if supported(&Detect::Subject) {
            jobs.extend([(Detect::Subject, &two), (Detect::Background, &two)]);
        }
        if supported(&Detect::Person(Part::Face)) {
            jobs.push((Detect::Person(Part::Face), &two));
        }
        let alone: Vec<_> = jobs.iter().map(|(what, source)| detect(what, source)).collect();
        for round in 0..3 {
            let together: Vec<_> = std::thread::scope(|scope| {
                let running: Vec<_> = jobs.iter().map(|(what, source)| scope.spawn(move || detect(what, source))).collect();
                running.into_iter().map(|job| job.join().expect("a detection panicked")).collect()
            });
            for ((what, _), (one, other)) in jobs.iter().zip(alone.iter().zip(&together)) {
                match (one, other) {
                    (Ok(a), Ok(b)) => {
                        assert_eq!((a.width, a.height), (b.width, b.height));
                        let apart = a.data.iter().zip(&b.data).filter(|(p, q)| (**p as i32 - **q as i32).abs() > 8).count();
                        assert!(apart * 500 < a.data.len(), "{} (round {round}): {apart} pixels differ", what.key());
                    }
                    (a, b) => assert_eq!(a, b, "{} (round {round})", what.key()),
                }
            }
        }
    }

    // -- depth -------------------------------------------------------------------------------

    #[test]
    fn half_floats_are_read_right() {
        assert_eq!((half(0x3C00), half(0x4000), half(0xC000), half(0x3800), half(0x0000), half(0x3555)), (1.0, 2.0, -2.0, 0.5, 0.0, 0.333_251_95));
        assert_eq!((half(0x7C00), half(0x0001), half(0x7BFF)), (f32::INFINITY, 2f32.powi(-24), 65504.0));
        assert!(half(0x7E00).is_nan());
    }

    #[test]
    fn stored_depth_becomes_nearest_black_to_farthest_white() {
        // Disparity: larger is nearer. A ramp, with a hole in it.
        let mut values: Vec<f32> = (0..200).map(|i| 0.5 + 1.5 * (i % 20) as f32 / 19.0).collect();
        values[45] = f32::NAN;
        let plane = nearness(&values, 20, 10, Measure::Disparity).unwrap();
        assert_eq!((plane.w, plane.h), (20, 10));
        let map = plane.into_map();
        assert_eq!((map.data[19], map.data[0], map.data[45]), (0, 255, 255), "nearest is 0, farthest 255, and a hole counts as far");
        assert!(map.data.windows(2).take(19).all(|pair| pair[0] >= pair[1]), "and it runs evenly between");
        assert!((map.data[10] as i32 - 121).abs() <= 2, "evenly in disparity: {}", map.data[10]);
        // Depth in metres is the same thing the other way up: 1 m is nearer than 4 m.
        let metres: Vec<f32> = (0..200).map(|i| 1.0 + 3.0 * (i % 20) as f32 / 19.0).collect();
        let map = nearness(&metres, 20, 10, Measure::Depth).unwrap().into_map();
        assert_eq!((map.data[0], map.data[19]), (0, 255));
        assert!(map.data[10] > 160, "evenly in one over distance, so the middle distance is nearer the far end: {}", map.data[10]);
        // Nothing to say: all the same, none valid, or the wrong amount of it.
        assert!(nearness(&[2.0; 200], 20, 10, Measure::Disparity).is_none());
        assert!(nearness(&[f32::NAN; 200], 20, 10, Measure::Disparity).is_none());
        assert!(nearness(&[0.0, -1.0, f32::INFINITY, 0.0], 2, 2, Measure::Depth).is_none());
        assert!(nearness(&values, 20, 11, Measure::Disparity).is_none());
    }

    #[test]
    fn stored_depth_is_turned_the_way_the_photo_is() {
        // Stored 3 wide and 2 tall, numbered along its rows.
        let stored = || Plane { w: 3, h: 2, v: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0] };
        let turned = |orientation| {
            let plane = upright(stored(), orientation);
            ((plane.w, plane.h), plane.v.iter().map(|v| *v as u8).collect::<Vec<_>>())
        };
        assert_eq!(turned(1), ((3, 2), vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(turned(2), ((3, 2), vec![3, 2, 1, 6, 5, 4]));
        assert_eq!(turned(3), ((3, 2), vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(turned(4), ((3, 2), vec![4, 5, 6, 1, 2, 3]));
        assert_eq!(turned(5), ((2, 3), vec![1, 4, 2, 5, 3, 6]));
        // 6: the camera was turned a quarter clockwise, so the stored left edge is the top.
        assert_eq!(turned(6), ((2, 3), vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(turned(7), ((2, 3), vec![6, 3, 5, 2, 4, 1]));
        assert_eq!(turned(8), ((2, 3), vec![3, 6, 2, 5, 1, 4]));
        assert_eq!((turned(0), turned(9)), (turned(1), turned(1)));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-detect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn a_file_without_depth_has_none() {
        let plain = scratch("plain.jpg");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 3, y as u8 * 4, 90])).save(&plain).unwrap();
        assert_eq!(depth_in(&plain), None);
        assert_eq!(depth_in(&scratch("not-there.heic")), None);
        let text = scratch("notes.heic");
        std::fs::write(&text, b"not a picture").unwrap();
        assert_eq!(depth_in(&text), None);
        for name in ["Tree.heic", "Valley Light.heic"] {
            let path = PathBuf::from(THUMBNAILS).join(name);
            if path.exists() {
                assert_eq!(depth_in(&path), None, "{name}");
            }
        }
        let _ = std::fs::remove_file(plain);
        let _ = std::fs::remove_file(text);
    }

    /// Writes a photo with disparity in it through ImageIO and reads it back: the nearest
    /// this Mac comes to a Portrait photo. It checks the layout of the depth data as ImageIO
    /// itself writes and returns it, the turning and the scale; not a real camera's file.
    #[test]
    #[cfg(target_os = "macos")]
    fn depth_written_into_a_file_by_imageio_reads_back() {
        // The photo is stored 96 × 64 and shown turned (orientation 6): 64 × 96. Its depth is
        // stored 48 × 32: near (large disparity) on the stored left, which is the shown top.
        let (dw, dh) = (48usize, 32usize);
        let disparity: Vec<f32> = (0..dw * dh).map(|i| 2.0 - 1.5 * (i % dw) as f32 / (dw - 1) as f32).collect();
        for kind in ["heic", "jpg"] {
            let path = scratch(&format!("with-depth.{kind}"));
            if let Err(why) = stored::write_with_disparity(&path, 96, 64, 6, &disparity, dw, dh) {
                println!("note: ImageIO wouldn't write disparity into a .{kind} here ({why}); nothing checked");
                continue;
            }
            let Some(map) = depth_in(&path) else {
                println!("note: ImageIO wrote a .{kind} but gave no depth back from it; nothing checked");
                continue;
            };
            println!(".{kind}: depth read back as {}×{}", map.width, map.height);
            assert_eq!((map.width, map.height), (64, 96), "turned like the photo, and its size");
            let (top, bottom) = (at(&map, 0.5, 0.03), at(&map, 0.5, 0.97));
            assert!(top < 12 && bottom > 243, ".{kind}: near at the top ({top}), far at the bottom ({bottom})");
            let across: Vec<u8> = (0..8).map(|i| at(&map, (i as f32 + 0.5) / 8.0, 0.5)).collect();
            assert!(across.iter().all(|v| (*v as i32 - across[0] as i32).abs() <= 6), ".{kind}: the same along a row: {across:?}");
            assert!((at(&map, 0.5, 0.5) as i32 - 128).abs() <= 10, ".{kind}: evenly in between: {}", at(&map, 0.5, 0.5));
            let _ = std::fs::remove_file(path);
        }
    }

    // -- to look at, and to time -------------------------------------------------------------

    /// The photo beside itself with the mask tinted red and its edge drawn.
    fn overlay(source: &SourceImage, map: Option<&Map>) -> image::RgbImage {
        let (w, h) = (source.width, source.height);
        let mut out = image::RgbImage::from_pixel(w * 2 + 4, h, image::Rgb([30, 30, 30]));
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                let p = [source.rgb[i], source.rgb[i + 1], source.rgb[i + 2]];
                out.put_pixel(x, y, image::Rgb(p));
                let Some(map) = map else {
                    out.put_pixel(w + 4 + x, y, image::Rgb(p));
                    continue;
                };
                let cover = |x: u32, y: u32| map.data[((y * map.height / h).min(map.height - 1) * map.width + (x * map.width / w).min(map.width - 1)) as usize];
                let m = cover(x, y) as f32 / 255.0 * 0.55;
                let inside = cover(x, y) >= 128;
                let edge = (x + 1 < w && (cover(x + 1, y) >= 128) != inside) || (y + 1 < h && (cover(x, y + 1) >= 128) != inside);
                let tinted = [p[0] as f32 * (1.0 - m) + 255.0 * m, p[1] as f32 * (1.0 - m), p[2] as f32 * (1.0 - m)].map(|v| v as u8);
                out.put_pixel(w + 4 + x, y, image::Rgb(if edge { [255, 255, 0] } else { tinted }));
            }
        }
        out
    }

    /// Several overlays on one sheet, `columns` across, each scaled to `cell` pixels wide.
    fn contact_sheet(tiles: &[image::RgbImage], columns: u32, cell: u32) -> image::RgbImage {
        let scaled: Vec<image::RgbImage> =
            tiles.iter().map(|t| image::imageops::resize(t, cell, (t.height() * cell / t.width()).max(1), image::imageops::FilterType::Triangle)).collect();
        let tall = scaled.iter().map(|t| t.height()).max().unwrap_or(1) + 6;
        let mut sheet = image::RgbImage::from_pixel(columns * (cell + 6), (scaled.len() as u32).div_ceil(columns) * tall, image::Rgb([30, 30, 30]));
        for (i, tile) in scaled.iter().enumerate() {
            image::imageops::replace(&mut sheet, tile, ((i as u32 % columns) * (cell + 6)) as i64, ((i as u32 / columns) * tall) as i64);
        }
        sheet
    }

    /// The system's desktop pictures that are photographs of a place with sky in it.
    const LANDSCAPES: [&str; 23] = [
        "Big Sur Aerial", "Big Sur Dark", "Big Sur Horizon", "Big Sur Light", "Big Sur Mountains", "Big Sur Night Grasses", "Big Sur Road",
        "Catalina Clouds", "Catalina Coast", "Catalina Dark", "Catalina Evening", "Catalina Light", "Catalina Shoreline", "Catalina Silhouette",
        "Catalina Sunset", "Dome Dark", "Dome Light", "Peak Dark", "Peak Light", "Tree Dark", "Tree Light", "Valley Dark", "Valley Light",
    ];
    /// Photographs with no sky in them, and pictures that are no photograph.
    const NO_SKY_IN: [&str; 10] = [
        "Big Sur Coastline", "Big Sur Night Succulents", "Big Sur Shore Rocks", "Big Sur Waters Edge", "Catalina Rock", "Pro Black", "Radial Blue",
        "Studio Color", "Light Stream Red", "iMac Green",
    ];
    /// Drawings of places with a sky.
    const DRAWN: [&str; 8] =
        ["The Beach Light", "The Beach Dark", "The Cliffs Light", "The Cliffs Dark", "The Desert Light", "The Desert Dark", "The Lake Light", "The Lake Dark"];

    /// Runs Sky over the desktop pictures macOS ships (356 px thumbnails) and writes an
    /// overlay of each and contact sheets of them for a person to judge, with the cover and
    /// the time taken.
    #[test]
    #[ignore]
    fn sky_on_the_system_landscapes() {
        let out = PathBuf::from(LOOK).join("sky");
        std::fs::create_dir_all(&out).unwrap();
        for (set, names) in [("landscapes", &LANDSCAPES[..]), ("no-sky", &NO_SKY_IN[..]), ("drawn", &DRAWN[..])] {
            let mut tiles = Vec::new();
            for name in names {
                let path = PathBuf::from(THUMBNAILS).join(format!("{name}.heic"));
                let Ok(source) = crate::imaging::decode::decode_file(&path, None) else {
                    println!("{name:<26} not on this Mac");
                    continue;
                };
                let started = Instant::now();
                let found = detect(&Detect::Sky, &source);
                let took = started.elapsed();
                match &found {
                    Ok(map) => println!("{name:<26} {}×{}  sky {:5.1}%  {took:.0?}", source.width, source.height, against(map, |_, _| false).0 * 100.0),
                    Err(why) => println!("{name:<26} {}×{}  {why}  {took:.0?}", source.width, source.height),
                }
                let tile = overlay(&source, found.as_ref().ok());
                tile.save(out.join(format!("{name}.png"))).unwrap();
                tiles.push(tile);
            }
            for (i, part) in tiles.chunks(9).enumerate() {
                contact_sheet(part, 3, 716).save(out.join(format!("sheet-{set}-{}.png", i + 1))).unwrap();
            }
        }
        println!("overlays and contact sheets are in {}", out.display());
    }

    fn large_photos() -> Vec<(String, SourceImage)> {
        let mut paths = vec![PathBuf::from("/System/Library/Desktop Pictures/Sonoma.heic")];
        if let Ok(samples) = std::fs::read_dir(RAW_SAMPLES) {
            let mut raws: Vec<PathBuf> = samples.filter_map(|entry| Some(entry.ok()?.path())).collect();
            raws.sort();
            paths.extend(raws);
        }
        paths
            .into_iter()
            .filter_map(|path| {
                let source = crate::imaging::decode::decode_file(&path, Some(1800)).ok()?;
                Some((path.file_name()?.to_string_lossy().into_owned(), source))
            })
            .collect()
    }

    /// Sky at the size the app asks for it (about 1800 px): a desktop picture and the camera
    /// RAW samples, for the time taken and for how the edge sits on real detail.
    #[test]
    #[ignore]
    fn sky_on_large_photos() {
        let out = PathBuf::from(LOOK).join("large");
        std::fs::create_dir_all(&out).unwrap();
        for (name, source) in large_photos() {
            let times: Vec<_> = (0..3)
                .map(|_| {
                    let started = Instant::now();
                    let found = detect(&Detect::Sky, &source);
                    (started.elapsed(), found)
                })
                .collect();
            let fastest = times.iter().map(|(took, _)| *took).min().unwrap();
            match &times[0].1 {
                Ok(map) => println!("{name:<16} {}×{} → {}×{}  sky {:5.1}%  first {:.0?}, then {fastest:.0?}", source.width, source.height, map.width, map.height, against(map, |_, _| false).0 * 100.0, times[0].0),
                Err(why) => println!("{name:<16} {}×{}  {why}  first {:.0?}, then {fastest:.0?}", source.width, source.height, times[0].0),
            }
            overlay(&source, times[0].1.as_ref().ok()).save(out.join(format!("{name}.jpg"))).unwrap();
        }
        println!("overlays are in {}", out.display());
    }

    /// How long each kind takes on a photo about 1800 px long: the first call (which may
    /// load a model) and the fastest of three after it.
    #[test]
    #[ignore]
    fn how_long_each_kind_takes() {
        let out = PathBuf::from(LOOK).join("kinds");
        std::fs::create_dir_all(&out).unwrap();
        #[cfg(target_os = "macos")]
        vision::described_requests().iter().for_each(|line| println!("{line}"));
        let photo = crate::imaging::decode::decode_file(&PathBuf::from(RAW_SAMPLES).join("fujifilm.raf"), Some(1800))
            .unwrap_or_else(|_| balls(1800, 1200, &[(0.27, 0.5, 0.2, RED), (0.74, 0.52, 0.17, BLUE)]));
        let ridge = blue_sky_over_a_ridge(1800, 1200);
        // The drawn portrait, enlarged to the same length.
        let small = portrait().source;
        let face = {
            let image = image::RgbImage::from_raw(small.width, small.height, small.rgb.clone()).unwrap();
            let large = image::imageops::resize(&image, 1473, 1800, image::imageops::FilterType::CatmullRom);
            source_of(1473, 1800, large.into_raw())
        };
        let mut jobs: Vec<(&str, Detect, &SourceImage)> = vec![
            ("photo", Detect::Subject, &photo),
            ("photo", Detect::Background, &photo),
            ("photo", Detect::Object { rect: [0.05, 0.2, 0.5, 0.95] }, &photo),
            ("photo", Detect::Object { rect: [0.5, 0.0, 1.0, 1.0] }, &photo),
            ("photo", Detect::Person(Part::Whole), &photo),
            ("photo", Detect::Sky, &photo),
            ("ridge", Detect::Sky, &ridge),
        ];
        jobs.extend(Part::ALL.into_iter().skip(1).map(|part| ("drawn face", Detect::Person(part), &face)));
        for (on, what, source) in jobs {
            let run = || {
                let started = Instant::now();
                let found = detect(&what, source);
                (started.elapsed(), found)
            };
            let (first, found) = run();
            let warm = (0..3).map(|_| run().0).min().unwrap();
            let result = match &found {
                Ok(map) => format!("covers {:5.1}% of {}×{}", against(map, |_, _| false).0 * 100.0, map.width, map.height),
                Err(why) => why.clone(),
            };
            println!("{:<26} on {on:<10} {}×{}: first {first:>7.0?}, then {warm:>6.0?}  ({result})", what.key(), source.width, source.height);
            overlay(source, found.as_ref().ok()).save(out.join(format!("{}-{}.jpg", on.replace(' ', "-"), what.key()))).unwrap();
        }
        println!("overlays are in {}", out.display());
    }
}
