//! Adobe .cube tables and Resolve-style shaper tables. Samples remain in floating point
//! through interpolation and are evaluated in the colour encoding chosen at import.

use super::{develop::encode_srgb, space};

/// The file and its parsed table must fit comfortably in the settings archive and GPU buffer.
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LutSpace {
    #[default]
    Srgb = 1,
    LinearSrgb = 2,
    Rec709 = 3,
}

impl LutSpace {
    pub const ALL: [Self; 3] = [Self::Srgb, Self::LinearSrgb, Self::Rec709];

    pub fn id(self) -> &'static str {
        ["srgb", "linear-srgb", "rec709-gamma24"][self as usize - 1]
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|space| space.id() == id)
    }

    pub fn label(self) -> &'static str {
        ["sRGB", "Linear sRGB", "Rec. 709 (gamma 2.4)"][self as usize - 1]
    }

    fn from_srgb(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Srgb => rgb,
            Self::LinearSrgb => rgb.map(space::decode),
            Self::Rec709 => rgb.map(|c| space::decode(c).abs().powf(1.0 / 2.4).copysign(c)),
        }
    }

    fn to_srgb(self, rgb: [f32; 3]) -> [f32; 3] {
        let srgb = |c: f32| encode_srgb(c.abs()).copysign(c);
        match self {
            Self::Srgb => rgb,
            Self::LinearSrgb => rgb.map(srgb),
            Self::Rec709 => rgb.map(|c| srgb(c.abs().powf(2.4).copysign(c))),
        }
    }
}

#[derive(Clone, Copy)]
struct Domain {
    low: [f32; 3],
    high: [f32; 3],
}

impl Default for Domain {
    fn default() -> Self {
        Self {
            low: [0.0; 3],
            high: [1.0; 3],
        }
    }
}

impl Domain {
    fn valid(self) -> bool {
        (0..3).all(|c| {
            let span = self.high[c] - self.low[c];
            span > 0.0 && span.is_normal()
        })
    }

    fn clamp(self, input: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|c| input[c].clamp(self.low[c], self.high[c]))
    }

    fn unit(self, input: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|c| ((input[c] - self.low[c]) / (self.high[c] - self.low[c])).clamp(0.0, 1.0))
    }

    fn pack(self, values: &mut Vec<f32>) {
        values.extend(self.low);
        values.extend(self.high);
    }
}

struct Table {
    size: usize,
    domain: Domain,
    samples: Vec<[f32; 3]>,
}

pub(super) struct CreativeLut {
    space: LutSpace,
    shaper: Option<Table>,
    cube: Option<Table>,
}

