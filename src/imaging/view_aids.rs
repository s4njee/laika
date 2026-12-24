//! Display-referred preview overlays and scopes.

pub(crate) const SCOPE_WIDTH: u32 = 128;
pub(crate) const SCOPE_HEIGHT: u32 = 80;
const OVERLAY_EDGE: u32 = 960;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Overlay {
    pub peaking: Option<([u8; 3], u32)>,
    pub zebras: Option<u32>,
}

pub(crate) struct Preview<'a> {
    pub bgra: &'a [u8],
    pub width: u32,
    pub height: u32,
}

impl Preview<'_> {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        [self.bgra[at + 2], self.bgra[at + 1], self.bgra[at]]
    }

    fn scaled(&self, x: u32, y: u32, w: u32, h: u32) -> [u8; 3] {
        let at = |index: u32, to: u32, from: u32| {
            (((f64::from(index) + 0.5) / f64::from(to)) * f64::from(from)) as u32
        };
        self.pixel(at(x, w, self.width), at(y, h, self.height))
    }

    fn box_luma(&self, x: u32, y: u32, w: u32, h: u32) -> f32 {
        let span = |index: u32, from: u32, to: u32| {
            let at = |edge: u32| (u64::from(edge) * u64::from(from) / u64::from(to)) as u32;
            at(index)..at(index + 1)
        };
        let columns = span(x, self.width, w);
        let rows = span(y, self.height, h);
        let count = columns.len() * rows.len();
        let sum: f32 = rows
            .flat_map(|y| columns.clone().map(move |x| luma(self.pixel(x, y))))
            .sum();
        sum / count as f32
    }
}

