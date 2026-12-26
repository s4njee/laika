use crate::imaging::{
    SourceImage,
    perspective::{IDENTITY, Mat3, apply, invert, multiply},
    space,
};

use super::{Projection, alignment::Features};

type Point = (f32, f32);
type Rgb = [f32; 3];

pub(crate) struct Frame {
    pub source: SourceImage,
    pub exposure: Option<f32>,
}

pub(crate) struct Merge {
    pub width: u32,
    pub height: u32,
    pub linear: Vec<f32>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    pub align: bool,
    pub deghost: f32,
    pub projection: Projection,
    pub boundary_warp: f32,
    pub fill_edges: bool,
}

impl Frame {
    fn edge(&self) -> f32 {
        self.source.width.max(self.source.height) as f32
    }

    fn bounds(&self) -> Point {
        (
            self.source.width as f32 / (2.0 * self.edge()),
            self.source.height as f32 / (2.0 * self.edge()),
        )
    }

    fn sample(&self, at: Point) -> Option<(Rgb, f32)> {
        let (w, h) = (self.source.width, self.source.height);
        let (x, y) = (
            at.0 * self.edge() + w as f32 * 0.5,
            at.1 * self.edge() + h as f32 * 0.5,
        );
        if !(0.0..=w as f32).contains(&x) || !(0.0..=h as f32).contains(&y) {
            return None;
        }
        let edge = x.min(w as f32 - x).min(y.min(h as f32 - y));
        let (x, y) = (
            (x - 0.5).clamp(0.0, (w - 1) as f32),
            (y - 0.5).clamp(0.0, (h - 1) as f32),
        );
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let read = |x, y| {
            let i = (y * w as usize + x) * 3;
            if let Some(data) = &self.source.linear {
                [data[i], data[i + 1], data[i + 2]]
            } else {
                std::array::from_fn(|c| space::decode(f32::from(self.source.rgb[i + c]) / 255.0))
            }
        };
        let (nx, ny) = ((ix + 1).min(w as usize - 1), (iy + 1).min(h as usize - 1));
        let (a, b, c, d) = (read(ix, iy), read(nx, iy), read(ix, ny), read(nx, ny));
        let rgb = std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        });
        Some((rgb, edge))
    }
}

fn valid_frames(frames: &[Frame]) -> Result<(), String> {
    if frames.len() < 2
        || frames
            .iter()
            .any(|f| f.source.width == 0 || f.source.height == 0)
    {
        return Err("Choose at least two readable photos to merge.".into());
    }
    Ok(())
}

fn light(rgb: Rgb) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn gain(from: &Frame, into: &Frame, to_from: &Mat3) -> Option<f32> {
    let (hx, hy) = into.bounds();
    let mut ratios = Vec::new();
    for row in 0..24 {
        for col in 0..24 {
            let at = (
                ((col as f32 + 0.5) / 12.0 - 1.0) * hx,
                ((row as f32 + 0.5) / 12.0 - 1.0) * hy,
            );
            let a = light(into.sample(at)?.0);
            if let Some((rgb, _)) = from.sample(apply(to_from, at.0, at.1)) {
                let b = light(rgb);
                if (0.025..0.8).contains(&a) && (0.025..0.8).contains(&b) {
                    ratios.push(b / a);
                }
            }
        }
    }
    if ratios.len() < 8 {
        return None;
    }
    ratios.sort_unstable_by(f32::total_cmp);
    Some(ratios[ratios.len() / 2])
}

fn allocate(width: u32, height: u32) -> Result<Vec<f32>, String> {
    let count = u64::from(width) * u64::from(height);
    if count == 0 || count > (u64::from(u32::MAX) - 1024 * 1024) / 6 {
        return Err("The merged image exceeds the DNG size limit.".into());
    }
    let mut linear = Vec::new();
    linear
        .try_reserve_exact(count as usize * 3)
        .map_err(|_| "Not enough memory for the merge.")?;
    Ok(linear)
}

