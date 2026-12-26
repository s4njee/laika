//! Film negative conversion in linear capture RGB. The unexposed film base defines
//! zero density per channel. Relative optical density is mapped back to positive
//! light, with per-channel corrections for the different responses of colour film.

use serde_json::{Value, json};

use super::{
    SourceImage,
    develop::srgb_to_linear,
    lens::LensGain,
    luma, par_lines,
    space::{FROM_PROPHOTO, TO_PROPHOTO, matrix_rgb},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stock {
    Colour,
    Monochrome,
}

impl Stock {
    pub const ALL: [Self; 2] = [Self::Colour, Self::Monochrome];

    pub fn id(self) -> &'static str {
        match self {
            Self::Colour => "colour",
            Self::Monochrome => "monochrome",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Colour => "Colour film",
            Self::Monochrome => "Black-and-white film",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stock| stock.id() == value)
    }
}

pub const MIN_BALANCE: f32 = 0.25;
pub const MAX_BALANCE: f32 = 4.0;
const MIN_BASE: f32 = 0.0001;
/// Limit the amplification of scanner black and read noise at very high densities.
const MIN_TRANSMITTANCE: f32 = 1.0 / 4096.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Negative {
    pub stock: Stock,
    base: Option<[f32; 3]>,
    balance: [f32; 3],
}

impl Negative {
    pub fn new(stock: Stock) -> Self {
        Self {
            stock,
            base: None,
            balance: [1.0; 3],
        }
    }

    pub fn base(self) -> Option<[f32; 3]> {
        self.base
    }

    pub fn balance(self) -> [f32; 3] {
        self.balance
    }

    pub fn set_base(&mut self, base: [f32; 3]) -> bool {
        if !matrix_rgb(TO_PROPHOTO, base).iter().all(|value| (MIN_BASE..=64.0).contains(value)) {
            return false;
        }
        self.base = Some(base);
        true
    }

    pub fn set_balance(&mut self, channel: usize, value: f32) {
        if value.is_finite() {
            self.balance[channel] = value.clamp(MIN_BALANCE, MAX_BALANCE);
        }
    }

    /// Equalize the optical densities of a patch that was neutral in the original scene.
    /// Keeping green fixed preserves its brightness.
    pub fn balance_from_neutral(&mut self, sample: [f32; 3]) -> bool {
        let Some(base) = self.base else { return false };
        let sample = matrix_rgb(TO_PROPHOTO, sample);
        let base = matrix_rgb(TO_PROPHOTO, base);
        if self.stock == Stock::Monochrome || !sample.iter().all(|&c| c.is_finite() && c > 0.0) {
            return false;
        }
        let density = [0, 1, 2].map(|c| (base[c] / sample[c]).log2());
        if !density.iter().all(|d| (0.12..=10.0).contains(d)) {
            return false;
        }
        let green = density[1] * self.balance[1];
        let balance = density.map(|d| green / d);
        if !balance.iter().all(|b| (MIN_BALANCE..=MAX_BALANCE).contains(b)) {
            return false;
        }
        self.balance = balance;
        true
    }

    pub(crate) fn active(self) -> Option<Conversion> {
        let inverse_base = matrix_rgb(TO_PROPHOTO, self.base?).map(f32::recip);
        let exponent = match self.stock {
            Stock::Colour => self.balance.map(|value| -0.5 * value),
            Stock::Monochrome => [-0.5; 3],
        };
        Some(Conversion {
            inverse_base,
            exponent,
            mono: self.stock == Stock::Monochrome,
        })
    }

