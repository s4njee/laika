//! Export's image stages, after develop: resize, output sharpening and watermark. All work on
//! 16-bit RGB in the output colour space, which the photo was developed into
//! ([`super::space::Target::of`]).

use image::{ImageBuffer, Rgb};

pub type Rgb16 = ImageBuffer<Rgb<u16>, Vec<u16>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    LongEdge(u32),
    ShortEdge(u32),
    /// Fit within width × height.
    Dimensions(u32, u32),
    Megapixels(f32),
    Percent(f32),
}

impl Resize {
    /// The output size for a `w`×`h` photo; never larger than it with `dont_enlarge`.
    pub fn size(self, w: u32, h: u32, dont_enlarge: bool) -> (u32, u32) {
        let (wf, hf) = (w as f32, h as f32);
        let scale = match self {
            Resize::LongEdge(px) => px as f32 / wf.max(hf),
            Resize::ShortEdge(px) => px as f32 / wf.min(hf),
            Resize::Dimensions(bw, bh) => (bw as f32 / wf).min(bh as f32 / hf),
            Resize::Megapixels(mp) => (mp * 1_000_000.0 / (wf * hf)).sqrt(),
            Resize::Percent(p) => p / 100.0,
        };
        let scale = if dont_enlarge { scale.min(1.0) } else { scale };
        (((wf * scale).round() as u32).max(1), ((hf * scale).round() as u32).max(1))
    }
}

pub fn resize(image: &Rgb16, w: u32, h: u32) -> Rgb16 {
    if (w, h) == image.dimensions() {
        return image.clone();
    }
    image::imageops::resize(image, w, h, image::imageops::FilterType::Lanczos3)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharpenFor {
    Screen,
    MattePaper,
    GlossyPaper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharpenAmount {
    Low,
    Standard,
    High,
}

/// Output sharpening: an unsharp mask on luminance, sized for where the photo will be seen.
pub fn sharpen(image: &mut Rgb16, target: SharpenFor, amount: SharpenAmount) {
    let radius = match target {
        SharpenFor::Screen => 0.6,
        SharpenFor::GlossyPaper => 0.9,
        SharpenFor::MattePaper => 1.2,
    };
    let strength = match amount {
        SharpenAmount::Low => 0.35,
        SharpenAmount::Standard => 0.6,
        SharpenAmount::High => 0.9,
    } * if target == SharpenFor::MattePaper { 1.3 } else { 1.0 };
    let (w, h) = (image.width() as usize, image.height() as usize);
    let luma: Vec<f32> = image
        .pixels()
        .map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 65535.0)
        .collect();
    let blurred = gaussian(&luma, w, h, radius);
    for (i, p) in image.pixels_mut().enumerate() {
        let detail = (luma[i] - blurred[i]) * strength * 65535.0;
        for c in 0..3 {
            p[c] = (p[c] as f32 + detail).clamp(0.0, 65535.0) as u16;
        }
    }
}

fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.iter().map(|k| k / sum).collect();
    let pass = |src: &[f32], horizontal: bool| -> Vec<f32> {
        let mut out = vec![0.0; src.len()];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    let d = k as isize - r;
                    let (sx, sy) = if horizontal {
                        ((x as isize + d).clamp(0, w as isize - 1) as usize, y)
                    } else {
                        (x, (y as isize + d).clamp(0, h as isize - 1) as usize)
                    };
                    acc += src[sy * w + sx] * weight;
                }
                out[y * w + x] = acc;
            }
        }
        out
    };
    pass(&pass(src, true), false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(any(target_os = "macos", target_os = "linux"), derive(serde::Serialize, serde::Deserialize), serde(rename_all = "kebab-case"))]
pub enum ColorSpace {
    Srgb,
    #[cfg_attr(any(target_os = "macos", target_os = "linux"), serde(rename = "p3"))]
    DisplayP3,
    AdobeRgb,
    #[cfg_attr(any(target_os = "macos", target_os = "linux"), serde(rename = "prophoto"))]
    ProPhoto,
}

impl ColorSpace {
    pub const ALL: [ColorSpace; 4] = [ColorSpace::Srgb, ColorSpace::DisplayP3, ColorSpace::AdobeRgb, ColorSpace::ProPhoto];

