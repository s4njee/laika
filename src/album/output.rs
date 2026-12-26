//! Album-specific output settings layered on the photo exporter.

use serde_json::{Value, json};

use crate::{
    export::{ExportSettings, FileType},
    imaging::{
        encode::{Format, MetadataScope},
        output::{ColorSpace, Resize, SharpenAmount, SharpenFor},
    },
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod panel;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) use panel::Panel;

pub(super) const EDGE_CHOICES: [u32; 5] = [1024, 1600, 2048, 2560, 3840];
pub(super) const MAX_EDGE: u32 = u16::MAX as u32;
pub(super) const FULL_JPEG_EDGE: u32 = 3840;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Formats {
    Jpeg,
    WebP,
    Avif,
    #[default]
    Modern,
}

impl Formats {
    pub fn id(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::WebP => "webp",
            Self::Avif => "avif",
            Self::Modern => "modern",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "jpeg" => Self::Jpeg,
            "webp" => Self::WebP,
            "avif" => Self::Avif,
            _ => Self::Modern,
        }
    }

    pub fn files(self) -> &'static [Format] {
        match self {
            Self::Jpeg => &[Format::Jpeg],
            Self::WebP => &[Format::WebP],
            Self::Avif => &[Format::Avif],
            Self::Modern => &[Format::Avif, Format::WebP, Format::Jpeg],
        }
    }

    pub fn supports_p3(self) -> bool {
        matches!(self, Self::Jpeg | Self::WebP)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Standard(u32),
    Original,
    Custom(u32),
}

impl Edge {
    pub fn pixels(self) -> Option<u32> {
        match self {
            Self::Standard(px) | Self::Custom(px) => Some(px),
            Self::Original => None,
        }
    }

    pub fn from_id(id: &str, custom: u32) -> Self {
        match id {
            "original" => Self::Original,
            "custom" => Self::Custom(custom.clamp(1, MAX_EDGE)),
            id => Self::Standard(
                id.parse()
                    .ok()
                    .filter(|px| EDGE_CHOICES.contains(px))
                    .unwrap_or(2048),
            ),
        }
    }

