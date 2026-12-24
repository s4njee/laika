//! The Develop HDR buffer uses linear sRGB with 1.0 as SDR white.

use super::develop::{ClipOverlay, Developed, Developed16, HISTOGRAM_BINS, Histogram, encode_srgb};
use super::output::Rgb16;
use super::space::Target;

pub(crate) const STOPS: usize = 4;
pub(crate) const PEAK: f32 = (1 << STOPS) as f32;
const BINS_PER_STOP: usize = 16;
pub(crate) const WHITE_POSITION: f32 =
    HISTOGRAM_BINS as f32 / (HISTOGRAM_BINS + STOPS * BINS_PER_STOP) as f32;

pub(crate) fn pack(light: f32) -> f32 {
    (light / PEAK).clamp(0.0, 1.0)
}

pub(crate) fn unpack(code: u16) -> f32 {
    f32::from(code) * (PEAK / 65535.0)
}

/// Leave the midtones alone and roll highlights into the SDR range. Scaling all three
/// channels together preserves their ratios through the shoulder.
fn tone_map(light: [f32; 3]) -> [f32; 3] {
    let peak = light[0].max(light[1]).max(light[2]);
    let knee = 0.75;
    if peak <= knee {
        return light;
    }
    let above = peak - knee;
    let mapped = knee + above / (1.0 + above / (1.0 - knee));
    light.map(|c| c * (mapped / peak))
}

pub(crate) fn sdr(image: &Rgb16) -> Rgb16 {
    Rgb16::from_fn(image.width(), image.height(), |x, y| {
        let linear = tone_map(image.get_pixel(x, y).0.map(unpack));
        image::Rgb(linear.map(|c| (encode_srgb(c) * 65535.0).round() as u16))
    })
}

/// The ordinary BGRA surface carries the SDR rendition, including on systems where the HDR
/// surface is unavailable. Its chart can still measure the extended linear source.
pub(crate) fn preview(image: &Developed16, target: &Target, extended: bool) -> Developed {
    let mut histogram = Histogram::empty();
    if extended {
        for channel in [&mut histogram.r, &mut histogram.g, &mut histogram.b] {
            channel.resize(HISTOGRAM_BINS + STOPS * BINS_PER_STOP, 0);
        }
    }
    let mut bgra = Vec::with_capacity(image.rgb.len() / 3 * 4);
    let (mut low, mut high) = (0, 0);
    for rgb in image.rgb.chunks_exact(3) {
        let linear = [unpack(rgb[0]), unpack(rgb[1]), unpack(rgb[2])];
        let code = target
            .encode_linear(tone_map(linear))
            .map(|c| (c * 255.0).round() as u8);
        bgra.extend_from_slice(&[code[2], code[1], code[0], 255]);
        let bins = if extended {
            linear.map(bin)
        } else {
            code.map(|c| usize::from(c) >> 2)
        };
        histogram.r[bins[0]] += 1;
        histogram.g[bins[1]] += 1;
        histogram.b[bins[2]] += 1;
        low += usize::from(code == [0; 3]);
        high += usize::from(if extended {
            rgb.contains(&u16::MAX)
        } else {
            code.contains(&255)
        });
    }
    let threshold = (image.rgb.len() / 3) as f32 * 0.002;
    histogram.clipped_shadows = low as f32 > threshold;
    histogram.clipped_highlights = high as f32 > threshold;
    Developed {
        width: image.width,
        height: image.height,
        bgra,
        histogram,
    }
}

fn bin(light: f32) -> usize {
    if light < 1.0 {
        ((encode_srgb(light) * HISTOGRAM_BINS as f32) as usize).min(HISTOGRAM_BINS - 1)
    } else {
        HISTOGRAM_BINS
            + ((light.log2() * BINS_PER_STOP as f32) as usize).min(STOPS * BINS_PER_STOP - 1)
    }
}

pub(crate) fn mark_clipping(preview: &mut Developed, extended: &Developed16, overlay: ClipOverlay) {
    for (code, rgb) in preview
        .bgra
        .chunks_exact_mut(4)
        .zip(extended.rgb.chunks_exact(3))
    {
        let colour = if overlay.highlights && rgb.contains(&u16::MAX) {
            overlay.highlight_color
        } else if overlay.shadows && code[..3] == [0; 3] {
            overlay.shadow_color
        } else {
            continue;
        };
        code[..3].copy_from_slice(&[colour[2], colour[1], colour[0]]);
    }
}