pub(crate) fn hdr(
    frames: &[Frame],
    options: Options,
    mut progress: impl FnMut(f32) -> Result<(), String>,
) -> Result<Merge, String> {
    valid_frames(frames)?;
    let mut order: Vec<_> = (0..frames.len()).collect();
    order.sort_by(|&a, &b| {
        frames[a]
            .exposure
            .unwrap_or(1.0)
            .total_cmp(&frames[b].exposure.unwrap_or(1.0))
    });
    let anchor = order[order.len() / 2];
    let reference = &frames[anchor];
    let features = options.align.then(|| Features::new(&reference.source));
    let mut maps = Vec::with_capacity(frames.len());
    let mut gains = Vec::with_capacity(frames.len());
    for (i, frame) in frames.iter().enumerate() {
        progress(0.18 * i as f32 / frames.len() as f32)?;
        let transform = if let Some(base) = features.as_ref().filter(|_| i != anchor) {
            base.map_to(&Features::new(&frame.source))
                .ok_or_else(|| format!("Couldn't align bracket frame {}. Try a sharper bracket or turn off alignment for tripod photos.", i + 1))?
        } else {
            IDENTITY
        };
        let exposure = if i == anchor {
            1.0
        } else {
            frame.exposure.zip(reference.exposure).map(|(a, b)| a / b)
                .or_else(|| gain(frame, reference, &transform))
                .filter(|f| f.is_finite() && *f > 0.0)
                .ok_or("Couldn't establish relative exposure. Choose a bracket with overlapping tones or exposure metadata.")?
        };
        maps.push(transform);
        gains.push(exposure);
    }
    let (low, high) = gains.iter().fold((1.0_f32, 1.0_f32), |(a, b), &gain| {
        (a.min(gain), b.max(gain))
    });
    if high / low < 1.12 {
        return Err("Choose photos taken at different exposures to merge HDR.".into());
    }
    let (width, height) = (reference.source.width, reference.source.height);
    let mut linear = allocate(width, height)?;
    for y in 0..height {
        progress(0.18 + 0.82 * y as f32 / height as f32)?;
        for x in 0..width {
            let at = (
                (x as f32 + 0.5 - width as f32 * 0.5) / reference.edge(),
                (y as f32 + 0.5 - height as f32 * 0.5) / reference.edge(),
            );
            let reference = reference.sample(at).expect("within the reference").0;
            let reference_light = light(reference);
            let protect = options.deghost > 0.0
                && reference_light > 0.022
                && reference.into_iter().fold(0.0_f32, f32::max) < 0.92;
            let mut sum = [0.0; 3];
            let mut total = 0.0;
            let mut shortest = (f32::INFINITY, reference);
            for ((frame, map), &gain) in frames.iter().zip(&maps).zip(&gains) {
                let Some((rgb, _)) = frame.sample(apply(map, at.0, at.1)) else {
                    continue;
                };
                let l = light(rgb);
                let peak = rgb.into_iter().fold(0.0_f32, f32::max);
                let radiance = rgb.map(|c| c / gain);
                if gain < shortest.0 {
                    shortest = (gain, radiance);
                }
                let mut weight = (l / 0.12).clamp(0.0, 1.0) * ((1.0 - peak) / 0.24).clamp(0.0, 1.0);
                if protect {
                    let difference =
                        (light(radiance) - reference_light).abs() / reference_light.max(0.04);
                    let threshold = 0.55 - 0.43 * options.deghost;
                    weight *= (1.0 - difference / threshold).clamp(0.0, 1.0);
                }
                for c in 0..3 {
                    sum[c] += radiance[c] * weight;
                }
                total += weight;
            }
            linear.extend(if total >= 0.0001 {
                sum.map(|c| c / total)
            } else {
                shortest.1
            });
        }
    }
    Ok(Merge {
        width,
        height,
        linear,
    })
}