    pub fn id(self) -> String {
        match self {
            Self::Standard(px) => px.to_string(),
            Self::Original => "original".into(),
            Self::Custom(_) => "custom".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Names {
    #[default]
    Sequence,
    Title,
    Original,
    Custom,
}

impl Names {
    pub fn id(self) -> &'static str {
        match self {
            Self::Sequence => "sequence",
            Self::Title => "title",
            Self::Original => "original",
            Self::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "title" => Self::Title,
            "original" => Self::Original,
            "custom" => Self::Custom,
            _ => Self::Sequence,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FullSize {
    #[default]
    Gallery,
    LargerJpeg,
    Original,
}

impl FullSize {
    pub fn id(self) -> &'static str {
        match self {
            Self::Gallery => "gallery",
            Self::LargerJpeg => "large-jpeg",
            Self::Original => "original",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "large-jpeg" => Self::LargerJpeg,
            "original" => Self::Original,
            _ => Self::Gallery,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) export: ExportSettings,
    pub(super) formats: Formats,
    pub(super) webp_quality: u8,
    pub(super) avif_quality: u8,
    pub(super) edge: Edge,
    /// Widths in addition to the primary image. Empty means one size.
    pub(super) widths: Vec<u32>,
    pub(super) names: Names,
    pub(super) full_size: FullSize,
    pub(super) embed_fonts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            export: ExportSettings {
                folder: Default::default(),
                template: "{text}-{seq}".into(),
                quality: 82,
                sharpen: Some((SharpenFor::Screen, SharpenAmount::Standard)),
                metadata: MetadataScope::CopyrightOnly,
                strip_location: true,
                strip_personal: true,
                ..ExportSettings::default()
            },
            formats: Formats::Modern,
            webp_quality: 80,
            avif_quality: 60,
            edge: Edge::Standard(2048),
            widths: vec![640, 1280],
            names: Names::Sequence,
            full_size: FullSize::Gallery,
            embed_fonts: true,
        }
    }
}

impl Settings {
    pub(crate) fn to_json(&self) -> Value {
        let mut export = self.export.to_json();
        if let Some(fields) = export.as_object_mut() {
            // The album remembers its destination separately. Only encoding settings travel with presets.
            for key in [
                "folder",
                "subfolder",
                "existing",
                "start_number",
                "file_type",
                "sixteen_bit",
                "resize",
                "dont_enlarge",
                "after",
                "open_app",
            ] {
                fields.remove(key);
            }
        }
        json!({
            "export": export,
            "formats": self.formats.id(),
            "webp_quality": self.webp_quality, "avif_quality": self.avif_quality,
            "edge": self.edge.id(), "custom_edge": self.edge.pixels(),
            "widths": self.widths,
            "names": self.names.id(),
            "full_size": self.full_size.id(),
            "embed_fonts": self.embed_fonts,
        })
    }

    pub(crate) fn from_json(value: &Value) -> Self {
        let mut settings = Self::default();
        if let Some(export) = value["export"].as_object() {
            let mut merged = settings.export.to_json();
            if let Some(target) = merged.as_object_mut() {
                target.extend(export.clone());
            }
            let loaded = ExportSettings::from_json(&merged);
            settings.export = ExportSettings {
                quality: loaded.quality.clamp(1, 100),
                size_limit_kb: loaded.size_limit_kb.filter(|limit| *limit > 0),
                color_space: match loaded.color_space {
                    ColorSpace::DisplayP3 => ColorSpace::DisplayP3,
                    _ => ColorSpace::Srgb,
                },
                sharpen: loaded
                    .sharpen
                    .map(|(_, amount)| (SharpenFor::Screen, amount)),
                metadata: loaded.metadata,
                strip_location: loaded.strip_location,
                strip_personal: loaded.strip_personal,
                template: export
                    .get("template")
                    .and_then(Value::as_str)
                    .map_or(loaded.template, str::to_owned),
                custom_text: loaded.custom_text,
                watermark: loaded.watermark,
                watermark_size: loaded.watermark_size,
                watermark_opacity: loaded.watermark_opacity,
                watermark_corner: loaded.watermark_corner,
                ..settings.export
            };
        }
        let id = |key: &str| value[key].as_str().unwrap_or_default();
        let quality = |key: &str, default| {
            value[key]
                .as_u64()
                .map_or(default, |n| n.clamp(1, 100) as u8)
        };
        settings.formats = Formats::from_id(id("formats"));
        settings.webp_quality = quality("webp_quality", settings.webp_quality);
        settings.avif_quality = quality("avif_quality", settings.avif_quality);
        let custom = value["custom_edge"]
            .as_u64()
            .unwrap_or(2048)
            .clamp(1, u64::from(MAX_EDGE)) as u32;
        settings.edge = Edge::from_id(id("edge"), custom);
        if let Some(widths) = value["widths"].as_array() {
            settings.widths =
                normalized_widths(widths.iter().filter_map(|value| {
                    value.as_u64().and_then(|width| u32::try_from(width).ok())
                }));
        }
        settings.names = Names::from_id(id("names"));
        settings.full_size = FullSize::from_id(id("full_size"));
        settings.embed_fonts = value["embed_fonts"].as_bool().unwrap_or(true);
        settings
    }

    pub(super) fn can_copy_original(&self) -> bool {
        self.export.metadata == MetadataScope::All
            && !self.export.strip_location
            && !self.export.strip_personal
    }

    pub(super) fn full_size(&self) -> FullSize {
        if self.full_size == FullSize::Original && !self.can_copy_original() {
            FullSize::LargerJpeg
        } else {
            self.full_size
        }
    }

    pub(super) fn develop_settings(&self) -> ExportSettings {
        ExportSettings {
            resize: self.edge.pixels().map(Resize::LongEdge),
            color_space: if self.formats.supports_p3() {
                self.export.color_space
            } else {
                ColorSpace::Srgb
            },
            ..self.export.clone()
        }
    }

    pub(super) fn set_format(&self, settings: &mut ExportSettings, format: Format) {
        (settings.file_type, settings.quality) = match format {
            Format::Jpeg => (FileType::Jpeg, self.export.quality),
            Format::WebP => (FileType::WebP, self.webp_quality),
            Format::Avif => (FileType::Avif, self.avif_quality),
            _ => unreachable!("album image format"),
        };
    }
}

pub(super) fn normalized_widths(widths: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut widths: Vec<_> = widths
        .into_iter()
        .filter(|px| (1..=MAX_EDGE).contains(px))
        .collect();
    widths.sort_unstable();
    widths.dedup();
    widths
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preset {
    pub(crate) name: String,
    pub(crate) settings: Settings,
}

pub(crate) fn builtin_presets() -> [Preset; 4] {
    let balanced = Settings::default();
    let mut small = balanced.clone();
    small.formats = Formats::WebP;
    small.webp_quality = 75;
    small.edge = Edge::Standard(1600);
    small.widths.clear();
    small.embed_fonts = false;

    let mut compatibility = balanced.clone();
    compatibility.formats = Formats::Jpeg;
    compatibility.export.quality = 85;

    let mut archive = balanced.clone();
    archive.formats = Formats::Jpeg;
    archive.export.quality = 92;
    archive.export.metadata = MetadataScope::All;
    archive.export.strip_personal = false;
    archive.edge = Edge::Original;
    archive.widths = vec![2048];

    [
        ("Balanced", balanced),
        ("Small and fast", small),
        ("Maximum compatibility", compatibility),
        ("Archive", archive),
    ]
    .map(|(name, settings)| Preset {
        name: name.into(),
        settings,
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn available_presets(path: &std::path::Path) -> impl Iterator<Item = Preset> {
    builtin_presets().into_iter().chain(crate::export::Presets::album_presets(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_encoding_settings_round_trip_and_older_albums_use_balanced() {
        use crate::imaging::output::Corner;

        let defaults = Settings::default();
        assert_eq!(Settings::from_json(&Value::Null), defaults);
        let mut settings = defaults;
        settings.formats = Formats::WebP;
        settings.edge = Edge::Custom(1984);
        settings.widths = vec![560, 1120];
        settings.names = Names::Custom;
        settings.full_size = FullSize::LargerJpeg;
        settings.embed_fonts = false;
        settings.webp_quality = 37;
        settings.export.color_space = ColorSpace::DisplayP3;
        settings.export.metadata = MetadataScope::None;
        settings.export.strip_personal = false;
        settings.export.template = "{title} — {text}".into();
        settings.export.custom_text = "Portfolio".into();
        settings.export.watermark = crate::export::Watermark::Text("Studio".into());
        settings.export.watermark_size = 27.0;
        settings.export.watermark_opacity = 0.5;
        settings.export.watermark_corner = Corner::Centre;
        let mut album = crate::album::Album::new("user:43", [1, 2, 3]);
        let mut json = album.to_json();
        json.as_object_mut().unwrap().remove("output");
        assert_eq!(
            crate::album::Album::from_json(&json).unwrap().output,
            Settings::default()
        );
        album.output = settings.clone();
        assert_eq!(
            crate::album::Album::from_json(&album.to_json())
                .unwrap()
                .output,
            settings
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn album_presets_share_the_export_store_with_separate_names_and_updates() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("export-presets.json");
        let mut photo_presets = crate::export::Presets::default();
        photo_presets.put("Portfolio", ExportSettings::default());
        photo_presets.previous = Some(ExportSettings {
            quality: 42,
            ..ExportSettings::default()
        });
        photo_presets.save(&path).unwrap();

        let settings = builtin_presets()[1].settings.clone();
        let name = crate::export::Presets::put_album(&path, "Portfolio", &settings).unwrap();
        assert_eq!(name, "Portfolio");
        assert_eq!(crate::export::Presets::load(&path), photo_presets);
        photo_presets.put("Personal", ExportSettings::default());
        photo_presets.save(&path).unwrap();
        let albums = crate::export::Presets::album_presets(&path);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].name, "Portfolio");
        assert_eq!(albums[0].settings, settings);
        crate::export::Presets::remove_album(&path, "Portfolio").unwrap();
        assert_eq!(crate::export::Presets::load(&path), photo_presets);
        assert!(crate::export::Presets::album_presets(&path).is_empty());
    }
}