impl CreativeLut {
    pub(super) fn parse(source: &str, space: LutSpace) -> Result<(Option<String>, String, Self), String> {
        if source.len() > MAX_BYTES {
            return Err("The LUT exceeds the 16 MB file limit.".into());
        }
        let mut title = None;
        let mut domain = Domain::default();
        let mut domain_set = [false; 2];
        let mut shaper_domain = None;
        let mut cube_domain = None;
        let (mut shaper_size, mut edge) = (0, 0);
        let mut samples = Vec::new();
        let mut cleaned = String::new();
        let separator = if source.contains('\n') { '\n' } else { '\r' };
        for (line_number, line) in source.trim_start_matches('\u{feff}').split(separator).enumerate() {
            let error = |detail: &str| format!("Line {}: {detail}", line_number + 1);
            let line = uncomment(line).trim();
            let mut fields = line.split_ascii_whitespace();
            let Some(key) = fields.next() else { continue };
            let rest = line[key.len()..].trim();
            if key == "TITLE" {
                if title.is_some() || !samples.is_empty() {
                    return Err(error("Expected a single title before table values."));
                }
                let name = rest
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .ok_or_else(|| error("Quote the LUT title."))?;
                title = Some(name.trim().to_owned());
                continue;
            }
            let header = matches!(
                key,
                "DOMAIN_MIN" | "DOMAIN_MAX" | "LUT_1D_SIZE" | "LUT_3D_SIZE" | "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE"
            );
            if header && !samples.is_empty() {
                return Err(error("Place LUT headers before the samples."));
            }
            match key {
                "LUT_1D_SIZE" => {
                    shaper_size = size(rest, shaper_size, 65_536).ok_or_else(|| error("Expected one 1D size from 2 to 65536."))?
                }
                "LUT_3D_SIZE" => edge = size(rest, edge, 128).ok_or_else(|| error("Expected one 3D size from 2 to 128."))?,
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let high = key == "DOMAIN_MAX";
                    let index = usize::from(high);
                    if domain_set[index] {
                        return Err(error("The domain limit is repeated."));
                    }
                    let value = numbers(fields).ok_or_else(|| error("Expected three finite domain values."))?;
                    if high {
                        domain.high = value;
                    } else {
                        domain.low = value;
                    }
                    domain_set[index] = true;
                }
                "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                    let target = if key == "LUT_1D_INPUT_RANGE" {
                        &mut shaper_domain
                    } else {
                        &mut cube_domain
                    };
                    let [low, high] = numbers(fields).ok_or_else(|| error("Expected a finite lower and upper input value."))?;
                    if target.is_some() {
                        return Err(error("The input range is repeated."));
                    }
                    *target = Some(Domain {
                        low: [low; 3],
                        high: [high; 3],
                    });
                }
                _ => {
                    let rgb = numbers(line.split_ascii_whitespace()).ok_or_else(|| error("Expected an RGB sample or a .cube keyword."))?;
                    if samples.len() >= shaper_size + edge * edge * edge {
                        return Err(error("There are more samples than the LUT sizes declare."));
                    }
                    samples.push(rgb);
                }
            }
            // Keep only rendering data in the archive. Comments can contain local paths.
            cleaned.push_str(line);
            cleaned.push('\n');
        }
        let cube_count = edge * edge * edge;
        if samples.is_empty() || samples.len() != shaper_size + cube_count {
            return Err(format!("Expected {} samples, found {}.", shaper_size + cube_count, samples.len()));
        }
        if !domain.valid()
            || shaper_domain.is_some_and(|d| !d.valid() || shaper_size == 0)
            || cube_domain.is_some_and(|d| !d.valid() || edge == 0)
        {
            return Err("The LUT input range is invalid.".into());
        }
        let cube_samples = samples.split_off(shaper_size);
        let shaper = (shaper_size > 0).then_some(Table {
            size: shaper_size,
            domain: shaper_domain.unwrap_or(domain),
            samples,
        });
        let cube = (edge > 0).then_some(Table {
            size: edge,
            domain: cube_domain.unwrap_or(if shaper.is_some() { Domain::default() } else { domain }),
            samples: cube_samples,
        });
        Ok((title, cleaned, Self { space, shaper, cube }))
    }

    pub(super) fn apply(&self, rgb: [f32; 3], amount: f32) -> [f32; 3] {
        let input = self.space.from_srgb(rgb);
        let domain = self.shaper.as_ref().or(self.cube.as_ref()).expect("validated table").domain;
        let inside = domain.clamp(input);
        let mut value = inside;
        if let Some(shaper) = &self.shaper {
            let (low, fraction) = position(shaper.domain.unit(value), shaper.size);
            value = [0, 1, 2].map(|c| {
                let a = shaper.samples[low[c]][c];
                a + (shaper.samples[low[c] + 1][c] - a) * fraction[c]
            });
        }
        if let Some(cube) = &self.cube {
            value = tetrahedral(&cube.samples, cube.size, cube.domain.unit(value));
        }
        let (before, after) = (self.space.to_srgb(inside), self.space.to_srgb(value));
        [0, 1, 2].map(|c| rgb[c] + (after[c] - before[c]) * amount)
    }

    pub(super) fn pack(&self, values: &mut Vec<f32>) {
        let shaper_size = self.shaper.as_ref().map_or(0, |table| table.size);
        let edge = self.cube.as_ref().map_or(0, |table| table.size);
        values.extend([self.space as u8 as f32, shaper_size as f32, edge as f32]);
        self.shaper.as_ref().map_or(Domain::default(), |table| table.domain).pack(values);
        self.cube.as_ref().map_or(Domain::default(), |table| table.domain).pack(values);
        for table in self.shaper.iter().chain(&self.cube) {
            values.extend(table.samples.iter().flatten());
        }
    }
}

fn uncomment(line: &str) -> &str {
    let mut quoted = false;
    for (index, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..index],
            _ => {}
        }
    }
    line
}

fn numbers<'a, const N: usize>(mut fields: impl Iterator<Item = &'a str>) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for value in &mut out {
        *value = fields.next()?.parse::<f32>().ok().filter(|n| n.is_finite() && n.abs() <= 1e9)?;
    }
    fields.next().is_none().then_some(out)
}

fn size(text: &str, previous: usize, max: usize) -> Option<usize> {
    (previous == 0)
        .then(|| text.parse().ok().filter(|n| (2..=max).contains(n)))
        .flatten()
}