fn panorama_placement(
    frames: &[Frame],
    features: &[Features],
    reference: usize,
    progress: &mut impl FnMut(f32) -> Result<(), String>,
) -> Result<(Vec<Mat3>, Vec<f32>), String> {
    let mut maps = vec![IDENTITY; frames.len()];
    let mut gains = vec![1.0; frames.len()];
    let place = |i: usize, neighbor: usize, step: Mat3, maps: &mut [Mat3], gains: &mut [f32]| {
        maps[i] = multiply(&maps[neighbor], &step);
        gains[i] = invert(&step)
            .and_then(|inv| gain(&frames[i], &frames[neighbor], &inv))
            .map_or(1.0, |g| 1.0 / g.clamp(0.125, 8.0))
            * gains[neighbor];
    };
    // Prefer the linear-time path for a single sweep taken in capture order.
    let ordered = (0..reference).rev().chain(reference + 1..frames.len());
    let mut fallback = false;
    for i in ordered {
        progress(0.12)?;
        let neighbor = if i < reference { i + 1 } else { i - 1 };
        let Some(step) = features[i].map_to(&features[neighbor]) else {
            fallback = true;
            break;
        };
        place(i, neighbor, step, &mut maps, &mut gains);
    }
    if !fallback {
        return Ok((maps, gains));
    }

    // A new row or a file reorder can separate overlapping frames in capture order.
    // Connect the selection using the strongest verified overlaps available.
    let mut links = Vec::new();
    let pairs = frames.len() * (frames.len() - 1) / 2;
    let mut checked = 0;
    for i in 0..frames.len() {
        for j in i + 1..frames.len() {
            progress(0.12 + 0.11 * checked as f32 / pairs as f32)?;
            checked += 1;
            if let Some((step, count)) = features[i].match_to(&features[j])
                && let Some(reverse) = invert(&step)
            {
                links.push((count, i, j, step, reverse));
            }
        }
    }
    links.sort_by_key(|link| std::cmp::Reverse(link.0));
    let mut placed = vec![false; frames.len()];
    placed[reference] = true;
    for _ in 1..frames.len() {
        let Some(&(_, i, j, step, reverse)) = links
            .iter()
            .find(|&&(_, i, j, _, _)| placed[i] != placed[j])
        else {
            let missing = placed
                .iter()
                .position(|&placed| !placed)
                .unwrap_or_default()
                + 1;
            return Err(format!(
                "Couldn’t connect frame {missing} to the panorama. Choose photos with more overlap."
            ));
        };
        let (child, parent, transform) = if placed[j] {
            (i, j, step)
        } else {
            (j, i, reverse)
        };
        place(child, parent, transform, &mut maps, &mut gains);
        placed[child] = true;
    }
    Ok((maps, gains))
}

pub(crate) fn panorama(
    frames: &[Frame],
    options: Options,
    mut progress: impl FnMut(f32) -> Result<(), String>,
) -> Result<Merge, String> {
    valid_frames(frames)?;
    let projection = options.projection;
    let reference = frames.len() / 2;
    let base = &frames[reference];
    let focal = (base
        .source
        .shot
        .as_ref()
        .and_then(|shot| shot.focal35)
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(35.0)
        / 43.27)
        * (base.source.width as f32).hypot(base.source.height as f32)
        / base.edge();
    let mut features = Vec::with_capacity(frames.len());
    for (i, frame) in frames.iter().enumerate() {
        progress(0.12 * i as f32 / frames.len() as f32)?;
        features.push(Features::new(&frame.source));
    }
    let (maps, gains) = panorama_placement(frames, &features, reference, &mut progress)?;
    let mut limits = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut inverses = Vec::new();
    for (frame, transform) in frames.iter().zip(&maps) {
        let (x, y) = frame.bounds();
        inverses.push(invert(transform).ok_or("The panorama alignment is singular.")?);
        for i in 0..=32 {
            let f = i as f32 / 16.0 - 1.0;
            for (x, y) in [(x * f, -y), (x * f, y), (-x, y * f), (x, y * f)] {
                let depth = transform[2][0] * x + transform[2][1] * y + transform[2][2];
                let (u, v) = projection.project(apply(transform, x, y), focal);
                if depth <= 0.02 || !u.is_finite() || !v.is_finite() {
                    return Err("The panorama span is too wide for this alignment.".into());
                }
                limits[0] = limits[0].min(u);
                limits[1] = limits[1].min(v);
                limits[2] = limits[2].max(u);
                limits[3] = limits[3].max(v);
            }
        }
    }
    let [left, top, right, bottom] = limits;
    let (width, height) = (
        ((right - left) * base.edge()).ceil() as u32,
        ((bottom - top) * base.edge()).ceil() as u32,
    );
    let mut linear = allocate(width, height)?;
    let short_edges: Vec<_> = frames
        .iter()
        .map(|frame| frame.source.width.min(frame.source.height) as f32)
        .collect();
    let mut samples = Vec::with_capacity(frames.len());
    for y in 0..height {
        progress(0.24 + 0.66 * y as f32 / height as f32)?;
        for x in 0..width {
            let target = (
                left + (x as f32 + 0.5) / base.edge(),
                top + (y as f32 + 0.5) / base.edge(),
            );
            let (u, v) = projection.unproject(target, focal);
            samples.clear();
            let mut deepest = 0.0_f32;
            for (((frame, map), gain), short_edge) in
                frames.iter().zip(&inverses).zip(&gains).zip(&short_edges)
            {
                if let Some((rgb, edge)) = frame.sample(apply(map, u, v)) {
                    let interior = edge / short_edge;
                    deepest = deepest.max(interior);
                    samples.push((rgb.map(|v| v * gain), interior));
                }
            }
            let mut sum = [0.0; 3];
            let mut weight = 0.0;
            for (rgb, interior) in &samples {
                // Prefer the frame furthest from its edges. Feather around the transition
                // rather than averaging the entire overlap, which doubles moving subjects.
                let edge = (interior / 0.12).clamp(0.001, 1.0);
                let t = (1.0 - (deepest - interior) / 0.08).clamp(0.0, 1.0);
                let w = edge * t * t * (3.0 - 2.0 * t);
                for c in 0..3 {
                    sum[c] += rgb[c] * w;
                }
                weight += w;
            }
            linear.extend(if weight > 0.0 {
                sum.map(|v| v / weight)
            } else {
                [f32::NAN; 3]
            });
        }
    }
    progress(0.90)?;
    if options.boundary_warp > 0.0 {
        linear = warp_boundary(
            &linear,
            width as usize,
            height as usize,
            options.boundary_warp,
        )?;
    }
    progress(0.95)?;
    if options.fill_edges && linear.iter().any(|v| v.is_finite()) {
        fill_edges(&mut linear, width as usize, height as usize);
        return Ok(Merge {
            width,
            height,
            linear,
        });
    }
    crop_covered(linear, width, height)
}