    pub(crate) fn to_json(self) -> Value {
        json!({ "stock": self.stock.id(), "base": self.base, "balance": self.balance })
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        fn triplet(value: &Value) -> Option<[f32; 3]> {
            let [a, b, c] = value.as_array()?.as_slice() else { return None };
            Some([a.as_f64()? as f32, b.as_f64()? as f32, c.as_f64()? as f32])
        }
        let mut negative = Self::new(Stock::from_id(value["stock"].as_str()?)?);
        if let Some(base) = triplet(&value["base"]) {
            negative.set_base(base);
        }
        if let Some(balance) = triplet(&value["balance"]) {
            for (channel, value) in balance.into_iter().enumerate() {
                negative.set_balance(channel, value);
            }
        }
        Some(negative)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Conversion {
    inverse_base: [f32; 3],
    exponent: [f32; 3],
    mono: bool,
}

impl Conversion {
    fn pixel(self, light: [f32; 3], gain: f32) -> [f32; 3] {
        // Wide primaries keep strongly coloured transmission from folding around sRGB's
        // gamut. Six stops of density put the default white at 1.0. Positive highlights
        // above that stay available to the normal develop controls.
        let light = matrix_rgb(TO_PROPHOTO, light);
        let wide = [0, 1, 2].map(|c| {
            let transmittance = (light[c] * gain * self.inverse_base[c]).clamp(MIN_TRANSMITTANCE, 1.0);
            (transmittance.powf(self.exponent[c]) - 1.0) / 7.0
        });
        let positive = matrix_rgb(FROM_PROPHOTO, wide);
        if self.mono { [luma(positive); 3] } else { positive }
    }

    /// Convert a whole source or a tile, with capture vignetting corrected in its
    /// original coordinates before the nonlinear inversion.
    pub(crate) fn source(self, source: &SourceImage, lens: Option<&LensGain>, origin: (i64, i64)) -> SourceImage {
        let width = source.width as usize;
        let row = (width * 3).max(1);
        let mut linear = vec![0.0f32; source.rgb.len()];
        par_lines(&mut linear, row, |first, band| {
            for (dy, rgb) in band.chunks_mut(row).enumerate() {
                let y = first + dy;
                for (x, out) in rgb.chunks_exact_mut(3).enumerate() {
                    let at = (y * width + x) * 3;
                    let light = [0, 1, 2].map(|c| match &source.linear {
                        Some(linear) => linear[at + c],
                        None => srgb_to_linear(f32::from(source.rgb[at + c]) / 255.0),
                    });
                    let gain = lens.map_or(1.0, |lens| {
                        lens.at((origin.0 + x as i64) as f32 + 0.5, (origin.1 + y as i64) as f32 + 0.5)
                    });
                    out.copy_from_slice(&self.pixel(light, gain));
                }
            }
        });
        let mut positive = SourceImage::from_wide(source.width, source.height, linear)
            .at_scale(source.scale)
            .with_shot(source.shot.clone());
        positive.as_shot = source.as_shot;
        positive
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::imaging::{DEFAULT_WHITE, Param, Prepared, Settings, Show, develop_region_to, develop16, space::Target};

    pub const BASE: [f32; 3] = [0.77, 0.35, 0.14];
    pub const WIDTH: u32 = 320;
    pub const HEIGHT: u32 = 180;

    pub fn scan(x: u32, y: u32, frame: u32) -> [f32; 3] {
        let stripe = x / (WIDTH / 5);
        let density = [0.0, 1.6, 2.9, 4.0, 5.15][stripe as usize];
        let colour = if stripe > 0 && y > (HEIGHT * 3 / 4) {
            [0.2, -0.3, 0.5 * frame as f32]
        } else {
            [0.0; 3]
        };
        let base = matrix_rgb(TO_PROPHOTO, BASE);
        let wide = [0, 1, 2].map(|c| base[c] * 2.0f32.powf(-(density + colour[c]) * [0.8, 1.0, 1.25][c]));
        matrix_rgb(FROM_PROPHOTO, wide)
    }

    fn settings(stock: Stock) -> Settings {
        let mut film = Negative::new(stock);
        assert!(film.set_base(BASE));
        if stock == Stock::Colour {
            assert!(film.balance_from_neutral(scan(WIDTH / 2, HEIGHT / 2, 0)));
        }
        let mut settings = Settings::default();
        settings.negative = Some(film);
        settings
    }

    #[test]
    fn film_negative_calibration_round_trips_and_neutralizes_the_roll() {
        use crate::catalog::Catalog;
        use crate::sync_settings::{Copied, Group, merge};
        let catalog = Catalog::sample();
        let mut source = catalog.photos()[0].clone();
        let mut destination = catalog.photos()[1].clone();
        source.settings = settings(Stock::Colour);
        destination.settings.set(Param::Saturation, -12.0);
        assert_eq!(Group::changed(&Settings::default(), &source.settings), [Group::Negative]);
        let roll_settings = merge(&destination, &Copied::of(&source), &[Group::Negative]);
        assert_eq!(roll_settings.negative, source.settings.negative);
        assert_eq!(roll_settings.get(Param::Saturation), -12.0);
        assert_eq!(
            crate::db::settings_from_json(&crate::db::settings_to_json(&roll_settings)),
            roll_settings
        );

        let exposure = roll_settings.with(&[(Param::Exposure, 0.75)]);
        for frame in 0..3 {
            let data: Vec<f32> = (0..HEIGHT).flat_map(|y| (0..WIDTH).flat_map(move |x| scan(x, y, frame))).collect();
            let prepared = Prepared::new(Arc::new(SourceImage::from_wide(WIDTH, HEIGHT, data)));
            let image = develop16(&prepared, &roll_settings, DEFAULT_WHITE);
            let bright = develop16(&prepared, &exposure, DEFAULT_WHITE);
            let mut last = 0;
            for stripe in 0..5 {
                let x = stripe * (WIDTH / 5) + (WIDTH / 10);
                let at = ((HEIGHT / 2 * WIDTH + x) * 3) as usize;
                let rgb = &image.rgb[at..at + 3];
                assert!(
                    rgb.iter().max().unwrap() - rgb.iter().min().unwrap() <= 2,
                    "frame {frame} stripe {stripe} {rgb:?}"
                );
                if stripe == 0 {
                    assert_eq!(rgb, [0; 3], "clear film prints black");
                } else {
                    assert!(
                        rgb[0] > last && bright.rgb[at] > rgb[0],
                        "density and Exposure raise positive brightness"
                    );
                }
                last = rgb[0];
            }
            let positive = prepared.positive(&roll_settings).unwrap();
            assert!(
                Arc::ptr_eq(&positive, &prepared.positive(&exposure).unwrap()),
                "tone edits reuse the conversion"
            );
            let mono = develop16(&prepared, &settings(Stock::Monochrome), DEFAULT_WHITE);
            assert!(mono.rgb.chunks_exact(3).all(|rgb| rgb[0] == rgb[1] && rgb[1] == rgb[2]));
        }
    }

    #[test]
    fn film_negative_tiles_and_gpu_apply_the_same_capture_conversion() {
        let settings = settings(Stock::Colour).with(&[(Param::LensVignetting, 34.0), (Param::Exposure, 0.35)]);
        let data: Vec<_> = (0..HEIGHT).flat_map(|y| (0..WIDTH).flat_map(move |x| scan(x, y, 1))).collect();
        let source = Arc::new(SourceImage::from_wide(WIDTH, HEIGHT, data.clone()));
        let prepared = Prepared::new(source);
        let cpu = crate::imaging::develop(&prepared, &settings, DEFAULT_WHITE);
        let (start, width) = (51usize, 183usize);
        let region = data
            .chunks_exact(WIDTH as usize * 3)
            .flat_map(|line| line[start * 3..(start + width) * 3].iter().copied())
            .collect();
        let region = SourceImage::from_wide(width as u32, HEIGHT, region);
        let tiled = develop_region_to(
            &region,
            0,
            (start as i64, 0),
            (WIDTH, HEIGHT),
            &prepared,
            &settings,
            DEFAULT_WHITE,
            Show::Photo,
            &Target::SRGB,
        );
        for (tile, line) in tiled.bgra.chunks_exact(width * 4).zip(cpu.bgra.chunks_exact(WIDTH as usize * 4)) {
            assert_eq!(tile, &line[start * 4..(start + width) * 4]);
        }
        if crate::imaging::gpu::available() {
            let gpu = crate::imaging::gpu::develop(&prepared, &settings, DEFAULT_WHITE).expect("GPU accepted the positive");
            assert!(cpu.bgra.iter().zip(gpu.bgra).all(|(a, b)| a.abs_diff(b) <= 1));
        } else {
            eprintln!("No GPU available to compare film conversion");
        }
    }
}
