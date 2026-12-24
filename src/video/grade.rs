//! Build the same RGB transform for FFmpeg preview, playback, and export.

use std::{
    fs::File,
    io::{BufWriter, Write},
    process::Command,
};

use crate::imaging::{
    DEFAULT_WHITE,
    color::white_balance_matrix,
    develop::{ColourStage, Param, Settings, encode_srgb, srgb_to_linear},
    profile,
};

use super::Grade;

/// A private directory gives the filter a fixed filename. Original and output paths
/// are passed as OS arguments and are never interpolated into FFmpeg filter syntax.
pub(super) struct Filter {
    directory: Option<tempfile::TempDir>,
}

impl Filter {
    pub(super) fn new(grade: Grade) -> Result<Self, String> {
        if grade == Grade::default() {
            return Ok(Self { directory: None });
        }
        let directory = tempfile::tempdir().map_err(lut_error)?;
        let file = File::create(directory.path().join("grade.cube")).map_err(lut_error)?;
        write_cube(grade, BufWriter::new(file)).map_err(lut_error)?;
        Ok(Self {
            directory: Some(directory),
        })
    }

    pub(super) fn apply(&self, command: &mut Command, tail: &str) {
        if let Some(directory) = &self.directory {
            command.current_dir(directory.path());
            let lut = "format=gbrp16le,lut3d=file=grade.cube:interp=trilinear";
            let filters = if tail.is_empty() {
                lut.to_owned()
            } else {
                format!("{lut},{tail}")
            };
            command.args(["-vf", &filters]);
        } else if !tail.is_empty() {
            command.args(["-vf", tail]);
        }
    }
}

fn lut_error(error: std::io::Error) -> String {
    format!("Couldn’t prepare the clip adjustments ({error}).")
}

fn write_cube(grade: Grade, mut out: impl Write) -> std::io::Result<()> {
    const EDGE: u32 = 33;
    let [temperature, tint, exposure, contrast, saturation] = grade.values;
    let gain = 2.0_f32.powf(exposure);
    let white = white_balance_matrix(DEFAULT_WHITE, temperature, tint);
    let contrast = 2.0_f32.powf(contrast / 100.0);
    let stage = ColourStage::new(&Settings::default().with(&[(Param::Saturation, saturation)]));
    let look = profile::table(grade.profile);
    let channel = |i| srgb_to_linear(i as f32 / (EDGE - 1) as f32);
    writeln!(out, "LUT_3D_SIZE {EDGE}")?;
    for blue in 0..EDGE {
        for green in 0..EDGE {
            for red in 0..EDGE {
                let linear = [channel(red), channel(green), channel(blue)];
                let colour = white.map(|row| {
                    let light = row.iter().zip(linear).map(|(a, b)| a * b).sum::<f32>() * gain;
                    let encoded = encode_srgb(light.max(0.0));
                    ((encoded - 0.5) * contrast + 0.5).clamp(0.0, 1.0)
                });
                let colour = stage.apply(colour);
                let [r, g, b] = look.as_ref().map_or(colour, |lut| lut.apply(colour, 1.0));
                writeln!(
                    out,
                    "{:.6} {:.6} {:.6}",
                    r.clamp(0.0, 1.0),
                    g.clamp(0.0, 1.0),
                    b.clamp(0.0, 1.0)
                )?;
            }
        }
    }
    out.flush()
}