    pub fn id(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "srgb",
            ColorSpace::DisplayP3 => "p3",
            ColorSpace::AdobeRgb => "adobe-rgb",
            ColorSpace::ProPhoto => "prophoto",
        }
    }

    pub fn from_id(id: &str) -> ColorSpace {
        match id {
            "p3" => ColorSpace::DisplayP3,
            "adobe-rgb" => ColorSpace::AdobeRgb,
            "prophoto" => ColorSpace::ProPhoto,
            _ => ColorSpace::Srgb,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "sRGB",
            ColorSpace::DisplayP3 => "Display P3",
            ColorSpace::AdobeRgb => "Adobe RGB (1998)",
            ColorSpace::ProPhoto => "ProPhoto RGB",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Centre,
}

/// Lay an RGBA overlay (a rendered watermark) over the photo at `corner`, `margin` pixels in,
/// at `opacity`.
pub fn composite(image: &mut Rgb16, overlay: &image::RgbaImage, corner: Corner, margin: u32, opacity: f32) {
    composite_at_range(image, overlay, corner, margin, opacity, false);
}

pub(crate) fn composite_at_range(image: &mut Rgb16, overlay: &image::RgbaImage, corner: Corner, margin: u32, opacity: f32, hdr: bool) {
    let (w, h) = image.dimensions();
    let (ow, oh) = overlay.dimensions();
    let (x0, y0) = match corner {
        Corner::TopLeft => (margin as i64, margin as i64),
        Corner::TopRight => (w as i64 - ow as i64 - margin as i64, margin as i64),
        Corner::BottomLeft => (margin as i64, h as i64 - oh as i64 - margin as i64),
        Corner::BottomRight => (w as i64 - ow as i64 - margin as i64, h as i64 - oh as i64 - margin as i64),
        Corner::Centre => ((w as i64 - ow as i64) / 2, (h as i64 - oh as i64) / 2),
    };
    composite_at(image, overlay, x0, y0, opacity, hdr);
}

/// Composite a raster layer at a frame-relative pixel position, clipping to the photo.
pub(crate) fn composite_at(image: &mut Rgb16, overlay: &image::RgbaImage, x0: i64, y0: i64, opacity: f32, hdr: bool) {
    let (w, h) = image.dimensions();
    for (ox, oy, px) in overlay.enumerate_pixels() {
        let (x, y) = (x0 + ox as i64, y0 + oy as i64);
        if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
            continue;
        }
        let a = px[3] as f32 / 255.0 * opacity;
        if a <= 0.0 {
            continue;
        }
        let dst = image.get_pixel_mut(x as u32, y as u32);
        for c in 0..3 {
            let over = overlay_sample(px[c], hdr);
            dst[c] = (dst[c] as f32 * (1.0 - a) + over * a) as u16;
        }
    }
}

fn overlay_sample(code: u8, hdr: bool) -> f32 {
    let code = f32::from(code) / 255.0;
    let value = if hdr { super::hdr::pack(super::develop::srgb_to_linear(code)) } else { code };
    value * 65535.0
}

/// Convert a solid overlay colour from sRGB into the same samples as raster overlays.
pub(crate) fn solid_overlay(colour: [u8; 3], target: &super::space::Target, hdr: bool) -> Rgb<u16> {
    Rgb(target.from_srgb_codes(colour).map(|code| overlay_sample(code, hdr).round() as u16))
}

/// Fill the space between two nested rectangles with an opaque overlay colour.
pub(crate) fn composite_frame(image: &mut Rgb16, [x, y, w, h]: [u32; 4], width: u32, colour: Rgb<u16>) {
    let stride = image.width() as usize * 3;
    for (row, pixels) in image.as_mut().chunks_exact_mut(stride).enumerate().skip(y as usize).take(h as usize) {
        let (start, end) = (x as usize * 3, (x + w) as usize * 3);
        let pixels = &mut pixels[start..end];
        let row = row as u32 - y;
        if row < width || row >= h - width {
            for pixel in pixels.chunks_exact_mut(3) {
                pixel.copy_from_slice(&colour.0);
            }
        } else {
            let side = width as usize * 3;
            let right = pixels.len() - side;
            for pixel in pixels[..side].chunks_exact_mut(3) {
                pixel.copy_from_slice(&colour.0);
            }
            for pixel in pixels[right..].chunks_exact_mut(3) {
                pixel.copy_from_slice(&colour.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_modes() {
        assert_eq!(Resize::LongEdge(2048).size(6000, 4000, true), (2048, 1365));
        assert_eq!(Resize::LongEdge(2048).size(1200, 800, true), (1200, 800));
        assert_eq!(Resize::LongEdge(2048).size(1200, 800, false), (2048, 1365));
        assert_eq!(Resize::ShortEdge(1000).size(6000, 4000, true), (1500, 1000));
        assert_eq!(Resize::Dimensions(1000, 1000).size(4000, 6000, true), (667, 1000));
        let (w, h) = Resize::Megapixels(2.0).size(6000, 4000, true);
        assert!(((w * h) as f32 - 2_000_000.0).abs() < 5_000.0);
        assert_eq!(Resize::Percent(50.0).size(6000, 4000, true), (3000, 2000));
    }

    /// Sharpening raises edge contrast and leaves flat areas alone.
    #[test]
    fn sharpening_steepens_edges() {
        let mut img = Rgb16::from_fn(40, 10, |x, _| {
            let v = (x as f32 / 39.0 * 2.0 - 0.5).clamp(0.2, 0.8);
            Rgb([(v * 65535.0) as u16; 3])
        });
        let before = img.clone();
        sharpen(&mut img, SharpenFor::Screen, SharpenAmount::High);
        assert_eq!(img.get_pixel(1, 5), before.get_pixel(1, 5), "flat area");
        let contrast = |i: &Rgb16| i.get_pixel(25, 5)[0] as i32 - i.get_pixel(15, 5)[0] as i32;
        let edge_before = (before.get_pixel(13, 5)[0] as i32 - before.get_pixel(12, 5)[0] as i32).abs();
        let edge_after = (img.get_pixel(13, 5)[0] as i32 - img.get_pixel(12, 5)[0] as i32).abs();
        assert!(edge_after >= edge_before && contrast(&img) >= contrast(&before));
    }

    #[test]
    fn watermarks_land_in_their_corner() {
        let mut img = Rgb16::from_pixel(100, 50, Rgb([0, 0, 0]));
        let mark = image::RgbaImage::from_pixel(10, 5, image::Rgba([255, 255, 255, 255]));
        composite(&mut img, &mark, Corner::BottomRight, 4, 0.5);
        assert!(img.get_pixel(95, 45)[0] > 30000 && img.get_pixel(95, 45)[0] < 35000);
        assert_eq!(img.get_pixel(5, 5)[0], 0);
    }
}
