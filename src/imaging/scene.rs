//! Procedural sample photographs.
//!
//! The design mocks its catalog with CSS gradients and a layered sunset scene. These are the same
//! shapes rasterised into real pixels, so the develop pipeline and histograms have data to work on.

use super::{SourceImage, noise};

#[derive(Clone, Copy)]
pub struct Stop {
    pub color: [f32; 4],
    pub at: f32,
}

const fn stop(hex: u32, at: f32) -> Stop {
    Stop { color: rgb(hex), at }
}

const fn stop_a(hex: u32, alpha: f32, at: f32) -> Stop {
    let c = rgb(hex);
    Stop { color: [c[0], c[1], c[2], alpha], at }
}

const fn rgb(hex: u32) -> [f32; 4] {
    [
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
        1.0,
    ]
}

#[derive(Clone, Copy)]
pub enum RadialShape {
    Circle,
    Ellipse,
}

pub enum Paint {
    Solid([f32; 4]),
    /// CSS `linear-gradient(<angle>deg, ...)` inside the layer box.
    Linear { angle: f32, stops: &'static [Stop] },
    /// CSS `radial-gradient(<shape> at <cx> <cy>, ...)`, farthest-corner sized.
    Radial { shape: RadialShape, cx: f32, cy: f32, stops: &'static [Stop] },
}

/// A layer box in fractions of the frame: left, top, width, height.
#[derive(Clone, Copy)]
pub struct Rect {
    pub l: f32,
    pub t: f32,
    pub w: f32,
    pub h: f32,
}

const FULL: Rect = Rect { l: 0.0, t: 0.0, w: 1.0, h: 1.0 };

pub enum Clip {
    None,
    Ellipse,
    /// A polygon in fractions of the layer box.
    Polygon(&'static [(f32, f32)]),
}

pub struct Layer {
    pub rect: Rect,
    pub paint: Paint,
    pub clip: Clip,
    pub opacity: f32,
}

/// The width a sample photo has at full size.
pub const FULL_WIDTH: u32 = 4800;

pub struct Scene {
    pub layers: &'static [Layer],
    /// Strength of the organic texture that stands in for real-world detail.
    pub texture: f32,
}

impl Scene {
    /// Rasterise the scene at `width` × `height`.
    pub fn render(&self, width: u32, height: u32) -> SourceImage {
        let (w, h) = (width as usize, height as usize);
        let mut rgb = vec![0u8; w * h * 3];
        super::par_rows(&mut rgb, w * 3, |first_row, band| {
            let mut px = vec![[0.0f32; 3]; w];
            for (i, row) in band.chunks_mut(w * 3).enumerate() {
                let y = first_row + i;
                px.fill([0.0; 3]);
                for layer in self.layers {
                    paint_layer_row(layer, y, w, h, &mut px);
                }
                // Noise is sampled in frame fractions so every resolution shows the same detail.
                let fy = y as f32 / h as f32;
                for (x, out) in row.chunks_exact_mut(3).enumerate() {
                    let fx = x as f32 / w as f32;
                    let n = noise::fbm(fx * 14.0, fy * 9.3) - 0.5;
                    let grain = noise::hash(x as u32, y as u32) - 0.5;
                    let k = self.texture * n * 0.22 + grain * 0.02;
                    for c in 0..3 {
                        let v = px[x][c] * (1.0 + k) + k * 0.08;
                        out[c] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
            }
        });
        // A sample's "original" is the size it renders at with no limit.
        SourceImage { width, height, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None }.at_scale(width as f32 / FULL_WIDTH as f32)
    }
}

fn paint_layer_row(layer: &Layer, y: usize, w: usize, h: usize, px: &mut [[f32; 3]]) {
    let (fw, fh) = (w as f32, h as f32);
    let top = layer.rect.t * fh;
    let height = (layer.rect.h * fh).max(1.0);
    let yc = y as f32 + 0.5;
    if yc < top || yc >= top + height {
        return;
    }
    let left = layer.rect.l * fw;
    let width = layer.rect.w * fw;
    let ly = (yc - top) / height;

    // Horizontal spans of the layer covered on this row.
    let mut spans: Vec<(f32, f32)> = Vec::new();
    match layer.clip {
        Clip::None => spans.push((0.0, 1.0)),
        Clip::Ellipse => {
            let dy = ly * 2.0 - 1.0;
            if dy.abs() < 1.0 {
                let dx = (1.0 - dy * dy).sqrt();
                spans.push(((1.0 - dx) / 2.0, (1.0 + dx) / 2.0));
            }
        }
        Clip::Polygon(points) => {
            let mut xs = Vec::new();
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                if (a.1 <= ly && b.1 > ly) || (b.1 <= ly && a.1 > ly) {
                    xs.push(a.0 + (ly - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(f32::total_cmp);
            for pair in xs.chunks_exact(2) {
                spans.push((pair[0], pair[1]));
            }
        }
    }
    for (s0, s1) in spans {
        let x0 = (left + s0 * width).max(0.0);
        let x1 = (left + s1 * width).min(fw);
        let (i0, i1) = (x0.round() as usize, x1.round() as usize);
        for x in i0..i1.min(w) {
            let lx = (x as f32 + 0.5 - left) / width;
            let c = sample_paint(&layer.paint, lx, ly, width, height, x, y);
            let a = c[3] * layer.opacity;
            let dst = &mut px[x];
            for k in 0..3 {
                dst[k] = dst[k] * (1.0 - a) + c[k] * a;
            }
        }
    }
}

fn sample_paint(paint: &Paint, lx: f32, ly: f32, bw: f32, bh: f32, x: usize, y: usize) -> [f32; 4] {
    match paint {
        Paint::Solid(c) => *c,
        Paint::Linear { angle, stops } => {
            // CSS gradient line: 0deg points up, 180deg points down, through the box centre.
            let rad = angle.to_radians();
            let (dx, dy) = (rad.sin(), -rad.cos());
            let len = (bw * dx).abs() + (bh * dy).abs();
            let px = (lx - 0.5) * bw;
            let py = (ly - 0.5) * bh;
            let mut t = (px * dx + py * dy) / len + 0.5;
            // Wobble hard edges a little so horizons read as terrain, not rulers.
            t += (noise::fbm(x as f32 * 0.004, y as f32 * 0.004) - 0.5) * 0.02;
            gradient(stops, t)
        }
        Paint::Radial { shape, cx, cy, stops } => {
            let (px, py) = ((lx - cx) * bw, (ly - cy) * bh);
            let fx = cx.max(1.0 - cx) * bw;
            let fy = cy.max(1.0 - cy) * bh;
            let t = match shape {
                RadialShape::Circle => (px * px + py * py).sqrt() / (fx * fx + fy * fy).sqrt(),
                RadialShape::Ellipse => {
                    // Farthest-corner ellipse keeps the box's aspect ratio.
                    let s = std::f32::consts::SQRT_2;
                    ((px / (fx * s)).powi(2) + (py / (fy * s)).powi(2)).sqrt()
                }
            };
            gradient(stops, t)
        }
    }
}

fn gradient(stops: &[Stop], t: f32) -> [f32; 4] {
    if t <= stops[0].at {
        return stops[0].color;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.at {
            let span = (b.at - a.at).max(1e-4);
            let k = ((t - a.at) / span).clamp(0.0, 1.0);
            let mut out = [0.0; 4];
            for i in 0..4 {
                out[i] = a.color[i] + (b.color[i] - a.color[i]) * k;
            }
            return out;
        }
    }
    stops[stops.len() - 1].color
}

/// A full-frame linear gradient scene.
macro_rules! linear {
    ($angle:expr, [$($stop:expr),* $(,)?]) => {
        Scene {
            layers: &[Layer {
                rect: FULL,
                paint: Paint::Linear { angle: $angle, stops: &[$($stop),*] },
                clip: Clip::None,
                opacity: 1.0,
            }],
            texture: 0.0,
        }
    };
}

/// The sunset-over-a-lake hero image from the Develop artboard.
pub static HERO: Scene = Scene {
    texture: 0.55,
    layers: &[
        Layer {
            rect: FULL,
            paint: Paint::Linear {
                angle: 180.0,
                stops: &[
                    stop(0x1b2747, 0.0),
                    stop(0x4a4170, 0.30),
                    stop(0xb86a6a, 0.52),
                    stop(0xf0a165, 0.64),
                    stop(0xf7cf86, 0.70),
                ],
            },
            clip: Clip::None,
            opacity: 1.0,
        },
        Layer {
            rect: Rect { l: 0.51, t: 0.38, w: 0.14, h: 0.21 },
            paint: Paint::Radial {
                shape: RadialShape::Circle,
                cx: 0.5,
                cy: 0.5,
                stops: &[stop(0xfff6d8, 0.0), stop(0xffe3a0, 0.30), stop_a(0xffc878, 0.0, 0.70)],
            },
            clip: Clip::Ellipse,
            opacity: 1.0,
        },
        Layer {
            rect: Rect { l: 0.0, t: 0.42, w: 1.0, h: 0.28 },
            paint: Paint::Solid(rgb(0x5a4a72)),
            clip: Clip::Polygon(&[
                (0.0, 0.70),
                (0.10, 0.45),
                (0.18, 0.55),
                (0.30, 0.20),
                (0.42, 0.50),
                (0.52, 0.38),
                (0.63, 0.60),
                (0.74, 0.30),
                (0.86, 0.55),
                (1.0, 0.40),
                (1.0, 1.0),
                (0.0, 1.0),
            ]),
            opacity: 0.85,
        },
        Layer {
            rect: Rect { l: 0.0, t: 0.52, w: 1.0, h: 0.18 },
            paint: Paint::Solid(rgb(0x2a2340)),
            clip: Clip::Polygon(&[
                (0.0, 0.60),
                (0.14, 0.20),
                (0.26, 0.55),
                (0.38, 0.35),
                (0.50, 0.70),
                (0.64, 0.25),
                (0.80, 0.60),
                (0.92, 0.40),
                (1.0, 0.55),
                (1.0, 1.0),
                (0.0, 1.0),
            ]),
            opacity: 1.0,
        },
        Layer {
            rect: Rect { l: 0.0, t: 0.70, w: 1.0, h: 0.30 },
            paint: Paint::Linear {
                angle: 180.0,
                stops: &[
                    stop(0xe9a06b, 0.0),
                    stop(0x9a5f6a, 0.30),
                    stop(0x3a2f4f, 0.70),
                    stop(0x1c1828, 1.0),
                ],
            },
            clip: Clip::None,
            opacity: 1.0,
        },
        Layer {
            rect: Rect { l: 0.0, t: 0.70, w: 1.0, h: 0.12 },
            paint: Paint::Solid(rgb(0x2a2340)),
            clip: Clip::Polygon(&[
                (0.0, 0.0),
                (1.0, 0.0),
                (1.0, 0.40),
                (0.92, 0.55),
                (0.80, 0.35),
                (0.64, 0.70),
                (0.50, 0.25),
                (0.38, 0.60),
                (0.26, 0.40),
                (0.14, 0.75),
                (0.0, 0.35),
            ]),
            opacity: 0.55,
        },
        Layer {
            rect: Rect { l: 0.54, t: 0.70, w: 0.08, h: 0.20 },
            paint: Paint::Linear {
                angle: 180.0,
                stops: &[stop_a(0xffe8b0, 0.75, 0.0), stop_a(0xffe8b0, 0.0, 1.0)],
            },
            clip: Clip::None,
            opacity: 1.0,
        },
        Layer {
            rect: Rect { l: 0.50, t: 0.77, w: 0.16, h: 0.002 },
            paint: Paint::Solid(rgb(0xffe8b0)),
            clip: Clip::None,
            opacity: 0.35,
        },
        Layer {
            rect: Rect { l: 0.52, t: 0.81, w: 0.12, h: 0.002 },
            paint: Paint::Solid(rgb(0xffe8b0)),
            clip: Clip::None,
            opacity: 0.25,
        },
        Layer {
            rect: Rect { l: 0.55, t: 0.85, w: 0.07, h: 0.002 },
            paint: Paint::Solid(rgb(0xffe8b0)),
            clip: Clip::None,
            opacity: 0.18,
        },
        Layer {
            rect: Rect { l: 0.0, t: 0.86, w: 1.0, h: 0.14 },
            paint: Paint::Solid(rgb(0x0d0b14)),
            clip: Clip::Polygon(&[
                (0.0, 0.40),
                (0.18, 0.55),
                (0.35, 0.30),
                (0.48, 0.60),
                (0.62, 0.45),
                (1.0, 0.70),
                (1.0, 1.0),
                (0.0, 1.0),
            ]),
            opacity: 1.0,
        },
    ],
};

/// The rest of the sample shoot, from the Library artboard's thumbnails.
pub static SAMPLES: [Scene; 19] = [
    linear!(180.0, [stop(0x24324f, 0.0), stop(0x6c5b86, 0.45), stop(0xe59a6b, 0.68), stop(0x1a1726, 0.69), stop(0x0e0c14, 1.0)]),
    linear!(180.0, [stop(0x9cc3d8, 0.0), stop(0xd9e6ea, 0.48), stop(0x5e7f6a, 0.49), stop(0x2f4a3a, 1.0)]),
    linear!(180.0, [stop(0x06121c, 0.0), stop(0x0f3b3a, 0.30), stop(0x3fd08a, 0.45), stop(0x0f2a3a, 0.62), stop(0x070b12, 1.0)]),
    linear!(160.0, [stop(0x0b1d2e, 0.0), stop(0x174a63, 0.5), stop(0x7ab6c4, 1.0)]),
    linear!(180.0, [stop(0xe7eef2, 0.0), stop(0xbfd0db, 0.55), stop(0xf2f4f5, 0.56), stop(0xc9d3d8, 1.0)]),
    linear!(200.0, [stop(0xcfd6dc, 0.0), stop(0x8a97a3, 0.5), stop(0x3d4651, 1.0)]),
    linear!(180.0, [stop(0x0c0f1a, 0.0), stop(0x1c2440, 0.60), stop(0xd1a35a, 0.61), stop(0x3a2a1a, 1.0)]),
    linear!(180.0, [stop(0x5a7f3a, 0.0), stop(0x2f4f22, 0.60), stop(0x1b2b14, 1.0)]),
    Scene {
        layers: &[Layer {
            rect: FULL,
            paint: Paint::Radial {
                shape: RadialShape::Circle,
                cx: 0.5,
                cy: 0.42,
                stops: &[stop(0xd9a07a, 0.0), stop(0xd9a07a, 0.20), stop(0x3a2a24, 0.21), stop(0x1b1514, 1.0)],
            },
            clip: Clip::None,
            opacity: 1.0,
        }],
        texture: 0.0,
    },
    linear!(180.0, [stop(0x3d5a80, 0.0), stop(0x98c1d9, 0.50), stop(0xe0fbfc, 0.51), stop(0xee6c4d, 1.0)]),
    linear!(180.0, [stop(0x2b3a55, 0.0), stop(0x8e9aaf, 0.55), stop(0x3b4a3f, 0.56), stop(0x1f2a22, 1.0)]),
    linear!(135.0, [stop(0x1d1d1d, 0.0), stop(0x5c5c5c, 0.5), stop(0xd4d4d4, 1.0)]),
    linear!(180.0, [stop(0xf6d6ad, 0.0), stop(0xe8a87c, 0.40), stop(0x85586f, 0.70), stop(0x2b1d2e, 1.0)]),
    linear!(180.0, [stop(0x0f2027, 0.0), stop(0x203a43, 0.5), stop(0x2c5364, 1.0)]),
    linear!(180.0, [stop(0xa8c0ff, 0.0), stop(0xe4ecff, 0.52), stop(0x4c6b5a, 0.53), stop(0x24382c, 1.0)]),
    Scene {
        layers: &[Layer {
            rect: FULL,
            paint: Paint::Radial {
                shape: RadialShape::Ellipse,
                cx: 0.5,
                cy: 1.0,
                stops: &[stop(0xffb36b, 0.0), stop(0xa2456b, 0.40), stop(0x1a1030, 1.0)],
            },
            clip: Clip::None,
            opacity: 1.0,
        }],
        texture: 0.0,
    },
    linear!(180.0, [stop(0x384a5c, 0.0), stop(0x6f8597, 0.45), stop(0xc9d6df, 0.46), stop(0x8fa3b0, 1.0)]),
    linear!(180.0, [stop(0x11151c, 0.0), stop(0x212d40, 0.40), stop(0x364156, 0.70), stop(0x7d4e57, 1.0)]),
    linear!(180.0, [stop(0xd7e3e8, 0.0), stop(0x9fb8c2, 0.60), stop(0x2d4a53, 0.61), stop(0x13262c, 1.0)]),
];

/// Scene `index` of the sample shoot (0 is the hero image).
pub fn sample(index: usize) -> &'static Scene {
    if index == 0 { &HERO } else { &SAMPLES[(index - 1) % SAMPLES.len()] }
}