fn position(unit: [f32; 3], size: usize) -> ([usize; 3], [f32; 3]) {
    let position = unit.map(|c| c * (size - 1) as f32);
    let low = position.map(|c| (c as usize).min(size - 2));
    (low, [0, 1, 2].map(|c| position[c] - low[c] as f32))
}

// Sort the fractions to find the simplex containing the pixel. Walk its four vertices from
// low to high, moving on the largest fractional axis first.
fn tetrahedral(samples: &[[f32; 3]], edge: usize, unit: [f32; 3]) -> [f32; 3] {
    let (low, f) = position(unit, edge);
    let mut axes = [0, 1, 2];
    if f[axes[0]] < f[axes[1]] {
        axes.swap(0, 1);
    }
    if f[axes[1]] < f[axes[2]] {
        axes.swap(1, 2);
    }
    if f[axes[0]] < f[axes[1]] {
        axes.swap(0, 1);
    }
    let [x, y, z] = axes;
    let stride = [1, edge, edge * edge];
    let first = low[0] + low[1] * edge + low[2] * edge * edge;
    let vertices = [
        first,
        first + stride[x],
        first + stride[x] + stride[y],
        first + stride[x] + stride[y] + stride[z],
    ];
    let weight = [1.0 - f[x], f[x] - f[y], f[y] - f[z], f[z]];
    [0, 1, 2].map(|c| (0..4).map(|i| samples[vertices[i]][c] * weight[i]).sum())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const ONE_D: &str = "TITLE \"Warm #1\"\nLUT_1D_SIZE 3\n0.08 0.02 0\n0.58 0.43 0.35\n1 0.98 0.92\n";

    pub fn cube(edge: usize) -> String {
        use std::fmt::Write as _;
        let mut out = format!("TITLE \"Warm gradient\"\nLUT_3D_SIZE {edge}\n");
        for b in 0..edge {
            for g in 0..edge {
                for r in 0..edge {
                    let [r, g, b] = [r, g, b].map(|c| c as f32 / (edge - 1) as f32);
                    writeln!(
                        &mut out,
                        "{} {} {}",
                        0.04 + 0.78 * r + 0.09 * g * b,
                        0.015 + 0.90 * g,
                        0.01 + 0.84 * b
                    )
                    .unwrap();
                }
            }
        }
        out
    }

    pub const COMBINED: &str = concat!(
        "LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n",
        "LUT_1D_INPUT_RANGE 0 2\nLUT_3D_INPUT_RANGE 0 1\n",
        "0 0 0\n1 1 1\n",
        "0 0 0\n0 1 0\n0 0 1\n0 1 1\n1 0 0\n1 1 0\n1 0 1\n1 1 1\n",
    );

    #[test]
    fn creative_lut_reads_channels_ranges_shapers_and_legacy_lines() {
        let text = "\u{feff}TITLE \"Warm #1\" # title\r# /home/studio/LUT.cube\rDOMAIN_MAX 1 2 4\rLUT_1D_SIZE 2\r0 0 0\r1 1 1\r";
        let (title, clean, lut) = CreativeLut::parse(text, LutSpace::Srgb).unwrap();
        assert_eq!(title.as_deref(), Some("Warm #1"));
        assert!(!clean.contains("/home"));
        assert_eq!(lut.apply([0.5, 1.0, 2.0], 1.0), [0.5; 3]);
        assert_eq!(lut.apply([0.5, 1.0, 2.0], 0.5), [0.5, 0.75, 1.25]);
        let combined = CreativeLut::parse(COMBINED, LutSpace::Srgb).unwrap().2;
        assert_eq!(combined.apply([0.5, 1.0, 1.5], 1.0), [0.75, 0.25, 0.5]);
        let linear = CreativeLut::parse(ONE_D, LutSpace::LinearSrgb).unwrap().2;
        let gamma = CreativeLut::parse(ONE_D, LutSpace::Rec709).unwrap().2;
        assert_ne!(linear.apply([0.5; 3], 1.0), gamma.apply([0.5; 3], 1.0));
    }

    #[test]
    fn creative_lut_rejects_invalid_tables() {
        for source in [
            "LUT_1D_SIZE 2\n0 0 NaN\n1 1 1",
            "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n0 0 0",
            "LUT_3D_SIZE 33\n0 0 0",
            "LUT_3D_SIZE 500\n",
            "DOMAIN_MIN 0 2 0\nLUT_1D_SIZE 2\n0 0 0\n1 1 1",
            "LUT_1D_SIZE 2\nLUT_3D_INPUT_RANGE 0 1\n0 0 0\n1 1 1",
        ] {
            assert!(CreativeLut::parse(source, LutSpace::Srgb).is_err(), "{source}");
        }
    }
}