fn luma([r, g, b]: [u8; 3]) -> f32 {
    (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0
}

/// Transparent BGRA over the photo. The second derivative marks narrow edges, while a
/// smoothed derivative across the edge suppresses single-pixel noise.
pub(crate) fn overlay(preview: &Preview, options: Overlay) -> image::RgbaImage {
    let scale = (OVERLAY_EDGE as f32 / preview.width.max(preview.height) as f32).min(1.0);
    let width = (preview.width as f32 * scale).round().max(1.0) as u32;
    let height = (preview.height as f32 * scale).round().max(1.0) as u32;
    let signal: Vec<f32> = (0..height)
        .flat_map(|y| (0..width).map(move |x| preview.box_luma(x, y, width, height)))
        .collect();
    let level = |x: u32, y: u32| signal[(y * width + x) as usize];
    let edge = options.peaking.map(|(colour, threshold)| {
        let cutoff = 0.025 + 0.34 * (threshold as f32 / 100.0).powi(2);
        (colour, cutoff)
    });
    image::RgbaImage::from_fn(width, height, |x, y| {
        let v = level(x, y);
        let mut mark = [0; 4];
        if options.zebras.is_some_and(|t| v + 1e-6 >= t as f32 / 100.0) {
            let ink = if (x + y) % 12 < 6 { 10 } else { 252 };
            mark = [ink, ink, ink, 146];
        }
        if let Some(([r, g, b], cutoff)) = edge
            && x > 0
            && y > 0
            && x + 1 < width
            && y + 1 < height
        {
            let xx = |row| level(x - 1, row) + level(x + 1, row) - 2.0 * level(x, row);
            let yy = |col| level(col, y - 1) + level(col, y + 1) - 2.0 * level(col, y);
            let horizontal = (xx(y - 1) + 2.0 * xx(y) + xx(y + 1)).abs() * 0.25;
            let vertical = (yy(x - 1) + 2.0 * yy(x) + yy(x + 1)).abs() * 0.25;
            let response = horizontal.max(vertical);
            if response > cutoff {
                let alpha = (134.0 + 96.0 * ((response - cutoff) / cutoff).min(1.0)).round() as u8;
                mark = [b, g, r, alpha];
            }
        }
        image::Rgba(mark)
    })
}

/// A luma waveform or three separate red, green and blue traces. Each bin holds how many
/// pixels near that horizontal position have that signal level.
pub(crate) fn scope(preview: &Preview, parade: bool) -> image::RgbaImage {
    let lanes = if parade { 3 } else { 1 };
    let mut bins = vec![0u32; (SCOPE_WIDTH * SCOPE_HEIGHT * lanes) as usize];
    let rows = preview.height.min(256);
    for x in 0..SCOPE_WIDTH {
        for y in 0..rows {
            let rgb = preview.scaled(x, y, SCOPE_WIDTH, rows);
            let values = if parade {
                rgb.map(|c| f32::from(c) / 255.0)
            } else {
                [luma(rgb), 0.0, 0.0]
            };
            for lane in 0..lanes {
                let level = (values[lane as usize].clamp(0.0, 1.0) * (SCOPE_HEIGHT - 1) as f32
                    + 0.5) as u32;
                let row = SCOPE_HEIGHT - 1 - level;
                bins[((row * lanes + lane) * SCOPE_WIDTH + x) as usize] += 1;
            }
        }
    }
    let white = rows.max(1) as f32;
    image::RgbaImage::from_fn(SCOPE_WIDTH * lanes, SCOPE_HEIGHT, |x, y| {
        let count = bins[(y * SCOPE_WIDTH * lanes + x) as usize];
        let guide: u8 = if y == 0 || y == SCOPE_HEIGHT - 1 || y == SCOPE_HEIGHT / 2 {
            35
        } else {
            16
        };
        let colour: [u8; 3] = if parade {
            [[241, 91, 94], [93, 221, 133], [103, 158, 255]][(x / SCOPE_WIDTH) as usize]
        } else {
            [177, 226, 217]
        };
        let density = if count == 0 {
            0.0
        } else {
            0.30 + 0.70 * (count as f32 / white).sqrt()
        };
        let [r, g, b] =
            colour.map(|channel| (f32::from(guide) + f32::from(channel - guide) * density) as u8);
        image::Rgba([b, g, r, 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewing_aids_zebras_and_scopes_use_the_signal_at_each_column() {
        let pixels = [20, 70, 240, 255, 248, 248, 248, 255];
        let preview = Preview {
            bgra: &pixels,
            width: 2,
            height: 1,
        };
        let zebras = overlay(
            &preview,
            Overlay {
                zebras: Some(95),
                peaking: None,
            },
        );
        assert_eq!(zebras.get_pixel(0, 0).0[3], 0);
        assert!(zebras.get_pixel(1, 0).0[3] > 0);
        assert!(
            overlay(
                &preview,
                Overlay {
                    zebras: Some(100),
                    peaking: None
                }
            )
            .pixels()
            .all(|p| p.0[3] == 0)
        );

        let parade = scope(&preview, true);
        for (lane, codes, component) in [(0, [240, 248], 2), (1, [70, 248], 1), (2, [20, 248], 0)] {
            for (half, code) in codes.into_iter().enumerate() {
                let row = SCOPE_HEIGHT
                    - 1
                    - (code as f32 / 255.0 * (SCOPE_HEIGHT - 1) as f32).round() as u32;
                let x = lane * SCOPE_WIDTH + half as u32 * SCOPE_WIDTH / 2 + 8;
                assert!(parade.get_pixel(x, row).0[component] > 100);
                assert!(parade.get_pixel(x, (row + 14) % SCOPE_HEIGHT).0[component] <= 35);
            }
        }
        let waveform = scope(&preview, false);
        assert_eq!(waveform.width(), SCOPE_WIDTH);
        let y = |rgb| SCOPE_HEIGHT - 1 - (luma(rgb) * (SCOPE_HEIGHT - 1) as f32).round() as u32;
        assert!(waveform.get_pixel(8, y([240, 70, 20])).0[1] > 100);
        assert!(waveform.get_pixel(100, y([248; 3])).0[1] > 100);
    }
}
