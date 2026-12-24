//! Video stream metadata shared by the catalog and the native video tools.

use std::path::Path;

use serde_json::{Value, json};

const EXTENSIONS: &[&str] = &[
    "mp4", "mov", "m4v", "mkv", "webm", "avi", "mts", "m2ts", "mpg", "mpeg",
];

pub fn is_clip(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            EXTENSIONS
                .iter()
                .any(|supported| ext.eq_ignore_ascii_case(supported))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub audio: bool,
}

impl Info {
    pub fn to_json(self) -> Value {
        json!({"width": self.width, "height": self.height, "duration_ms": self.duration_ms, "audio": self.audio})
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let width = u32::try_from(value["width"].as_u64()?).ok()?;
        let height = u32::try_from(value["height"].as_u64()?).ok()?;
        let duration_ms = value["duration_ms"].as_u64()?;
        (width > 0 && height > 0 && duration_ms > 0).then(|| Self {
            width,
            height,
            duration_ms,
            audio: value["audio"].as_bool().unwrap_or(false),
        })
    }

    pub fn duration_label(self) -> String {
        time_label(self.duration_ms.div_ceil(1000))
    }
}

pub fn time_label(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod grade;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use native::*;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod scrub;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod motion;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod tools;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use tools::{Tool, configure};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) mod availability;

use crate::imaging::{Param, profile};

/// The colour controls shared by clip preview and rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grade {
    values: [f32; 5],
    pub profile: &'static str,
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            values: [0.0; 5],
            profile: profile::DEFAULT,
        }
    }
}

impl Grade {
    pub(crate) const CONTROLS: [Param; 5] = [
        Param::Temp,
        Param::Tint,
        Param::Exposure,
        Param::Contrast,
        Param::Saturation,
    ];

    pub(crate) fn get(self, control: usize) -> f32 {
        self.values[control]
    }

    pub(crate) fn set(&mut self, control: usize, value: f32) {
        let (min, max, _) = Self::CONTROLS[control].range();
        if value.is_finite() {
            self.values[control] = value.clamp(min as f32, max as f32);
        }
    }
}

/// Edits belong to a catalog entry, including virtual copies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edit {
    pub grade: Grade,
    pub trim: Option<[u64; 2]>,
    pub poster: Option<u64>,
}

impl Edit {
    pub(crate) fn range(self, info: Info) -> std::ops::Range<u64> {
        self.trim
            .filter(|[start, end]| start < end && *end <= info.duration_ms)
            .map_or(0..info.duration_ms, |[start, end]| start..end)
    }

    pub(crate) fn poster_time(self, info: Info) -> u64 {
        self.poster.filter(|&position| position < info.duration_ms)
            .unwrap_or_else(|| self.range(info).start)
    }

    pub(crate) fn to_json(self) -> Value {
        json!({
            "grade": self.grade.values,
            "profile": self.grade.profile,
            "trim": self.trim,
            "poster": self.poster,
        })
    }

    pub(crate) fn from_json(value: &Value) -> Self {
        let mut edit = Self::default();
        for (i, control) in value["grade"]
            .as_array()
            .into_iter()
            .flatten()
            .take(Grade::CONTROLS.len())
            .enumerate()
        {
            if let Some(value) = control.as_f64() {
                edit.grade.set(i, value as f32);
            }
        }
        edit.grade.profile = value["profile"]
            .as_str()
            .map(profile::known)
            .filter(|&id| id != profile::CAMERA)
            .unwrap_or(profile::DEFAULT);
        edit.poster = value["poster"].as_u64();
        edit.trim = value["trim"].as_array().and_then(|range| {
            let [start, end] = range.as_slice() else {
                return None;
            };
            let (start, end) = (start.as_u64()?, end.as_u64()?);
            (start < end).then_some([start, end])
        });
        edit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Preset {
    #[default]
    FullH264,
    HdH264,
    HdHevc,
    WebVp9,
}

impl Preset {
    pub(crate) const IDS: &'static [&'static str] = &["full-h264", "hd-h264", "hd-hevc", "web-vp9"];
    pub(crate) const ALL: [Self; 4] = [Self::FullH264, Self::HdH264, Self::HdHevc, Self::WebVp9];

    pub(crate) fn id(self) -> &'static str {
        Self::IDS[self as usize]
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.id() == id)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::FullH264 => "Original Size · H.264",
            Self::HdH264 => "1080p · H.264",
            Self::HdHevc => "1080p · HEVC",
            Self::WebVp9 => "720p · VP9",
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        if self == Self::WebVp9 { "webm" } else { "mp4" }
    }
}