fn crop_covered(mut linear: Vec<f32>, width: u32, height: u32) -> Result<Merge, String> {
    let mut columns = vec![0u32; width as usize];
    let mut largest = [0; 4];
    let mut stack = Vec::new();
    for y in 0..height {
        for (x, column) in columns.iter_mut().enumerate() {
            let at = (y as usize * width as usize + x) * 3;
            *column = if linear[at].is_finite() {
                *column + 1
            } else {
                0
            };
        }
        // Find the largest fully covered rectangle using the histogram of covered rows.
        stack.clear();
        for x in 0..=width {
            let height = columns.get(x as usize).copied().unwrap_or(0);
            let mut start = x;
            while let Some(&(from, h)) = stack.last() {
                if h <= height {
                    break;
                }
                stack.pop();
                start = from;
                let [_, _, w, old_h] = largest;
                if u64::from(x - start) * u64::from(h) > u64::from(w) * u64::from(old_h) {
                    largest = [start, y + 1 - h, x - start, h];
                }
            }
            if height > 0 && stack.last().is_none_or(|&(_, h)| h < height) {
                stack.push((start, height));
            }
        }
    }
    let [x, y, w, h] = largest;
    if w == 0 || h == 0 {
        return Err("The panorama has no fully covered rectangle.".into());
    }
    if w != width || h != height {
        for i in 0..h as usize {
            let from = ((y as usize + i) * width as usize + x as usize) * 3;
            linear.copy_within(from..from + w as usize * 3, i * w as usize * 3);
        }
        linear.truncate(w as usize * h as usize * 3);
    }
    Ok(Merge {
        width: w,
        height: h,
        linear,
    })
}

fn warp_boundary(input: &[f32], w: usize, h: usize, amount: f32) -> Result<Vec<f32>, String> {
    // Across the long axis, stretch each populated cross section towards the canvas
    // boundary. At intermediate strengths any uncovered perimeter can still be cropped.
    let (lines, extent) = if w >= h { (w, h) } else { (h, w) };
    let index = |line, at| {
        if w >= h {
            (at * w + line) * 3
        } else {
            (line * w + at) * 3
        }
    };
    let mut output = allocate(w as u32, h as u32)?;
    output.resize(input.len(), f32::NAN);
    for line in 0..lines {
        let mut covered = (0..extent).filter(|&at| input[index(line, at)].is_finite());
        let Some(first) = covered.next() else {
            continue;
        };
        let last = covered.next_back().unwrap_or(first);
        for i in 0..extent {
            let target =
                first as f32 + (last - first) as f32 * i as f32 / (extent - 1).max(1) as f32;
            let from = i as f32 + (target - i as f32) * amount;
            let a = index(line, from.floor() as usize);
            let b = index(line, from.ceil() as usize);
            let out = index(line, i);
            if input[a].is_finite() && input[b].is_finite() {
                for c in 0..3 {
                    output[out + c] = input[a + c] + (input[b + c] - input[a + c]) * from.fract();
                }
            }
        }
    }
    Ok(output)
}

/// Fill holes using progressively coarser averages of the covered perimeter. Original
/// samples are kept throughout, so gaps are filled without softening stitched detail.
fn fill_edges(image: &mut [f32], width: usize, height: usize) {
    if width == 1 && height == 1 {
        return;
    }
    let (w, h) = (width.div_ceil(2), height.div_ceil(2));
    let mut coarse = vec![f32::NAN; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let mut values = [0.0; 3];
            let mut count = 0.0;
            for sy in y * 2..(y * 2 + 2).min(height) {
                for sx in x * 2..(x * 2 + 2).min(width) {
                    let at = (sy * width + sx) * 3;
                    if image[at].is_finite() {
                        for c in 0..3 {
                            values[c] += image[at + c];
                        }
                        count += 1.0;
                    }
                }
            }
            if count > 0.0 {
                coarse[(y * w + x) * 3..(y * w + x) * 3 + 3]
                    .copy_from_slice(&values.map(|v| v / count));
            }
        }
    }
    if coarse.iter().any(|v| !v.is_finite()) {
        fill_edges(&mut coarse, w, h);
    }
    for (i, pixel) in image.chunks_exact_mut(3).enumerate() {
        if pixel[0].is_finite() {
            continue;
        }
        let x = (i % width) as f32 * 0.5;
        let y = (i / width) as f32 * 0.5;
        let (ix, iy) = (x as usize, y as usize);
        let (nx, ny) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
        let [a, b, c, d] = [iy * w + ix, iy * w + nx, ny * w + ix, ny * w + nx].map(|i| i * 3);
        for channel in 0..3 {
            let top = coarse[a + channel] + (coarse[b + channel] - coarse[a + channel]) * x.fract();
            let bottom =
                coarse[c + channel] + (coarse[d + channel] - coarse[c + channel]) * x.fract();
            pixel[channel] = top + (bottom - top) * y.fract();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32, exposure: Option<f32>, light: impl Fn(u32, u32) -> f32) -> Frame {
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let value = light(x, y);
                pixels.extend([value; 3]);
            }
        }
        Frame {
            source: SourceImage::from_wide(w, h, pixels),
            exposure,
        }
    }

    #[test]
    fn hdr_recovers_clipped_lights_and_keeps_headroom_through_dng_and_zoom() {
        let options = Options {
            align: false,
            deghost: 0.0,
            projection: Projection::Perspective,
            ..Options::default()
        };
        let radiance = |x| {
            if x < 20 {
                0.04
            } else if x < 30 {
                0.30
            } else {
                2.4
            }
        };
        let frames = [0.25, 1.0, 4.0]
            .map(|ev| frame(48, 24, Some(ev), |x, _| (radiance(x) * ev).min(1.0_f32)));
        let merge = hdr(&frames, options, |_| Ok(())).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test-HDR.dng");
        let file = std::fs::File::create(&path).unwrap();
        crate::imaging::tiff_xmp::write_merged_dng(file, merge.width, merge.height, &merge.linear)
            .unwrap();
        let reopened = crate::imaging::decode::decode_file(&path, None).unwrap();
        let linear = reopened.linear.as_ref().unwrap();
        for x in [10, 25, 42] {
            assert!((linear[x as usize * 3] - radiance(x)).abs() < 0.001);
        }
        let tile = crate::imaging::tiles::render_region(&path, 0, 35, 10, 5, 5).unwrap();
        assert!((tile.source.linear.unwrap()[0] - 2.4).abs() < 0.001);
        let thumbnail = crate::imaging::decode::decode_file(&path, Some(12)).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (12, 6));
        assert!(thumbnail.linear.unwrap().last().unwrap() > &2.39);
        let prepared = crate::imaging::Prepared::for_one_develop(std::sync::Arc::new(reopened));
        let settings =
            crate::imaging::Settings::default().with(&[(crate::imaging::Param::Exposure, -2.0)]);
        let developed =
            crate::imaging::develop16(&prepared, &settings, crate::imaging::DEFAULT_WHITE);
        assert!((30000..65000).contains(&developed.rgb[42 * 3]));
    }

    #[test]
    fn deghost_prefers_the_reference_for_a_moving_subject() {
        let frames = [0.5, 1.0, 2.0].map(|exposure| {
            frame(20, 16, Some(exposure), |x, _| {
                let moving = if exposure == 1.0 && x == 5 {
                    0.55
                } else {
                    0.14
                };
                moving * exposure
            })
        });
        let options = Options {
            align: false,
            deghost: 1.0,
            projection: Projection::Perspective,
            ..Options::default()
        };
        let merged = hdr(&frames, options, |_| Ok(())).unwrap();
        assert!((merged.linear[5 * 3] - 0.55).abs() < 0.01);
        assert!((merged.linear[6 * 3] - 0.14).abs() < 0.01);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn core_image_reads_the_full_dng_raw_ifd() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("raw.dng");
        let samples: Vec<_> = (0..518 * 290)
            .flat_map(|i| {
                let v = if i % 518 > 250 { 2.25 } else { 0.3 };
                [v; 3]
            })
            .collect();
        let file = std::fs::File::create(&path).unwrap();
        crate::imaging::tiff_xmp::write_merged_dng(file, 518, 290, &samples).unwrap();
        let raw = crate::imaging::raw::decode(&path, None).unwrap();
        assert_eq!((raw.width, raw.height), (518, 290));
        assert!(raw.linear.iter().copied().fold(0.0, f32::max) > 0.5);
    }

    #[test]
    fn boundary_warp_and_edge_fill_use_covered_pixels() {
        let mut pixels = Vec::new();
        for y in 0..4 {
            for x in 0..5 {
                let v = if (0 < y && y < 3) || (x != 0 && x != 4) {
                    (y + 1) as f32 / 5.0
                } else {
                    f32::NAN
                };
                pixels.extend([v; 3]);
            }
        }
        let warped = warp_boundary(&pixels, 5, 4, 1.0).unwrap();
        assert!(warped.iter().all(|v| v.is_finite()));
        assert_eq!(warped[0], 0.4);
        assert_eq!(warped[3], 0.2);
        fill_edges(&mut pixels, 5, 4);
        assert!(pixels.iter().all(|v| (0.2..=0.8).contains(v)));
        assert_eq!(pixels[3], 0.2);
    }

    fn texture(x: u32, y: u32) -> f32 {
        let hash =
            (x.wrapping_mul(2_017_123) ^ y.wrapping_mul(7_717_727)).wrapping_mul(2_246_822_519);
        0.22 + 0.44 * f32::from((hash >> 24) as u8) / 255.0
            + 0.08 * (x as f32 / 6.0).sin() * (y as f32 / 7.0).cos()
    }

    #[test]
    fn six_overlapping_frames_align_and_blend_into_one_cropped_panorama() {
        let frames: Vec<_> = (0..6)
            .map(|i| {
                frame(240, 136, None, |x, y| {
                    texture(x + i * 68, y + i % 3) * (1.0 + 0.025 * i as f32)
                })
            })
            .collect();
        let output = panorama(&frames, Options::default(), |_| Ok(())).unwrap();
        assert!(
            (548..=603).contains(&output.width),
            "width {}",
            output.width
        );
        assert!(
            (124..=143).contains(&output.height),
            "height {}",
            output.height
        );
        assert!(
            output
                .linear
                .iter()
                .all(|pix| pix.is_finite() && *pix >= 0.13)
        );
    }

    #[test]
    fn connects_overlaps_across_breaks_in_capture_order() {
        let frames: Vec<_> = [0, 4, 1, 5, 2, 3]
            .into_iter()
            .map(|i| frame(240, 136, None, |x, y| texture(x + i * 110, y)))
            .collect();
        let output = panorama(&frames, Options::default(), |_| Ok(())).unwrap();
        assert!(
            (780..=794).contains(&output.width),
            "width {}",
            output.width
        );
        assert!(
            (132..=137).contains(&output.height),
            "height {}",
            output.height
        );
    }
}
